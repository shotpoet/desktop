//! 片段序列：一组按时间线排列的片段（可叠放多层），是 `Compositor`（画面）与 `Player`（画面加声音）共同的输入

use std::collections::HashMap;

use shotpoet_editor::{
    Crop, Grade, Item, Keyframes, SourceInfo, SourceKind, Timeline, TrackKind, Transform, Transition, edge_length, key_value,
    layout_timeline, source_span, speed_of,
};

use crate::{
    error::{Error, Result},
    media::{MediaInfo, probe},
    source::Source,
};

/// 图片在没有指定时长时的默认时长（秒）
pub const DEFAULT_IMAGE_SECONDS: f64 = 3.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// 完整显示，空余处露出背景
    #[default]
    Contain,
    /// 铺满画布，超出部分裁掉
    Cover,
}

/// 时间线上的一个片段。位置与尺寸一律用画布的相对值：中心为原点，`x`、`y` 以画布宽高为 1；
/// 关键帧（`x`、`y`、`scale`、`rotation`、`opacity`、`volume`）的时间相对片段在时间线上的起点
#[derive(Clone, Debug)]
pub struct Clip {
    pub source: Source,
    /// 素材里的入点（秒）
    pub in_point: f64,
    /// 素材里的出点（秒），0 为到文件末尾；图片忽略入点与出点
    pub out_point: f64,
    /// 倍速，0 或负数按 1 处理
    pub speed: f64,
    pub start_on_timeline: f64,
    /// 叠放层级：大的盖住小的，相同时后面的盖住前面的
    pub layer: i32,
    pub opacity: f64,
    pub fit: Fit,
    pub transform: Transform,
    pub keyframes: Keyframes,
    pub volume: f64,
    pub muted: bool,
    pub fade_in: f64,
    pub fade_out: f64,
    /// 图片在时间线上的时长，默认 3 秒
    pub duration: Option<f64>,
    pub crop: Option<Crop>,
    pub grade: Option<Grade>,
    /// 图片缓推缓拉：缩放从前一个值匀速变到后一个值
    pub zoom: Option<(f64, f64)>,
    /// 主轨片段：完整显示时垫模糊背景，开头与结尾从黑场或白场进出；其余片段从透明进出
    pub main: bool,
    /// 开头与结尾的转场，时长不超过片段的一半
    pub enter: Option<Transition>,
    pub exit: Option<Transition>,
    /// 与后一个主轨片段的转场，时长为两段重叠的时间
    pub join: Option<Transition>,
    /// 转场期间声音渐强与渐弱的时长，与 `fade_in`、`fade_out` 相乘
    pub cross_in: f64,
    pub cross_out: f64,
}

impl Clip {
    pub fn new(source: impl Into<Source>) -> Clip {
        Clip {
            source: source.into(),
            in_point: 0.0,
            out_point: 0.0,
            speed: 1.0,
            start_on_timeline: 0.0,
            layer: 0,
            opacity: 1.0,
            fit: Fit::Contain,
            transform: Transform::IDENTITY,
            keyframes: Keyframes::new(),
            volume: 1.0,
            muted: false,
            fade_in: 0.0,
            fade_out: 0.0,
            duration: None,
            crop: None,
            grade: None,
            zoom: None,
            main: false,
            enter: None,
            exit: None,
            join: None,
            cross_in: 0.0,
            cross_out: 0.0,
        }
    }
}

/// 序列里已经探测过、算好时间线位置的片段
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub clip: Clip,
    pub info: MediaInfo,
    pub start: f64,
    pub length: f64,
    /// 片段起点对应的素材时间
    pub src_in: f64,
    pub speed: f64,
    pub visual: bool,
    pub audible: bool,
}

impl Entry {
    pub fn end(&self) -> f64 {
        self.start + self.length
    }

    pub fn active_at(&self, time: f64) -> bool {
        self.length > 0.0 && time >= self.start && time < self.end()
    }

    /// 时间线时间对应的素材时间
    pub fn source_time(&self, time: f64) -> f64 {
        self.src_in + (time - self.start) * self.speed
    }

    /// 片段此刻的音量：音量（关键帧优先）乘以淡入淡出与转场的渐强渐弱
    pub fn gain_at(&self, local: f64) -> f64 {
        let clip = &self.clip;
        let volume = key_value(clip.keyframes.get("volume").map(Vec::as_slice), local, clip.volume);
        let ramp = |elapsed: f64, seconds: f64| if seconds > 0.0 { (elapsed / seconds).clamp(0.0, 1.0) } else { 1.0 };
        let rest = self.length - local;
        let fade = ramp(local, clip.fade_in).min(ramp(rest, clip.fade_out));

        (volume * fade * ramp(local, clip.cross_in) * ramp(rest, clip.cross_out)).max(0.0)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sequence {
    pub(crate) entries: Vec<Entry>,
    duration: f64,
}

/// 并行探测一组素材（按标识去重）
fn probe_all(sources: Vec<&Source>) -> Result<HashMap<String, MediaInfo>> {
    let mut unique: HashMap<String, &Source> = HashMap::new();

    for source in sources {
        unique.entry(source.key()).or_insert(source);
    }

    std::thread::scope(|scope| {
        let handles: Vec<_> = unique.into_iter().map(|(key, source)| (key, scope.spawn(move || probe(source)))).collect();

        handles.into_iter().map(|(key, handle)| Ok((key, handle.join().map_err(|_| Error::Closed)??))).collect()
    })
}

impl Sequence {
    /// 单个素材从头播到尾
    pub fn single(source: impl Into<Source>) -> Result<Sequence> {
        Sequence::new(vec![Clip::new(source)])
    }

    /// 探测各片段的素材并推算时间线位置；探测失败的素材使整个序列失败
    pub fn new(clips: Vec<Clip>) -> Result<Sequence> {
        let infos = probe_all(clips.iter().map(|clip| &clip.source).collect())?;
        let mut entries = Vec::with_capacity(clips.len());

        for clip in clips {
            let info = infos[&clip.source.key()].clone();
            let speed = if clip.speed.is_finite() && clip.speed > 0.0 { clip.speed } else { 1.0 };
            let (src_in, length) = if info.is_image {
                (0.0, clip.duration.unwrap_or(DEFAULT_IMAGE_SECONDS))
            } else {
                let start = clip.in_point.max(0.0);
                let end = match clip.out_point {
                    out if out > 0.0 && info.duration > 0.0 => out.min(info.duration),
                    out if out > 0.0 => out,
                    _ => info.duration,
                };

                (start, (end - start).max(0.0) / speed)
            };

            entries.push(Entry {
                visual: info.has_video,
                audible: info.has_audio && !info.is_image && !clip.muted,
                start: clip.start_on_timeline.max(0.0),
                length,
                src_in,
                speed,
                clip,
                info,
            });
        }

        Ok(Sequence::finish(entries))
    }

    /// 由编辑器的时间线生成：`resolve` 把片段解析成素材来源（返回 `None` 的片段跳过）。
    /// 文字片段不处理，由上层通过 `Overlay` 叠加
    pub fn from_timeline(timeline: &Timeline, resolve: impl Fn(&Item) -> Option<Source>) -> Result<Sequence> {
        let mut resolved: HashMap<&str, Source> = HashMap::new();

        for track in &timeline.tracks {
            for item in track.items.iter().filter(|item| item.has_source()) {
                if let Some(source) = resolve(item) {
                    resolved.insert(item.key.as_str(), source);
                }
            }
        }

        let infos = probe_all(resolved.values().collect())?;
        let source_infos: HashMap<String, SourceInfo> = resolved
            .iter()
            .map(|(key, source)| {
                let info = &infos[&source.key()];
                let kind = if info.is_image {
                    SourceKind::Image
                } else if info.has_video {
                    SourceKind::Video
                } else {
                    SourceKind::Audio
                };

                ((*key).to_owned(), SourceInfo { kind, src: source.key(), duration: info.duration, width: info.width, height: info.height })
            })
            .collect();
        let layout = layout_timeline(timeline, |item| source_infos.get(&item.key));
        let mut entries = Vec::new();

        for (track_index, track) in timeline.tracks.iter().enumerate() {
            if track.kind == TrackKind::Text {
                continue;
            }

            let main = track.is_main();
            let mut before = 0.0;

            for (index, item) in track.items.iter().enumerate() {
                let Some(place) = layout.placements.get(&item.key) else { continue };
                // 与后一段、前一段重叠的时间
                let overlap = if main { place.overlap } else { 0.0 };
                let shared = std::mem::replace(&mut before, overlap);
                let Some(source) = resolved.get(item.key.as_str()) else { continue };
                let info = infos[&source.key()].clone();
                let (src_in, end) = source_span(item, source_infos.get(&item.key));
                let muted = track.muted == Some(true) || item.muted == Some(true);
                let edge = |transition: Option<Transition>| {
                    let duration = edge_length(transition, place.length);

                    transition.filter(|_| duration > 0.0).map(|found| Transition { duration, ..found })
                };
                let (enter, exit) = if main {
                    (edge(track.intro.filter(|_| index == 0)), edge(track.outro.filter(|_| index + 1 == track.items.len())))
                } else {
                    (edge(item.enter), edge(item.exit))
                };
                let seconds = |transition: Option<Transition>| transition.filter(|_| main).map_or(0.0, |found| found.duration);
                let clip = Clip {
                    source: source.clone(),
                    in_point: src_in,
                    out_point: end,
                    speed: speed_of(item),
                    start_on_timeline: place.start,
                    // 主轨在最下面，其余轨道在前的盖住在后的
                    layer: if main { 0 } else { (timeline.tracks.len() - track_index) as i32 },
                    opacity: item.opacity.unwrap_or(1.0),
                    fit: if item.fit.as_deref() == Some("cover") { Fit::Cover } else { Fit::Contain },
                    transform: item.transform.unwrap_or(Transform::IDENTITY),
                    keyframes: item.keyframes.clone().unwrap_or_default(),
                    volume: item.volume.unwrap_or(1.0),
                    muted,
                    fade_in: item.fade_in.unwrap_or(0.0),
                    fade_out: item.fade_out.unwrap_or(0.0),
                    duration: Some(place.length),
                    crop: item.crop.filter(|crop| [crop.left, crop.top, crop.right, crop.bottom].iter().any(|side| *side > 0.0)),
                    grade: item.color.as_ref().and_then(Grade::of),
                    zoom: Some(item.zoom_range()).filter(|zoom| info.is_image && *zoom != (1.0, 1.0)),
                    main,
                    enter,
                    exit,
                    join: item.transition.filter(|_| overlap > 0.0).map(|found| Transition { duration: overlap, ..found }),
                    cross_in: seconds(enter).max(shared),
                    cross_out: seconds(exit).max(overlap),
                };

                entries.push(Entry {
                    visual: track.kind == TrackKind::Video && track.hidden != Some(true) && info.has_video,
                    audible: info.has_audio && !info.is_image && !muted,
                    start: place.start,
                    length: place.length,
                    src_in: if info.is_image { 0.0 } else { src_in },
                    speed: speed_of(item),
                    clip,
                    info,
                });
            }
        }

        let mut sequence = Sequence::finish(entries);

        sequence.duration = sequence.duration.max(layout.duration);

        Ok(sequence)
    }

    fn finish(entries: Vec<Entry>) -> Sequence {
        let duration = entries.iter().map(Entry::end).fold(0.0, f64::max);

        Sequence { entries, duration }
    }

    /// 总时长（秒）
    pub fn duration(&self) -> f64 {
        self.duration
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 有没有要显示画面的片段
    pub fn has_video(&self) -> bool {
        self.entries.iter().any(|entry| entry.visual)
    }

    /// 有没有要发声的片段
    pub fn has_audio(&self) -> bool {
        self.entries.iter().any(|entry| entry.audible)
    }

    /// 画面片段里最高的帧率，没有时为 0
    pub fn fps(&self) -> f64 {
        self.entries.iter().filter(|entry| entry.visual).map(|entry| entry.info.fps).fold(0.0, f64::max)
    }

    /// 默认画布尺寸：第一个画面片段的尺寸，长边不超过 `max_edge`；没有画面片段时为 `None`
    pub fn default_canvas(&self, max_edge: u32) -> Option<(u32, u32)> {
        let entry = self.entries.iter().find(|entry| entry.visual && entry.info.width > 0 && entry.info.height > 0)?;
        let scale = (f64::from(max_edge.max(2)) / f64::from(entry.info.width.max(entry.info.height))).min(1.0);
        // 取偶数，便于之后编码
        let even = |value: f64| (((value * scale).round() as u32).max(2) / 2 * 2).max(2);

        Some((even(f64::from(entry.info.width)), even(f64::from(entry.info.height))))
    }
}
