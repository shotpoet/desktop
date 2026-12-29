//! 剪辑方案和画布选区共用的时间线快照，仅引用本次剪辑的本机素材

use std::{collections::HashMap, path::PathBuf};

use anyhow::{Context as _, Result, ensure};
use shotpoet_editor::{
    Item, Layout, Material, MaterialKind, SourceInfo, SourceKind, Timeline, TrackKind, empty_timeline, item_length, layout_timeline,
    new_key, place_in,
};
use shotpoet_exporter::{Resolution, frame_size};
use shotpoet_player::{Source, probe};

use super::Progress;
use crate::{
    i18n::{t, t_with},
    store::{EditFormat, Materials, default_resolution},
};

pub(crate) struct Media {
    pub path: PathBuf,
    pub source: SourceInfo,
}

impl Media {
    pub fn name(&self, index: usize) -> String {
        let ext = self
            .path
            .extension()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty() && s.len() <= 10 && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .unwrap_or("bin");
        format!("ShotPoet-{:03}.{ext}", index + 1)
    }
}

pub(crate) struct Project {
    pub name: String,
    pub size: (u32, u32),
    pub timeline: Timeline,
    pub layout: Layout,
    pub media: Vec<Media>,
    indices: HashMap<String, usize>,
}

impl Project {
    /// 画面和音频各从零秒开始，音频起点按原件的实际时长计算
    pub fn selection(clips: Vec<Material>) -> Timeline {
        let mut timeline = empty_timeline();
        for clip in clips {
            let item = Item { key: new_key(), ..clip.item };
            if clip.kind == MaterialKind::Audio {
                place_in(&mut timeline.tracks, TrackKind::Audio, item, clip.seconds, &Layout::default());
            } else {
                timeline.tracks[0].items.push(item);
            }
        }
        timeline
    }

    pub async fn prepare(
        name: String,
        mut timeline: Timeline,
        selection: bool,
        format: EditFormat,
        materials: Materials,
        progress: &Progress,
    ) -> Result<Self> {
        timeline.tracks.retain(|track| !track.items.is_empty());
        ensure!(!timeline.tracks.is_empty(), "{}", t("editors.empty"));
        let paths = materials
            .resolve(&timeline, |ready, total| {
                progress.send_replace(t_with("editors.preparing", &[("ready", ready.to_string()), ("total", total.to_string())]));
            })
            .await;

        let mut indices = HashMap::new();
        let mut media: Vec<Media> = Vec::new();
        for track in &mut timeline.tracks {
            let mut cursor = 0.;
            for item in &mut track.items {
                if track.kind == TrackKind::Text {
                    continue;
                }
                let path = paths.get(&item.key).context(t("editors.missingMedia"))?;
                ensure!(path.is_absolute() && path.to_str().is_some(), "{}", t("editors.missingMedia"));
                let index = match media.iter().position(|file| file.path == *path) {
                    Some(index) => index,
                    None => {
                        let file = Source::path(path);
                        let info = tokio::task::spawn_blocking(move || probe(&file)).await?.context(t("editors.missingMedia"))?;
                        let kind = if info.is_image {
                            SourceKind::Image
                        } else if info.has_video {
                            SourceKind::Video
                        } else {
                            SourceKind::Audio
                        };
                        let source =
                            SourceInfo { kind, duration: info.duration, width: info.width, height: info.height, src: String::new() };
                        media.push(Media { path: path.clone(), source });
                        media.len() - 1
                    }
                };
                indices.insert(item.key.clone(), index);
                if selection && track.kind == TrackKind::Audio {
                    item.start = Some(cursor);
                    cursor += item_length(item, Some(&media[index].source));
                }
            }
            if !track.is_main() {
                track.items.sort_by(|a, b| a.start.unwrap_or_default().total_cmp(&b.start.unwrap_or_default()));
            }
        }

        let layout = layout_timeline(&timeline, |item| Some(&media[*indices.get(&item.key)?].source));
        ensure!(
            layout.placements.len() == timeline.tracks.iter().map(|t| t.items.len()).sum::<usize>()
                && layout.placements.values().all(|p| p.start >= 0. && p.length > 0. && (p.start + p.length).is_finite()),
            "{}",
            t("editors.invalidTime")
        );
        let resolution = Resolution::parse(default_resolution(&format.resolution)).unwrap_or(Resolution::P1080);
        let size = frame_size(format.ratio, resolution);
        Ok(Self { name, timeline, size, layout, media, indices })
    }

    pub fn index(&self, item: &Item) -> Option<usize> {
        self.indices.get(&item.key).copied()
    }

    pub fn count(&self) -> usize {
        self.layout.placements.len()
    }
}
