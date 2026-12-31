//! 首次打开时把已有方案转换为可编辑的原生工程

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use concat_api::wire;
use concat_doc::commands::{Command, ItemPatch, LaneFlag};
use concat_doc::model::{CaptionLook, Content, ItemId, MediaKind};
use concat_host::{Session, media, projects};
use serde_json::{Value, json};
use shotpoet_editor::{
    Ease, Item, Layout, Placement, SourceInfo, SourceKind, Timeline, Track, TrackKind, Transform, TransitionKind, curve_of,
    default_text_style, edge_length, source_span, speed_of, text_motion, transition_pack,
};

/// 仅打开已有文档或存在待恢复存档的工程
pub fn has_document(folder: &Path) -> bool {
    let file = concat_host::session::document_path(folder);
    file.is_file() || concat_doc::save::pending(&file).is_some()
}

fn pending_document(folder: &Path) -> Option<concat_doc::file::Opened> {
    let path = concat_doc::save::pending(&concat_host::session::document_path(folder))?;
    concat_doc::file::read(&std::fs::read(path).ok()?).ok()
}

/// 切换前只读校验工程与待恢复存档
pub fn can_open(folder: &Path) -> bool {
    !folder.is_symlink()
        && describe(folder).is_some()
        && (pending_document(folder).is_some() || matches!(concat_host::session::read_document(folder), Ok(Some(_))))
}

pub struct ProjectInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub modified: std::time::SystemTime,
}

/// 读取工程清单和最近一次保存时间，不占用工程锁
pub fn describe(folder: &Path) -> Option<ProjectInfo> {
    let info = projects::open(folder.to_str()?).ok()?;
    if info.width == 0 || info.height == 0 || info.rate_num == 0 {
        return None;
    }
    let file = concat_host::session::document_path(folder);
    let modified = [Some(projects::manifest_path(folder)), concat_doc::save::pending(&file), Some(file)]
        .into_iter()
        .flatten()
        .filter_map(|path| path.metadata().ok()?.modified().ok())
        .max()
        .unwrap_or(std::time::UNIX_EPOCH);
    Some(ProjectInfo {
        name: info.name,
        width: info.width,
        height: info.height,
        fps: info.rate_num as f64 / info.rate_den as f64,
        modified,
    })
}

#[derive(Default)]
pub struct ProjectPreview {
    pub seconds: f64,
    pub jpeg: Option<Vec<u8>>,
    pub title: Option<String>,
    pub audio_only: bool,
}

/// 从已保存的活动时间线提取封面。没有可用画面时取可见标题
pub fn preview(folder: &Path) -> Option<ProjectPreview> {
    let pending = pending_document(folder);
    let saved = pending.is_none();
    let doc = pending.map(|opened| opened.document).or_else(|| concat_host::session::read_document(folder).ok().flatten())?;
    let Some(sequence) = doc.view.showing else { return Some(ProjectPreview::default()) };
    let seconds = doc.end_of(sequence).display_seconds();
    let mut result = ProjectPreview { seconds, ..Default::default() };
    if seconds > 0. {
        if saved {
            result.jpeg = media::poster_frame(folder.to_str()?).ok();
        }
        if result.jpeg.is_none() {
            let mut audio = false;
            let mut picture = false;
            for (lane_id, _) in doc.lanes.index().of(sequence) {
                if !doc.lanes.get(lane_id).is_some_and(|lane| lane.visible) {
                    continue;
                }
                for (id, _, _) in doc.items.index().on_lane(lane_id) {
                    let Some(clip) = doc.items.get(id) else { continue };
                    match &clip.content {
                        Content::Title(title) if !title.content.trim().is_empty() => {
                            result.title = Some(title.content.split_whitespace().collect::<Vec<_>>().join(" "));
                            return Some(result);
                        }
                        Content::Media(cut) if doc.media.get(cut.media).is_some_and(|m| matches!(m.kind, MediaKind::Audio)) => audio = true,
                        Content::Media(_) | Content::Nest(_) | Content::Shape(_) => picture = true,
                        _ => {}
                    }
                }
            }
            result.audio_only = audio && !picture;
        }
    }
    Some(result)
}

pub struct Media {
    /// 相对于原生工程根目录的素材路径
    pub path: PathBuf,
    pub source: SourceInfo,
}

pub struct Project<'a> {
    pub name: &'a str,
    pub size: (u32, u32),
    pub fps: u32,
    pub timeline: &'a Timeline,
    pub layout: &'a Layout,
    pub media: &'a [Media],
    pub indices: HashMap<String, usize>,
}

fn created(session: &mut Session, command: Command) -> Result<String, String> {
    session.apply(&command)?.applied.created.map(|id| id.to_string()).ok_or_else(|| "Missing editor item".to_owned())
}

fn command(session: &Session, value: Value) -> Result<Command, String> {
    let wire = serde_json::from_value(value).map_err(|e| e.to_string())?;
    wire::to_doc(&session.document(), &wire)
}

impl Project<'_> {
    fn index(&self, item: &Item) -> Option<usize> {
        self.indices.get(&item.key).copied()
    }

    pub fn create(&self, root: &Path, destination: &Path) -> Result<(), String> {
        crate::engine().map_err(|e| e.to_string())?;
        let info = projects::create(
            root.to_str().ok_or("Invalid project directory")?,
            "Project",
            self.size.0,
            self.size.1,
            i64::from(self.fps),
            1,
            [0, 0, 0, 255],
        )?;
        let mut session = Session::open_info(&info)?;
        let mut media = Vec::new();
        let mut references = serde_json::Map::new();
        for file in self.media {
            let path = root.join(&file.path);
            let mut source = media::probe(path.to_str().ok_or("Invalid media path")?)?.to_new_media();
            source.path = destination.join(&file.path).into_os_string().into_string().map_err(|_| "Invalid media path")?;
            media.push(created(&mut session, Command::AddMedia { media: source })?);
        }

        let mut tracks: Vec<_> = self.timeline.tracks.iter().filter(|t| !t.items.is_empty()).collect();
        tracks.reverse();
        tracks.sort_by_key(|track| !track.is_main());
        let sequence = session.showing().ok_or("Missing project sequence")?;
        session.apply(&Command::RenameTimeline { sequence, name: self.name.to_owned() })?;
        let mut lanes: Vec<_> = session.document().lanes.index().of(sequence).map(|(id, _)| id.to_string()).collect();
        while lanes.len() < tracks.len() {
            lanes.push(created(&mut session, Command::AddTrack { bottom: false })?);
        }
        for (track, lane) in tracks.into_iter().zip(lanes) {
            let lane_id = lane.parse().map_err(|_| "Invalid track")?;
            if track.hidden == Some(true) {
                session.apply(&Command::SetTrackFlag { lane: lane_id, flag: LaneFlag::Visible, value: false })?;
            }
            if track.muted == Some(true) || track.hidden == Some(true) {
                session.apply(&Command::SetTrackFlag { lane: lane_id, flag: LaneFlag::Muted, value: true })?;
            }
            let mut incoming = 0.;
            for item in &track.items {
                let mut place = *self.layout.placements.get(&item.key).ok_or("Missing clip timing")?;
                let head = incoming / 2.;
                let tail = place.overlap / 2.;
                place.start += head;
                place.length -= head + tail;
                incoming = place.overlap;
                let index = self.index(item);
                let add = if let Some(index) = index {
                    json!({"op":"addClip","mediaId":media[index],"trackId":lane,"start":place.start})
                } else if track.kind == TrackKind::Text {
                    json!({"op":"addTextClip","trackId":lane,"start":place.start,"duration":place.length,"style":text_style(item)})
                } else {
                    return Err("Missing project media".into());
                };
                let add = command(&session, add)?;
                let id = created(&mut session, add)?;
                let key = id.parse::<ItemId>().map_err(|e| e.to_string())?;
                let mut commands = Vec::new();
                if let Some(index) = index {
                    let doc = session.document();
                    let length = doc.items.get(key).ok_or("Missing clip")?.len.dur().display_seconds();
                    let source = &self.media[index].source;
                    let speed = speed_of(item);
                    let (start, end) = if source.kind == SourceKind::Image {
                        (0., (place.length + head + tail) * speed)
                    } else {
                        source_span(item, Some(source))
                    };
                    if (end - length).abs() > 1e-5 {
                        commands.push(json!({"op":"trimClip","clipId":id,"edge":"end","delta":end-length}));
                    }
                    if start > 0. {
                        commands.push(json!({"op":"trimClip","clipId":id,"edge":"start","delta":start}));
                        commands.push(json!({"op":"moveClips","moves":[{"clipId":id,"start":place.start}]}));
                    }
                    if speed != 1. {
                        commands.push(json!({"op":"setClipSpeed","clipId":id,"speed":speed}));
                    }
                    if let Some(curve) = curve_of(item) {
                        let points = curve.points().iter().map(|(at, v)| json!({"at":at,"speed":speed*v})).collect::<Vec<_>>();
                        commands.push(json!({"op":"setClipSpeedCurve","clipId":id,"curve":points}));
                    }
                    // 两边各留半个转场，曲线变速片段按时间线秒数裁剪
                    if tail > 0. {
                        commands.push(json!({"op":"trimClip","clipId":id,"edge":"end","delta":-tail}));
                    }
                    if head > 0. {
                        commands.push(json!({"op":"trimClip","clipId":id,"edge":"start","delta":head}));
                        commands.push(json!({"op":"moveClips","moves":[{"clipId":id,"start":place.start}]}));
                    }
                }
                // 关键帧的相对时间按转换命令时的片段长度计算
                if !commands.is_empty() {
                    let batch = command(&session, json!({"op":"batch","commands":commands}))?;
                    session.apply(&batch)?;
                    commands.clear();
                }
                appearance(&mut commands, self, track, item, place, &id);
                let batch = command(&session, json!({"op":"batch","commands":commands}))?;
                session.apply(&batch)?;
                let doc = session.document();
                let actual = doc.items.get(key).ok_or("Missing clip")?;
                if (actual.start.display_seconds() - place.start).abs() > 0.04
                    || (actual.len.dur().display_seconds() - place.length).abs() > 0.04
                {
                    return Err(format!("Invalid clip timing ({})", item.key));
                }
                if let Content::Title(title) = &actual.content
                    && item.subtitle.or(track.subtitles) == Some(true)
                {
                    // 首句确定字幕轨的默认样式，保留每句已有的样式和位置
                    if doc.lanes.get(actual.lane).is_some_and(|lane| lane.captions.is_none()) {
                        session.apply(&Command::SetCaptionLook {
                            lane: actual.lane,
                            look: Some(CaptionLook::of(title, actual.picture.offset_y.value)),
                        })?;
                    }
                    session.apply(&Command::UpdateClip { item: key, patch: ItemPatch { own_title: Some(false), ..Default::default() } })?;
                }
                references.insert(id, json!({"item":item,"media":index.map(|i|&media[i])}));
            }
        }
        session.save(Some(self.name))?;
        let sources = json!({"version":1,"ratio":self.timeline.ratio,"items":references});
        std::fs::create_dir_all(root.join("Project/assets")).map_err(|e| e.to_string())?;
        std::fs::write(root.join("Project").join(concat::embedded::PROJECT_METADATA), sources.to_string()).map_err(|e| e.to_string())
    }
}

fn text_style(item: &Item) -> Value {
    let style = item.style.clone().unwrap_or_else(default_text_style);
    let mut value = json!({
        "content":item.text.as_deref().unwrap_or_default(), "fontSize":style.size, "fontWeight":style.weight,
        "italic":style.italic.unwrap_or_default(), "color":style.color, "align":style.align,
        "strokeWidth":style.stroke.unwrap_or_default() * style.size, "shadow":style.shadow.unwrap_or_default(),
        "lineHeight":style.line_height, "maxWidth":style.width
    });
    if !style.font.is_empty() && style.font != "sans" {
        value["fontFamily"] = json!(style.font);
    }
    if let Some(color) = style.background {
        value["background"] = json!(color);
    }
    if let Some(color) = style.stroke_color {
        value["strokeColor"] = json!(color);
    }
    value
}

/// 文字动画按剪辑台的曲线写成可编辑的关键帧，保留手动设置的同名参数
fn text_keys(item: &Item, length: f64, mut key: impl FnMut(&str, f64, f64, bool)) {
    let Some(animation) = &item.animation else { return };
    let transform = item.transform.unwrap_or(Transform::IDENTITY);
    let automatic = |name: &str| item.keyframes.as_ref().is_none_or(|frames| !frames.contains_key(name));
    let duration = if animation.duration > 0. { animation.duration } else { 0.4 }.min(length / 2.);
    for (name, entering) in [(animation.enter.as_str(), true), (animation.out.as_str(), false)] {
        if name.is_empty() || name == "none" {
            continue;
        }
        for time in [0., duration / 3., duration * 0.7, duration] {
            let local = if entering { time } else { length - time };
            let motion = text_motion(item, local, length);
            let at = local / length;
            if automatic("opacity") {
                key("opacity", at, motion.opacity * motion.reveal * item.opacity.unwrap_or(1.), false);
            }
            if name == "rise" && automatic("y") {
                key("offsetY", at, transform.y + motion.dy, false);
            }
            if matches!(name, "zoom" | "pop") && automatic("scale") {
                key("scale", at, transform.scale * motion.scale, false);
            }
        }
    }
}

fn appearance(commands: &mut Vec<Value>, project: &Project, track: &Track, item: &Item, place: Placement, id: &str) {
    let transform = item.transform.unwrap_or(Transform::IDENTITY);
    let hidden = track.kind == TrackKind::Audio;
    let mut patch = json!({
        "volume": item.volume.unwrap_or(1.), "muted": item.muted == Some(true),
        "fadeIn":item.fade_in.unwrap_or_default(), "fadeOut":item.fade_out.unwrap_or_default(),
        "opacity":if hidden { 0. } else { item.opacity.unwrap_or(1.) },
        "flipH":transform.flip_x.unwrap_or_default(), "flipV":transform.flip_y.unwrap_or_default()
    });
    if let Some(crop) = item.crop {
        patch["crop"] = json!(crop);
    }
    let head = place.start - project.layout.placements[&item.key].start;
    if head > 0.
        && let Some(previous) = place.index.checked_sub(1).and_then(|index| track.items.get(index))
        && let Some(join) = previous.transition
    {
        let spec = transition_pack(previous)
            .and_then(|pack| crate::effects::pack_join(pack, head * 2.))
            .unwrap_or_else(|| crate::effects::join(join.kind, head * 2.));
        patch["transitionIn"] = json!({"id":spec.kind,"params":spec.params,"duration":spec.duration});
    }
    let mut fit = 1.;
    let mut extent = (1., 1.);
    if let Some(index) = project.index(item) {
        let source = &project.media[index].source;
        if source.kind != SourceKind::Audio && source.width > 0 && source.height > 0 {
            let crop = item.crop.unwrap_or_default();
            let wide = f64::from(source.width) * (1. - crop.left - crop.right).max(0.01) / f64::from(project.size.0);
            let tall = f64::from(source.height) * (1. - crop.top - crop.bottom).max(0.01) / f64::from(project.size.1);
            extent = (wide / wide.max(tall), tall / wide.max(tall));
            let ratio = tall / wide;
            if item.fit.as_deref() == Some("cover") {
                fit = ratio.max(1. / ratio);
            } else if track.is_main() && ((ratio - 1.).abs() > 0.002 || transform != Transform::IDENTITY || item.crop.is_some()) {
                patch["background"] = json!({"kind":"blur","amount":0.36});
            }
            if let Some(grade) = item.color.as_ref().and_then(crate::effects::grade) {
                patch["videoEffects"] = json!([{"id":grade.id,"params":grade.params}]);
            }
        }
    }
    if let Some(fx) = &item.fx {
        if !fx.effects.is_empty() {
            let mut effects = patch["videoEffects"].take().as_array().cloned().unwrap_or_default();
            effects.extend(fx.effects.iter().map(|effect| json!({"id":effect.id,"params":effect.params,"enabled":!effect.off})));
            patch["videoEffects"] = json!(effects);
        }
        if let Some(blend) = &fx.blend {
            patch["blend"] = json!(blend);
        }
        if let Some(mask) = &fx.mask {
            patch["masks"] = json!([{"name":mask.shape,"x":mask.x,"y":mask.y,"rotation":mask.rotation,
                "invert":mask.invert,"feather":mask.feather,"source":{"kind":"shape","shape":mask.shape,
                "width":mask.width,"height":mask.height,"roundness":mask.round}}]);
        }
        if let Some(cutout) = &fx.cutout {
            commands
                .push(json!({"op":"setClipCutout","clipId":id,"cutout":{"mode":"auto","subject":cutout.subject,"feather":cutout.feather}}));
        }
        if let Some(stabilize) = &fx.stabilize {
            commands
                .push(json!({"op":"setClipStabilize","clipId":id,"stabilize":{"smoothness":stabilize.strength,"maxZoom":stabilize.zoom}}));
        }
    }
    if !hidden {
        let enter = if track.is_main() { track.intro.filter(|_| place.index == 0) } else { item.enter };
        let exit = if track.is_main() { track.outro.filter(|_| place.index + 1 == track.items.len()) } else { item.exit };
        for (edge, entering) in [(enter, true), (exit, false)] {
            let duration = edge_length(edge, place.length);
            let Some(edge) = edge.filter(|_| duration > 0.) else { continue };
            let kind = match edge.kind {
                TransitionKind::SlideLeft => "slide-left",
                TransitionKind::SlideRight => "slide-right",
                TransitionKind::SlideUp => "slide-up",
                TransitionKind::SlideDown => "slide-down",
                TransitionKind::Zoom => {
                    if entering {
                        "zoom-out"
                    } else {
                        "zoom-in"
                    }
                }
                TransitionKind::Fade | TransitionKind::Black => "fade",
                TransitionKind::White if !track.is_main() => "fade",
                kind => {
                    let span = duration / place.length;
                    let second = entering != kind.reversed(entering);
                    let progress = match (entering, second) {
                        (true, _) => vec![(0., 0.), (span, 1.)],
                        (false, true) => vec![(1. - span, 1.), (1., 0.)],
                        (false, false) => vec![(1. - span, 0.), (1., 1.)],
                    };
                    let ratio = f64::from(project.size.0) / f64::from(project.size.1);
                    let times = vec![
                        ("progress", progress),
                        ("x", vec![(0., transform.x + 0.5)]),
                        ("y", vec![(0., transform.y + 0.5)]),
                        ("w", vec![(0., fit * transform.scale * extent.0)]),
                        ("h", vec![(0., fit * transform.scale * extent.1)]),
                        ("angle", vec![(0., transform.rotation)]),
                    ];
                    let reveal = crate::effects::reveal(kind, second, ratio, times);
                    let keys = reveal.keys["progress"].iter().map(|pt| json!({"at":pt.at,"value":pt.value})).collect::<Vec<_>>();
                    let mut effects = patch["videoEffects"].take().as_array().cloned().unwrap_or_default();
                    effects.push(json!({"id":reveal.id,"params":reveal.params,"keys":{"progress":keys}}));
                    patch["videoEffects"] = json!(effects);
                    continue;
                }
            };
            patch["motion"][if entering { "in" } else { "out" }] = json!({"kind":kind,"seconds":duration});
        }
    }
    commands.push(json!({"op":"updateClip","clipId":id,"patch":patch}));
    if !hidden && (transform != Transform::IDENTITY || fit != 1.) {
        commands.push(json!({"op":"setClipTransform","clipId":id,"offsetX":transform.x,"offsetY":transform.y,
            "scale":transform.scale * fit, "rotation":transform.rotation}));
    }
    let mut key = |property: &str, at: f64, value: f64, ease: bool| {
        let mut cmd = json!({"op":"setClipKey","clipId":id,"property":property,"at":at.clamp(0.,1.),"value":value});
        if ease {
            cmd["ease"] = json!([0.42, 0., 0.58, 1.]);
        }
        commands.push(cmd);
    };
    for (name, frames) in item.keyframes.iter().flatten() {
        let property = match name.as_str() {
            "x" => "offsetX",
            "y" => "offsetY",
            "scale" | "rotation" | "opacity" | "volume" => name.as_str(),
            _ => continue,
        };
        if hidden && property != "volume" {
            continue;
        }
        for (i, frame) in frames.iter().enumerate() {
            let ease = i > 0 && frames[i - 1].ease == Some(Ease::InOut);
            key(property, (frame.t - head) / place.length, if property == "scale" { frame.v * fit } else { frame.v }, ease);
        }
    }
    if !hidden && track.kind == TrackKind::Text {
        text_keys(item, place.length, &mut key);
    }
    if !hidden && item.keyframes.as_ref().is_none_or(|frames| !frames.contains_key("scale")) {
        let (from, to) = item.zoom_range();
        if (from, to) != (1., 1.) {
            key("scale", 0., from * transform.scale * fit, false);
            key("scale", 1., to * transform.scale * fit, false);
        }
    }
}
