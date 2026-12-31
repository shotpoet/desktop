//! 时间轴交互里与界面绘制无关的计算：吸附、拖动落点、轨道命中与首尾修剪

use std::collections::HashSet;

use crate::layout::{Layout, Placement, SourceInfo, SourceKind, source_span, speed_of};
use crate::model::{Item, MIN_LENGTH, Timeline, Track, TrackKind};
use crate::ops::round3;

/// 入点、出点、逐帧与分割按 24 帧对齐
pub const EDITOR_FPS: f64 = 24.0;

/// 吸附范围（界面像素）；换算成时间为 `SNAP_RANGE / 每秒像素数`
pub const SNAP_RANGE: f64 = 8.0;

/// 时间吸附到最近的帧边界
pub fn snap_to_frame(time: f64, fps: f64) -> f64 {
    (time * fps).round() / fps
}

fn clamp(value: f64, min: f64, max: f64) -> f64 {
    value.max(min).min(max)
}

/// 时间线所有片段的起止点与 0，用于吸附；`exclude` 为不参与的片段（通常是正在拖动的）
pub fn snap_points(layout: &Layout, exclude: &HashSet<String>) -> Vec<f64> {
    let mut points = vec![0.0];

    for (key, place) in &layout.placements {
        if !exclude.contains(key) {
            points.push(place.start);
            points.push(place.start + place.length);
        }
    }

    points
}

/// 吸附：离 `value` 最近且在 `tolerance` 以内的点，没有时为原值
pub fn snap(value: f64, points: &[f64], tolerance: f64) -> f64 {
    let mut best = value;
    let mut distance = tolerance;

    for point in points {
        let gap = (point - value).abs();

        if gap < distance {
            distance = gap;
            best = *point;
        }
    }

    best
}

/// 拖动非主轨片段时的起点：起点与终点都参与吸附，两边都吸附到点时取位移较小的一边，只有一边吸附到时取这一边；`raw` 为不吸附的起点，`length` 为片段长度
pub fn snap_start(raw: f64, length: f64, points: &[f64], tolerance: f64) -> f64 {
    let head = snap(raw, points, tolerance);
    let end = snap(raw + length, points, tolerance) - length;
    let head_snapped = head != raw;
    let end_snapped = snap(raw + length, points, tolerance) != raw + length;

    match (head_snapped, end_snapped) {
        (true, true) if (end - raw).abs() < (head - raw).abs() => end.max(0.0),
        (false, true) => end.max(0.0),
        _ => head,
    }
}

/// 主轨上 `time` 处的插入序号：中线在 `time` 左侧的片段数，不含 `exclude`
pub fn insert_index(track: &Track, layout: &Layout, time: f64, exclude: Option<&str>) -> usize {
    track
        .items
        .iter()
        .filter(|item| exclude != Some(item.key.as_str()))
        .filter(|item| layout.placements.get(&item.key).is_some_and(|place| time > place.start + place.length / 2.0))
        .count()
}

/// 拖动非主轨片段时落到的轨道：指针所在轨道与原轨道同类、不是主轨且没有锁定时换过去，否则留在原轨道
pub fn drag_target_track(timeline: &Timeline, hovered: Option<usize>, origin: usize) -> usize {
    let kind = timeline.tracks[origin].kind;

    hovered
        .filter(|index| {
            timeline.tracks.get(*index).is_some_and(|track| track.kind == kind && !track.is_main() && !track.locked.unwrap_or(false))
        })
        .unwrap_or(origin)
}

/// 轨道在时间轴内容里的纵向位置
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub top: f64,
    pub height: f64,
}

/// 指针所在的轨道序号，不在任何轨道上时为 `None`；`gap` 为轨道间距，命中范围向两侧各扩半个间距
pub fn lane_at(lanes: &[Lane], y: f64, gap: f64) -> Option<usize> {
    lanes.iter().position(|lane| y >= lane.top - gap / 2.0 && y < lane.top + lane.height + gap / 2.0)
}

/// 素材栏拖来的素材种类
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MaterialKind {
    Video,
    Image,
    Audio,
    Text,
}

impl MaterialKind {
    /// 放进的轨道类型：图片放视频轨
    pub fn track_kind(self) -> TrackKind {
        match self {
            Self::Video | Self::Image => TrackKind::Video,
            Self::Audio => TrackKind::Audio,
            Self::Text => TrackKind::Text,
        }
    }
}

/// 放下的轨道：已有轨道的序号，或新建一条
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DropTrack {
    Existing(usize),
    New,
}

/// 放下的位置：主轨为插入序号 `index`，其余轨道为起点 `start`
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DropTarget {
    pub track: DropTrack,
    pub kind: TrackKind,
    pub index: Option<usize>,
    pub start: Option<f64>,
}

/// 素材拖到时间轴上时的落点：`time` 为指针处的时间，`y` 为指针的纵向位置，`lanes` 为各轨道的纵向位置，`gap` 为轨道间距；
/// 指针在同类且没有锁定的轨道上时放进这条轨道；视频与图片放到轨道下方的空白处时新建叠加轨，其余位置默认放进主轨；其余素材新建一条轨道
pub fn drop_target(
    timeline: &Timeline,
    layout: &Layout,
    lanes: &[Lane],
    gap: f64,
    material: MaterialKind,
    time: f64,
    y: f64,
) -> DropTarget {
    let tracks = &timeline.tracks;
    let kind = material.track_kind();
    let hovered = lane_at(lanes, y, gap);
    let start = time.max(0.0);
    let fits = |index: usize| tracks.get(index).is_some_and(|track| track.kind == kind && !track.locked.unwrap_or(false));

    if let Some(index) = hovered.filter(|index| fits(*index)) {
        let track = &tracks[index];

        return if track.is_main() {
            DropTarget { track: DropTrack::Existing(index), kind, index: Some(insert_index(track, layout, time, None)), start: None }
        } else {
            DropTarget { track: DropTrack::Existing(index), kind, index: None, start: Some(start) }
        };
    }

    let main = tracks.iter().position(Track::is_main);
    let bottom = lanes.iter().fold(0.0_f64, |bottom, lane| bottom.max(lane.top + lane.height));
    let below = y >= bottom + gap;

    if kind == TrackKind::Video
        && !below
        && let Some(main) = main
        && (hovered == Some(main) || hovered.is_none())
        && !tracks[main].locked.unwrap_or(false)
    {
        return DropTarget {
            track: DropTrack::Existing(main),
            kind,
            index: Some(insert_index(&tracks[main], layout, time, None)),
            start: None,
        };
    }

    DropTarget { track: DropTrack::New, kind, index: None, start: Some(start) }
}

/// 拖动片段两端的把手：入点端或出点端
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrimSide {
    In,
    Out,
}

/// 一次修剪的结果：`shift` 为主轨调入点时这一段起点的移动量（秒），界面上这一段右端与其后的片段暂时保持原位；非主轨为 0
#[derive(Clone, Debug, PartialEq)]
pub struct Trimmed {
    pub timeline: Timeline,
    pub shift: f64,
}

/// 修剪片段：`delta` 为指针相对按下时的位移（时间线上的秒）。`item` 取按下时的片段与布局，每次移动都从它算起。
/// 视频与音频调入点与出点（按 24 帧对齐、出点不超过文件、至少 `MIN_LENGTH` 秒时间线长度），图片、文字与素材未知的片段调时长；
/// 已经不足 `MIN_LENGTH` 秒的片段左端只能向左拉长；
/// 非主轨调入点时起点跟着移动、右端不动；出点到文件末尾时记为 0
pub fn trim_item<'a>(
    timeline: &Timeline,
    layout: &Layout,
    resolve: impl Fn(&Item) -> Option<&'a SourceInfo>,
    key: &str,
    side: TrimSide,
    delta: f64,
) -> Option<Trimmed> {
    let (track_index, item) = crate::ops::find_item(timeline, key)?;
    let place = *layout.placements.get(key)?;
    let main = timeline.tracks[track_index].is_main();
    let source = if item.has_source() { resolve(item) } else { None };
    let (patch, shift) = trimmed_clip(item, place, main, source, side, delta);
    let mut next = timeline.clone();
    *next.tracks[track_index].items.iter_mut().find(|item| item.key == key)? = patch;
    Some(Trimmed { timeline: next, shift })
}

/// 按下时的片段与布局决定修剪结果，调用方按片段标识合并到当前时间线
pub fn trimmed_clip(item: &Item, place: Placement, main: bool, source: Option<&SourceInfo>, side: TrimSide, delta: f64) -> (Item, f64) {
    let timed = source.filter(|source| source.kind != SourceKind::Image);
    let mut patch = item.clone();
    let mut shift = 0.0;

    if let Some(source) = timed {
        let span = source_span(item, Some(source));
        let speed = speed_of(item);

        match side {
            TrimSide::In => {
                let value = clamp(snap_to_frame(span.0 + delta * speed, EDITOR_FPS), 0.0, span.0.max(span.1 - MIN_LENGTH * speed));

                patch.source_in = Some(round3(value));
                shift = (value - span.0) / speed;

                if !main {
                    patch.start = Some((place.start + shift).max(0.0));
                }
            }
            TrimSide::Out => {
                let limit = if source.duration > 0.0 { source.duration } else { f64::INFINITY };
                let value = clamp(snap_to_frame(span.1 + delta * speed, EDITOR_FPS), span.0 + MIN_LENGTH * speed, limit);

                patch.source_out = Some(if item.source_out.is_none_or(|out| out == 0.0) {
                    if value >= limit - 1e-3 { 0.0 } else { value }
                } else {
                    round3(value)
                });
            }
        }
    } else {
        match side {
            TrimSide::In => {
                let change = clamp(delta, if main { f64::NEG_INFINITY } else { -place.start }, (place.length - MIN_LENGTH).max(0.0));

                patch.duration = Some(round3(place.length - change));
                shift = change;

                if !main {
                    patch.start = Some(place.start + change);
                }
            }
            TrimSide::Out => patch.duration = Some(round3((place.length + delta).max(MIN_LENGTH))),
        }
    }

    (patch, if main { shift } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::layout::layout_timeline;
    use crate::ops::empty_timeline;

    fn track(key: &str, kind: TrackKind, items: Vec<Item>) -> Track {
        Track {
            key: key.into(),
            kind,
            main: None,
            muted: None,
            hidden: None,
            locked: None,
            subtitles: None,
            intro: None,
            outro: None,
            items,
        }
    }

    fn clip(key: &str, out: f64) -> Item {
        Item { key: key.into(), upload: Some(format!("{key}.mp4")), source_out: Some(out), ..Default::default() }
    }

    fn setup() -> (Timeline, HashMap<String, SourceInfo>) {
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![clip("a", 4.0), clip("b", 4.0)];
        timeline.tracks.insert(0, track("t1", TrackKind::Video, vec![Item { start: Some(5.0), ..clip("o", 2.0) }]));
        timeline.tracks.push(track(
            "t2",
            TrackKind::Text,
            vec![Item { key: "x".into(), start: Some(1.0), duration: Some(2.0), text: Some("字".into()), ..Default::default() }],
        ));

        let sources = ["a", "b", "o"]
            .iter()
            .map(|key| (key.to_string(), SourceInfo { kind: SourceKind::Video, src: String::new(), duration: 10.0, width: 0, height: 0 }))
            .collect();

        (timeline, sources)
    }

    #[test]
    fn snapping() {
        let (timeline, sources) = setup();
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));
        let points = snap_points(&layout, &HashSet::from(["o".to_owned()]));

        assert!(points.contains(&4.0) && points.contains(&8.0) && !points.contains(&7.0));
        assert_eq!(snap(4.2, &points, 0.5), 4.0);
        assert_eq!(snap(4.6, &points, 0.5), 4.6);
        // 终点吸附到 8，起点随之回推
        assert_eq!(snap_start(5.9, 2.0, &points, 0.2), 6.0);
        assert_eq!(snap_start(3.9, 2.0, &points, 0.2), 4.0);
        assert_eq!(snap_start(0.1, 2.0, &points, 0.2), 0.0);
    }

    #[test]
    fn drop_targets() {
        let (timeline, sources) = setup();
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));
        let lanes = [Lane { top: 28.0, height: 52.0 }, Lane { top: 84.0, height: 68.0 }, Lane { top: 156.0, height: 32.0 }];

        assert_eq!(lane_at(&lanes, 100.0, 4.0), Some(1));
        assert_eq!(lane_at(&lanes, 10.0, 4.0), None);

        // 视频落在叠加轨：放进该轨
        let overlay = drop_target(&timeline, &layout, &lanes, 4.0, MaterialKind::Image, 3.0, 40.0);

        assert_eq!((overlay.track, overlay.start), (DropTrack::Existing(0), Some(3.0)));
        // 落在主轨：插入序号取中线之前的片段数（a 中线 2、b 中线 6）
        let main = drop_target(&timeline, &layout, &lanes, 4.0, MaterialKind::Video, 3.0, 100.0);

        assert_eq!((main.track, main.index), (DropTrack::Existing(1), Some(1)));
        // 轨道下方的空白：新建叠加轨；音频落在视频轨上：新建音频轨
        assert_eq!(drop_target(&timeline, &layout, &lanes, 4.0, MaterialKind::Video, 3.0, 250.0).track, DropTrack::New);
        assert_eq!(drop_target(&timeline, &layout, &lanes, 4.0, MaterialKind::Audio, 3.0, 100.0).track, DropTrack::New);
        // 文字轨之外的空白（时间尺上方）：视频默认进主轨
        assert_eq!(drop_target(&timeline, &layout, &lanes, 4.0, MaterialKind::Video, 9.0, 10.0).index, Some(2));

        // 拖动换轨只换到同类的非主轨
        assert_eq!(drag_target_track(&timeline, Some(1), 0), 0);
        assert_eq!(drag_target_track(&timeline, Some(2), 0), 0);
    }

    #[test]
    fn trimming() {
        let (timeline, sources) = setup();
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));
        let resolve = |item: &Item| sources.get(&item.key);

        // 主轨 a（区间 0–4）调入点右移 1 秒：入点 1，起点移动 1
        let result = trim_item(&timeline, &layout, resolve, "a", TrimSide::In, 1.0).unwrap();

        assert_eq!((result.timeline.tracks[1].items[0].source_in, result.shift), (Some(1.0), 1.0));
        // 入点不越过出点减最小长度
        let result = trim_item(&timeline, &layout, resolve, "a", TrimSide::In, 9.0).unwrap();

        assert_eq!(result.timeline.tracks[1].items[0].source_in, Some(3.5));
        // 出点：已设置的出点取毫秒，不超过文件时长
        let result = trim_item(&timeline, &layout, resolve, "a", TrimSide::Out, 20.0).unwrap();

        assert_eq!(result.timeline.tracks[1].items[0].source_out, Some(10.0));
        // 非主轨调入点：起点跟着移动，shift 为 0
        let result = trim_item(&timeline, &layout, resolve, "o", TrimSide::In, 0.5).unwrap();
        let moved = &result.timeline.tracks[0].items[0];

        assert_eq!((moved.source_in, moved.start, result.shift), (Some(0.5), Some(5.5), 0.0));
        // 文字调时长：右端不小于最小长度，左端不越过时间线 0
        let result = trim_item(&timeline, &layout, resolve, "x", TrimSide::Out, -9.0).unwrap();

        assert_eq!(result.timeline.tracks[2].items[0].duration, Some(0.5));

        let result = trim_item(&timeline, &layout, resolve, "x", TrimSide::In, -9.0).unwrap();
        let text = &result.timeline.tracks[2].items[0];

        assert_eq!((text.start, text.duration), (Some(0.0), Some(3.0)));
    }

    #[test]
    fn trimming_short_clips_never_goes_negative() {
        let (mut timeline, sources) = setup();
        let resolve = |item: &Item| sources.get(&item.key);

        timeline.tracks[1].items[0].source_out = Some(0.3);
        timeline.tracks[1].items[1] = Item { source_in: Some(2.0), speed: Some(4.0), ..clip("b", 2.8) };
        timeline.tracks[0].items[0] = Item { start: Some(0.0), ..clip("o", 0.3) };
        timeline.tracks[2].items[0] = Item { start: Some(0.0), duration: Some(0.3), ..timeline.tracks[2].items[0].clone() };

        let layout = layout_timeline(&timeline, resolve);

        for (key, start) in [("a", 0.0), ("b", 2.0), ("o", 0.0)] {
            for delta in [-0.2, 0.0, 0.2] {
                let result = trim_item(&timeline, &layout, resolve, key, TrimSide::In, delta).unwrap();
                let item = crate::ops::find_item(&result.timeline, key).unwrap().1;
                let value = item.source_in.unwrap();

                assert!(value >= 0.0 && value <= start && item.start.unwrap_or(0.0) >= 0.0, "{key} {delta}: {value}");
                assert!(result.shift <= 0.0);
            }
        }

        // 原地按下不改变长度
        let result = trim_item(&timeline, &layout, resolve, "b", TrimSide::In, 0.0).unwrap();

        assert_eq!((result.timeline.tracks[1].items[1].source_in, result.shift), (Some(2.0), 0.0));

        for delta in [-0.2, 0.0, 0.2] {
            let result = trim_item(&timeline, &layout, resolve, "x", TrimSide::In, delta).unwrap();
            let text = &result.timeline.tracks[2].items[0];

            assert_eq!((text.start, text.duration), (Some(0.0), Some(0.3)));
        }
    }
}
