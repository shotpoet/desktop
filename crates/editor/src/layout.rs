//! 时间线的布局与取值规则

use std::collections::HashMap;

use crate::fx::source_elapsed;
use crate::model::{Item, Keyframe, MAX_TRANSITION, Timeline, Transform, Transition};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Video,
    Image,
    Audio,
}

/// 片段素材的信息：`duration` 为文件时长（未知时为 0），`width`、`height` 为画面尺寸（未知时为 0）
#[derive(Clone, Debug)]
pub struct SourceInfo {
    pub kind: SourceKind,
    pub src: String,
    pub duration: f64,
    pub width: u32,
    pub height: u32,
}

/// 片段在时间线上的位置：`track` 为所在轨道的序号，`index` 为在轨道里的序号；主轨片段另带与下一个片段之间的转场长度 `overlap`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub start: f64,
    pub length: f64,
    pub track: usize,
    pub index: usize,
    pub overlap: f64,
}

#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub placements: HashMap<String, Placement>,
    pub duration: f64,
}

pub fn speed_of(item: &Item) -> f64 {
    item.speed.filter(|speed| *speed != 0.0).unwrap_or(1.0)
}

/// 片段在素材里的播放区间（秒）：出点为 0 时到文件末尾，出点超过文件时长时按文件时长截断；图片与文字为时长
pub fn source_span(item: &Item, source: Option<&SourceInfo>) -> (f64, f64) {
    if !item.has_source() {
        return (0.0, item.duration.unwrap_or(0.0));
    }

    if source.is_some_and(|source| source.kind == SourceKind::Image) {
        return (0.0, item.duration.unwrap_or(3.0));
    }

    let duration = source.map_or(0.0, |source| source.duration);
    let start = item.source_in.unwrap_or(0.0);
    let end = match item.source_out.filter(|out| *out != 0.0) {
        Some(out) if duration > 0.0 => out.min(duration),
        Some(out) => out,
        None => duration,
    };

    (start, end.max(start))
}

/// 片段在时间线上的长度：素材区间除以速度
pub fn item_length(item: &Item, source: Option<&SourceInfo>) -> f64 {
    let (start, end) = source_span(item, source);

    (end - start) / speed_of(item)
}

/// 主轨转场的实际长度：不超过相邻两个片段各自长度的一半
pub fn transition_length(item: &Item, length: f64, next: f64) -> f64 {
    let Some(transition) = item.transition else { return 0.0 };

    transition.duration.min(MAX_TRANSITION).min(length / 2.0).min(next / 2.0).max(0.0)
}

/// 片头、片尾、入场与出场转场的实际长度：不超过片段长度的一半，不改变片段在时间线上的位置
pub fn edge_length(transition: Option<Transition>, length: f64) -> f64 {
    let Some(transition) = transition else { return 0.0 };

    transition.duration.min(MAX_TRANSITION).min(length / 2.0).max(0.0)
}

/// 时间线的布局：主轨按顺序推算起点（转场处后一个片段提前开始），其余轨道取片段的 `start`；总时长为各片段末尾的最大值
pub fn layout_timeline<'a>(timeline: &Timeline, resolve: impl Fn(&Item) -> Option<&'a SourceInfo>) -> Layout {
    let mut layout = Layout::default();

    for (track_index, track) in timeline.tracks.iter().enumerate() {
        let lengths: Vec<f64> =
            track.items.iter().map(|item| item_length(item, if item.has_source() { resolve(item) } else { None })).collect();
        let mut cursor = 0.0;

        for (index, item) in track.items.iter().enumerate() {
            let length = lengths[index];
            let overlap =
                if track.is_main() && index + 1 < track.items.len() { transition_length(item, length, lengths[index + 1]) } else { 0.0 };
            let start = if track.is_main() { cursor } else { item.start.unwrap_or(0.0) };

            layout.placements.insert(item.key.clone(), Placement { start, length, track: track_index, index, overlap });
            layout.duration = layout.duration.max(start + length);
            cursor = start + length - overlap;
        }
    }

    layout
}

/// 关键帧插值：没有关键帧时为 `base`；时间早于第一帧或晚于最后一帧时取两端的值
pub fn key_value(frames: Option<&[Keyframe]>, time: f64, base: f64) -> f64 {
    let Some(frames) = frames.filter(|frames| !frames.is_empty()) else { return base };

    if time <= frames[0].t {
        return frames[0].v;
    }

    let last = frames[frames.len() - 1];
    if time >= last.t {
        return last.v;
    }

    let index = frames.iter().position(|frame| frame.t > time).unwrap_or(frames.len() - 1);
    let (a, b) = (frames[index - 1], frames[index]);
    let mut progress = (time - a.t) / (b.t - a.t).max(1e-6);

    if a.ease == Some(crate::model::Ease::InOut) {
        progress = if progress < 0.5 { 2.0 * progress * progress } else { 1.0 - (-2.0 * progress + 2.0).powi(2) / 2.0 };
    }

    a.v + (b.v - a.v) * progress
}

fn frames<'a>(item: &'a Item, prop: &str) -> Option<&'a [Keyframe]> {
    item.keyframes.as_ref()?.get(prop).map(Vec::as_slice)
}

/// 片段在某一刻的画面参数（关键帧优先）；`local` 为相对片段起点的时间；返回变换与不透明度
pub fn transform_at(item: &Item, local: f64) -> (Transform, f64) {
    let base = item.transform.unwrap_or(Transform::IDENTITY);

    (
        Transform {
            x: key_value(frames(item, "x"), local, base.x),
            y: key_value(frames(item, "y"), local, base.y),
            scale: key_value(frames(item, "scale"), local, base.scale),
            rotation: key_value(frames(item, "rotation"), local, base.rotation),
            flip_x: base.flip_x,
            flip_y: base.flip_y,
        },
        key_value(frames(item, "opacity"), local, item.opacity.unwrap_or(1.0)),
    )
}

/// 片段在某一刻的音量：音量（关键帧优先）乘以淡入淡出
pub fn volume_at(item: &Item, local: f64, length: f64) -> f64 {
    let volume = key_value(frames(item, "volume"), local, item.volume.unwrap_or(1.0));
    let fade_in = item.fade_in.filter(|fade| *fade != 0.0).map_or(1.0, |fade| (local / fade).min(1.0));
    let fade_out = item.fade_out.filter(|fade| *fade != 0.0).map_or(1.0, |fade| ((length - local) / fade).min(1.0));

    (volume * fade_in.min(fade_out).clamp(0.0, 1.0)).max(0.0)
}

/// 时间线上某一刻落在片段的哪个素材时间
pub fn source_time_at(item: &Item, source: Option<&SourceInfo>, local: f64) -> f64 {
    source_span(item, source).0 + source_elapsed(item, local, item_length(item, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Keyframes, TransitionKind};

    fn clip(key: &str, out: f64, transition: Option<f64>) -> Item {
        Item {
            key: key.into(),
            upload: Some(format!("{key}.mp4")),
            source_out: Some(out),
            transition: transition.map(|duration| Transition { kind: TransitionKind::Fade, duration }),
            ..Default::default()
        }
    }

    #[test]
    fn json_roundtrip_and_layout() {
        let json = r##"{"tracks":[{"key":"main","kind":"video","main":true,"intro":{"kind":"black","duration":0.5},
            "items":[{"key":"a","upload":"a.mp4","in":1,"out":5,"transition":{"kind":"slideLeft","duration":1},"fadeIn":0.2},
                     {"key":"b","media":"m1","out":4,"speed":2,"keyframes":{"opacity":[{"t":0,"v":0},{"t":1,"v":1,"ease":"inOut"}]}}]},
            {"key":"t1","kind":"text","items":[{"key":"x","start":1.5,"duration":2,"text":"你好","style":{"font":"Noto","size":0.05,"weight":700,"color":"#fff","align":"center","lineHeight":1.2,"width":0.8},"animation":{"in":"fade","out":"none","duration":0.3}}]},
            {"key":"a1","kind":"audio","items":null}]}"##;
        let timeline: Timeline = serde_json::from_str(json).unwrap();

        // 往返后语义一致
        let again: Timeline = serde_json::from_str(&serde_json::to_string(&timeline).unwrap()).unwrap();
        assert_eq!(timeline, again);
        assert!(timeline.tracks[2].items.is_empty());

        let sources = HashMap::from([
            ("a".to_owned(), SourceInfo { kind: SourceKind::Video, src: "a".into(), duration: 10.0, width: 1920, height: 1080 }),
            ("b".to_owned(), SourceInfo { kind: SourceKind::Video, src: "b".into(), duration: 8.0, width: 1920, height: 1080 }),
        ]);
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));

        // a：区间 1–5，长 4；b：区间 0–4、2 倍速，长 2；转场取 min(1, 4/2, 2/2) = 1
        let a = layout.placements["a"];
        let b = layout.placements["b"];
        assert_eq!((a.start, a.length, a.overlap), (0.0, 4.0, 1.0));
        assert_eq!((b.start, b.length), (3.0, 2.0));
        assert_eq!(layout.duration, 5.0);
        assert_eq!(layout.placements["x"].start, 1.5);
    }

    #[test]
    fn keyframes_and_volume() {
        let item = Item {
            key: "k".into(),
            keyframes: Some(Keyframes::from([(
                "opacity".into(),
                vec![Keyframe { t: 0.0, v: 0.0, ease: None }, Keyframe { t: 2.0, v: 1.0, ease: None }],
            )])),
            fade_in: Some(1.0),
            fade_out: Some(1.0),
            ..clip("k", 4.0, None)
        };

        assert_eq!(transform_at(&item, 1.0).1, 0.5);
        assert_eq!(transform_at(&item, 5.0).1, 1.0);
        assert_eq!(volume_at(&item, 0.5, 4.0), 0.5);
        assert_eq!(volume_at(&item, 2.0, 4.0), 1.0);
        assert_eq!(volume_at(&item, 3.5, 4.0), 0.5);
    }
}
