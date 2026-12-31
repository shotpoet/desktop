//! 成片登记只发送项目内的素材标识，原生文档和本地文件路径留在本机

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use concat_doc::model::{Content, Model, SequenceId, Take};
use serde::{Deserialize, Serialize};
use shotpoet_editor::{Item, Timeline, Track, TrackKind};

use super::Editor;

#[derive(Deserialize, Serialize)]
struct Reference {
    item: Item,
    media: Option<String>,
}

#[derive(Deserialize, Serialize)]
struct Sources {
    version: u32,
    #[serde(default)]
    media: HashMap<String, Item>,
    items: HashMap<String, Reference>,
    ratio: Option<String>,
}

fn read(folder: &Path, doc: &Model) -> Result<Sources, String> {
    let data = std::fs::read(folder.join(concat::embedded::PROJECT_METADATA)).map_err(|e| e.to_string())?;
    let mut sources: Sources = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    for reference in sources.items.values() {
        if let Some(id) = &reference.media {
            sources.media.entry(id.clone()).or_insert_with(|| reference.item.clone());
        }
    }
    let imports = folder.join("Imports");
    for (id, file) in doc.media.iter() {
        let Some(parent) = Path::new(&file.path).parent() else { continue };
        if parent.parent() != Some(&imports) {
            continue;
        }
        let data = std::fs::read(parent.join("source.json")).map_err(|e| e.to_string())?;
        let item: Item = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
        sources.media.insert(id.to_string(), item);
    }
    Ok(sources)
}

/// 模板保留仍在媒体库中的素材来源，占位素材由新工程自行指定
pub(super) fn template(folder: &Path, doc: &Model) -> Result<Vec<u8>, String> {
    let mut sources = read(folder, doc)?;
    let keep: HashSet<_> = doc.media.iter().filter(|(_, file)| !file.placeholder).map(|(id, _)| id.to_string()).collect();
    sources.media.retain(|id, _| keep.contains(id));
    sources.items.retain(|_, r| r.media.as_ref().is_none_or(|id| keep.contains(id)));
    serde_json::to_vec(&sources).map_err(|e| e.to_string())
}

/// 素材库中已经添加的项目素材
pub fn bin(editor: &Editor, folder: &Path) -> Result<Vec<Item>, String> {
    let doc = editor.snapshot().ok_or("Missing project")?;
    let sources = read(folder, &doc)?;
    Ok(doc.media.iter().filter_map(|(id, _)| sources.media.get(&id.to_string()).cloned()).collect())
}

struct Report<'a> {
    doc: &'a Model,
    sources: Sources,
    visited: HashSet<(SequenceId, bool, bool)>,
    tracks: Vec<Track>,
}

impl Report<'_> {
    fn sequence(&mut self, sequence: SequenceId, picture: bool, sound: bool) {
        if !self.visited.insert((sequence, picture, sound)) {
            return;
        }
        let doc = self.doc;
        for (lane_id, _) in doc.lanes.index().of(sequence) {
            let Some(lane) = doc.lanes.get(lane_id) else { continue };
            let mut videos = Track::new(format!("v-{lane_id}"), TrackKind::Video);
            let mut audio = Track::new(format!("a-{lane_id}"), TrackKind::Audio);
            let mut titles = Track::new(format!("t-{lane_id}"), TrackKind::Text);
            let mut captions = Track::new(format!("c-{lane_id}"), TrackKind::Text);
            captions.subtitles = Some(true);
            for (id, _, _) in doc.items.index().on_lane(lane_id) {
                let Some(clip) = doc.items.get(id) else { continue };
                let opacity = &clip.picture.opacity;
                let volume = &clip.sound.volume;
                let visible = picture && lane.visible && (opacity.value > 0. || opacity.keys.iter().any(|k| k.value > 0.));
                let audible = sound && !lane.muted && !clip.sound.muted && (volume.value > 0. || volume.keys.iter().any(|k| k.value > 0.));
                if !visible && !audible {
                    continue;
                }
                let reference = self.sources.items.get(&id.to_string());
                let (mut item, track) = match &clip.content {
                    Content::Nest(n) => {
                        self.sequence(n.sequence, visible, audible);
                        continue;
                    }
                    Content::Media(cut) => {
                        let Some(media) = doc.media.get(cut.media) else { continue };
                        let picture = visible && media.kind.has_picture() == Some(true) && !matches!(cut.take, Take::Sound);
                        if !(picture || audible && media.has_sound) {
                            continue;
                        }
                        let media_id = cut.media.to_string();
                        let origin = reference
                            .filter(|r| r.media.as_ref() == Some(&media_id))
                            .map(|r| &r.item)
                            .or_else(|| self.sources.media.get(&media_id));
                        let Some(mut item) = origin.cloned() else { continue };
                        item.source_in = cut.time.source_of(clip.offset).map(|t| t.display_seconds());
                        item.source_out =
                            clip.offset.checked_add(clip.len.dur()).and_then(|t| cut.time.source_of(t)).map(|t| t.display_seconds());
                        item.muted = Some(!audible);
                        (item, if picture { &mut videos } else { &mut audio })
                    }
                    Content::Title(title) if visible => {
                        let mut item = reference.map(|r| r.item.clone()).unwrap_or_default();
                        item.text = Some(title.content.clone());
                        let caption = doc.is_caption(clip);
                        item.subtitle = caption.then_some(true);
                        (item, if caption { &mut captions } else { &mut titles })
                    }
                    _ => continue,
                };
                item.key = id.to_string();
                item.start = Some(clip.start.display_seconds());
                item.duration = Some(clip.len.dur().display_seconds());
                track.items.push(item);
            }
            self.tracks.extend([titles, captions, videos, audio].into_iter().filter(|t| !t.items.is_empty()));
        }
    }
}

/// 跟随当前序列中的素材引用，分割、复制和嵌套序列都按发布时的文档取值
pub(super) fn report(doc: &Model, folder: &Path, sequence: SequenceId) -> Result<Timeline, String> {
    let sources = read(folder, doc)?;
    let mut report = Report { doc, sources, visited: HashSet::new(), tracks: Vec::new() };
    report.sequence(sequence, true, true);
    let mut timeline = Timeline { ratio: report.sources.ratio, tracks: report.tracks };
    if let Some(track) = timeline.tracks.iter_mut().find(|t| t.kind == TrackKind::Video) {
        track.main = Some(true);
    }
    Ok(timeline.normalized())
}
