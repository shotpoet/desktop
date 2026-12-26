//! 时间线的结构编辑：新建、查找、删除、分割、复制与移动；输入不可变，返回新的 `Timeline`

use std::collections::HashSet;

use rand::Rng as _;

use crate::layout::{Placement, SourceInfo, SourceKind, item_length, layout_timeline, source_span, speed_of};
use crate::model::{Item, Keyframe, Keyframes, MIN_LENGTH, Timeline, Track};

/// 一次编辑的结果：新时间线与新建片段的标识
#[derive(Clone, Debug, PartialEq)]
pub struct Edited {
    pub timeline: Timeline,
    pub created: String,
}

/// 取到毫秒
pub fn round3(value: f64) -> f64 {
    (value * 1000.0).round() / 1000.0
}

/// 新片段与新轨道的标识：`n` 加 11 位小写字母与数字
pub fn new_key() -> String {
    const ALPHABET: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";

    let mut rng = rand::rng();
    let mut key = String::from("n");

    for _ in 0..11 {
        key.push(ALPHABET[rng.random_range(0..ALPHABET.len())] as char);
    }

    key
}

/// 只有一条空主轨的时间线
pub fn empty_timeline() -> Timeline {
    Timeline::default().normalized()
}

pub fn main_track(timeline: &Timeline) -> Option<&Track> {
    timeline.main_track()
}

/// 按标识找片段，返回所在轨道的序号与片段
pub fn find_item<'a>(timeline: &'a Timeline, key: &str) -> Option<(usize, &'a Item)> {
    timeline.tracks.iter().enumerate().find_map(|(index, track)| track.items.iter().find(|item| item.key == key).map(|item| (index, item)))
}

/// 改动一个片段：由当前片段算出新片段
pub fn update_item(timeline: &Timeline, key: &str, change: impl Fn(&Item) -> Item) -> Timeline {
    let mut next = timeline.clone();

    for track in &mut next.tracks {
        for item in &mut track.items {
            if item.key == key {
                *item = change(item);
            }
        }
    }

    next
}

/// 删除片段；主轨的其余片段顺势补位，留下的转场设置不改动
pub fn remove_items(timeline: &Timeline, keys: &HashSet<String>) -> Timeline {
    let mut next = timeline.clone();

    for track in &mut next.tracks {
        track.items.retain(|item| !keys.contains(&item.key));
    }

    next
}

/// 非主轨的片段按起点排序，主轨保持原顺序
pub fn sort_track(mut track: Track) -> Track {
    if !track.is_main() {
        track.items.sort_by(|a, b| a.start.unwrap_or(0.0).total_cmp(&b.start.unwrap_or(0.0)));
    }

    track
}

/// 片段在时间线上的结束时间
pub fn end_of(place: &Placement) -> f64 {
    place.start + place.length
}

/// 片段的长度，没有素材信息时按 0
pub fn length_of<'a>(item: &Item, resolve: impl Fn(&Item) -> Option<&'a SourceInfo>) -> f64 {
    item_length(item, if item.has_source() { resolve(item) } else { None })
}

/// 把关键帧按 `[from, to]` 切出一段，时间改为相对这一段的起点；切空的参数不保留
fn cut_keyframes(keyframes: &Option<Keyframes>, from: f64, to: f64) -> Option<Keyframes> {
    let keyframes = keyframes.as_ref()?;
    let cut: Keyframes = keyframes
        .iter()
        .map(|(prop, frames)| {
            (
                prop.clone(),
                frames
                    .iter()
                    .filter(|frame| frame.t >= from && frame.t <= to)
                    .map(|frame| Keyframe { t: frame.t - from, ..*frame })
                    .collect::<Vec<_>>(),
            )
        })
        .filter(|(_, frames)| !frames.is_empty())
        .collect();

    if cut.is_empty() { None } else { Some(cut) }
}

/// 在时间线的某一刻分割片段：前一段保留到这一刻，后一段从这一刻接着开始；关键帧按两段各自的时间切开，转场留在后一段末尾；
/// 离片段两端不足 `MIN_LENGTH / 2` 时不分割
pub fn split_item<'a>(timeline: &Timeline, key: &str, time: f64, resolve: impl Fn(&Item) -> Option<&'a SourceInfo>) -> Option<Edited> {
    let (track_index, item) = find_item(timeline, key)?;
    let place = *layout_timeline(timeline, &resolve).placements.get(key)?;
    let local = time - place.start;

    if local < MIN_LENGTH / 2.0 || place.length - local < MIN_LENGTH / 2.0 {
        return None;
    }

    let source = if item.has_source() { resolve(item) } else { None };
    let created = new_key();
    let mut first = Item { fade_out: Some(0.0), transition: None, keyframes: cut_keyframes(&item.keyframes, 0.0, local), ..item.clone() };
    let mut second =
        Item { key: created.clone(), fade_in: Some(0.0), keyframes: cut_keyframes(&item.keyframes, local, place.length), ..item.clone() };

    first.exit = None;
    second.enter = None;
    if let Some(animation) = &mut first.animation {
        animation.out = "none".into();
    }
    if let Some(animation) = &mut second.animation {
        animation.enter = "none".into();
    }

    if item.has_source() && source.is_none_or(|source| source.kind != SourceKind::Image) {
        let cut = round3(source_span(item, source).0 + local * speed_of(item));

        first.source_out = Some(cut);
        second.source_in = Some(cut);
    } else {
        first.duration = Some(local);
        second.duration = Some(place.length - local);
        let (from, to) = item.zoom_range();
        if source.is_some_and(|source| source.kind == SourceKind::Image) && (from != 1.0 || to != 1.0) {
            let zoom = from + (to - from) * local / place.length;
            first.zoom = Some(zoom);
            second.zoom_from = Some(zoom);
        }
    }

    if !timeline.tracks[track_index].is_main() {
        second.start = Some(time);
    }

    let mut next = timeline.clone();
    let items = &mut next.tracks[track_index].items;
    let position = items.iter().position(|entry| entry.key == key)?;

    items[position] = first;
    items.insert(position + 1, second);

    Some(Edited { timeline: next, created })
}

/// 复制片段：主轨紧跟在原片段之后，其余轨道放在原片段结束处；副本不带转场
pub fn duplicate_item<'a>(timeline: &Timeline, key: &str, resolve: impl Fn(&Item) -> Option<&'a SourceInfo>) -> Option<Edited> {
    let (track_index, item) = find_item(timeline, key)?;
    let place = *layout_timeline(timeline, &resolve).placements.get(key)?;
    let created = new_key();
    let mut copy = Item { key: created.clone(), transition: None, ..item.clone() };

    if !timeline.tracks[track_index].is_main() {
        copy.start = Some(place.start + place.length);
    }

    let mut next = timeline.clone();
    let track = &mut next.tracks[track_index];
    let position = track.items.iter().position(|entry| entry.key == key)?;

    track.items.insert(position + 1, copy);
    next.tracks[track_index] = sort_track(next.tracks[track_index].clone());

    Some(Edited { timeline: next, created })
}

/// 主轨重排：把片段放到 `index`（不含它自己的其余片段里的插入序号）；顺序没有变化时返回 `None`
pub fn move_in_main(timeline: &Timeline, key: &str, index: usize) -> Option<Timeline> {
    let (track_index, _) = find_item(timeline, key)?;
    let track = &timeline.tracks[track_index];

    if !track.is_main() {
        return None;
    }

    let mut items = track.items.clone();
    let position = items.iter().position(|item| item.key == key)?;
    let moving = items.remove(position);

    items.insert(index.min(items.len()), moving);

    if items.iter().zip(&track.items).all(|(a, b)| a.key == b.key) {
        return None;
    }

    let mut next = timeline.clone();

    next.tracks[track_index].items = items;

    Some(next)
}

/// 非主轨移动：起点取到毫秒；`target` 为要换到的轨道序号，没有或与原轨道相同时留在原轨道
pub fn move_item(timeline: &Timeline, key: &str, start: f64, target: Option<usize>) -> Option<Timeline> {
    let (from, item) = find_item(timeline, key)?;
    let moved = Item { start: Some(round3(start)), ..item.clone() };
    let to = target.unwrap_or(from);
    let mut next = timeline.clone();

    if to >= next.tracks.len() {
        return None;
    }

    if from == to {
        for entry in &mut next.tracks[from].items {
            if entry.key == key {
                *entry = moved.clone();
            }
        }
    } else {
        next.tracks[from].items.retain(|entry| entry.key != key);
        next.tracks[to].items.push(moved);
    }

    Some(next)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::layout::SourceInfo;
    use crate::model::{Ease, TrackKind, Transition, TransitionKind};

    pub fn video(key: &str, out: f64) -> Item {
        Item { key: key.into(), upload: Some(format!("{key}.mp4")), source_out: Some(out), ..Default::default() }
    }

    fn sources() -> HashMap<String, SourceInfo> {
        ["a", "b", "c", "o"]
            .iter()
            .map(|key| {
                (key.to_string(), SourceInfo { kind: SourceKind::Video, src: key.to_string(), duration: 10.0, width: 1920, height: 1080 })
            })
            .collect()
    }

    fn timeline() -> Timeline {
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![
            Item { transition: Some(Transition { kind: TransitionKind::Fade, duration: 1.0 }), ..video("a", 4.0) },
            video("b", 4.0),
            video("c", 4.0),
        ];
        timeline.tracks.insert(
            0,
            Track {
                key: "t1".into(),
                kind: TrackKind::Video,
                main: None,
                muted: None,
                hidden: None,
                locked: None,
                subtitles: None,
                intro: None,
                outro: None,
                items: vec![Item { start: Some(5.0), ..video("o", 2.0) }],
            },
        );

        timeline
    }

    #[test]
    fn keys_and_find() {
        let key = new_key();

        assert_eq!(key.len(), 12);
        assert!(key.starts_with('n'));
        assert_ne!(key, new_key());

        let timeline = timeline();

        assert_eq!(find_item(&timeline, "b").map(|(index, item)| (index, item.key.as_str())), Some((1, "b")));
        assert!(find_item(&timeline, "x").is_none());
        assert_eq!(main_track(&timeline).unwrap().items.len(), 3);
    }

    #[test]
    fn remove_and_update() {
        let timeline = timeline();
        let removed = remove_items(&timeline, &HashSet::from(["b".to_owned(), "o".to_owned()]));

        assert_eq!(removed.tracks[0].items.len(), 0);
        assert_eq!(removed.tracks[1].items.iter().map(|item| item.key.as_str()).collect::<Vec<_>>(), ["a", "c"]);

        let muted = update_item(&timeline, "b", |item| Item { muted: Some(true), ..item.clone() });

        assert_eq!(find_item(&muted, "b").unwrap().1.muted, Some(true));
        assert_eq!(find_item(&timeline, "b").unwrap().1.muted, None);
    }

    #[test]
    fn split_main_cuts_source_and_keyframes() {
        let sources = sources();
        let mut timeline = timeline();

        timeline.tracks[1].items[1].keyframes = Some(Keyframes::from([(
            "opacity".into(),
            vec![Keyframe { t: 0.0, v: 0.0, ease: None }, Keyframe { t: 3.0, v: 1.0, ease: Some(Ease::InOut) }],
        )]));
        timeline.tracks[1].items[0].transition = None;

        // 主轨 a 长 4、b 从 4 起：在 5 处分割 b，分割点在 b 内 1 秒
        let result = split_item(&timeline, "b", 5.0, |item| sources.get(&item.key)).unwrap();
        let items = &result.timeline.tracks[1].items;

        assert_eq!(items.len(), 4);
        assert_eq!((items[1].source_out, items[2].source_in), (Some(1.0), Some(1.0)));
        assert_eq!(items[2].key, result.created);
        assert_eq!(items[1].keyframes.as_ref().unwrap()["opacity"].len(), 1);
        assert_eq!(items[2].keyframes.as_ref().unwrap()["opacity"][0], Keyframe { t: 2.0, v: 1.0, ease: Some(Ease::InOut) });
        assert_eq!((items[1].fade_out, items[2].fade_in), (Some(0.0), Some(0.0)));

        // 离端点太近时不分割
        assert!(split_item(&timeline, "b", 4.1, |item| sources.get(&item.key)).is_none());
    }

    #[test]
    fn split_overlay_sets_start() {
        let sources = sources();
        let result = split_item(&timeline(), "o", 6.0, |item| sources.get(&item.key)).unwrap();
        let items = &result.timeline.tracks[0].items;

        assert_eq!((items[0].source_out, items[1].start, items[1].source_in), (Some(1.0), Some(6.0), Some(1.0)));
    }

    #[test]
    fn duplicate_places_after_original() {
        let sources = sources();
        let timeline = timeline();
        let main = duplicate_item(&timeline, "a", |item| sources.get(&item.key)).unwrap();
        let overlay = duplicate_item(&timeline, "o", |item| sources.get(&item.key)).unwrap();

        assert_eq!(main.timeline.tracks[1].items[1].key, main.created);
        assert!(main.timeline.tracks[1].items[1].transition.is_none());
        assert_eq!(overlay.timeline.tracks[0].items[1].start, Some(7.0));
    }

    #[test]
    fn moves() {
        let timeline = timeline();
        let reordered = move_in_main(&timeline, "a", 2).unwrap();

        assert_eq!(reordered.tracks[1].items.iter().map(|item| item.key.as_str()).collect::<Vec<_>>(), ["b", "c", "a"]);
        assert!(move_in_main(&timeline, "a", 0).is_none());

        let moved = move_item(&timeline, "o", 1.23456, None).unwrap();

        assert_eq!(moved.tracks[0].items[0].start, Some(1.235));
    }
}
