//! 把片段放进时间线：找空闲轨道、加入素材与文字、分离原声、设置主轨转场

use crate::fx::{Effect, Fx, set_transition_pack};
use crate::interaction::{DropTarget, DropTrack, MaterialKind};
use crate::layout::{Layout, Placement};
use crate::model::{Item, Timeline, Track, TrackKind, Transform, Transition, TransitionKind};
use crate::ops::{Edited, find_item, new_key};
use crate::text::{Opening, TextPresetKey, text_item};

/// 叠加轨上的视频与图片（画中画）默认缩小到 40% 放在右上角
pub const OVERLAY_TRANSFORM: Transform = Transform { x: 0.25, y: -0.25, scale: 0.4, rotation: 0.0, flip_x: None, flip_y: None };

/// 素材没有时长信息时加入的默认时长（秒）
pub const DEFAULT_SECONDS: f64 = 3.0;

/// 新转场的默认时长（秒）
pub const DEFAULT_TRANSITION: f64 = 0.5;

fn new_track(kind: TrackKind, subtitles: bool, items: Vec<Item>) -> Track {
    Track {
        key: new_key(),
        kind,
        main: None,
        muted: None,
        hidden: None,
        locked: None,
        subtitles: subtitles.then_some(true),
        intro: None,
        outro: None,
        items,
    }
}

/// 同类非主轨里在 `[start, end)` 没有片段的一条，没有时为 `None`；`subtitles` 区分字幕轨与普通文字轨
pub fn free_track(tracks: &[Track], kind: TrackKind, start: f64, end: f64, layout: &Layout, subtitles: bool) -> Option<usize> {
    tracks.iter().position(|track| {
        !track.is_main()
            && !track.locked.unwrap_or(false)
            && track.kind == kind
            && track.subtitles.unwrap_or(false) == subtitles
            && track.items.iter().all(|item| {
                layout.placements.get(&item.key).is_none_or(|place| place.start + place.length <= start + 1e-3 || place.start >= end - 1e-3)
            })
    })
}

/// 把片段放进一条同类的空闲轨道，没有时新建一条（叠加的视频与文字在最上面，音频在最下面）；`tracks` 原地改动
pub fn place_in(tracks: &mut Vec<Track>, kind: TrackKind, item: Item, length: f64, layout: &Layout) {
    let start = item.start.unwrap_or(0.0);
    let subtitles = item.subtitle.unwrap_or(false);

    if let Some(index) = free_track(tracks, kind, start, start + length, layout, subtitles) {
        tracks[index].items.push(item);

        return;
    }

    let track = new_track(kind, subtitles, vec![item]);

    if kind == TrackKind::Audio { tracks.push(track) } else { tracks.insert(0, track) }
}

pub fn place_on_track(timeline: &Timeline, kind: TrackKind, item: Item, length: f64, layout: &Layout) -> Timeline {
    let mut next = timeline.clone();

    place_in(&mut next.tracks, kind, item, length, layout);

    next
}

/// 素材栏里的一项素材：`item` 为要加入的片段（键会被替换），`seconds` 为时长，未知时为 0
#[derive(Clone, Debug)]
pub struct Material {
    pub kind: MaterialKind,
    pub item: Item,
    pub seconds: f64,
}

/// 加入素材：没有 `target` 时视频与图片接在主轨末尾（主轨不可用时放到 `now` 处新建的叠加轨），其余放到 `now` 处一条空闲的同类轨道；
/// 有 `target`（放到时间轴上）时按放下的位置，非主轨的视频与图片缩小放在右上角
pub fn insert_material(timeline: &Timeline, layout: &Layout, material: &Material, target: Option<&DropTarget>, now: f64) -> Option<Edited> {
    let key = new_key();
    let kind = material.kind.track_kind();
    let mut tracks = timeline.tracks.clone();
    let main = tracks.iter().position(Track::is_main);
    let seconds = if material.seconds > 0.0 { material.seconds } else { DEFAULT_SECONDS };
    let overlay = (kind == TrackKind::Video).then_some(OVERLAY_TRANSFORM);

    if target.is_none() && kind != TrackKind::Video {
        place_in(&mut tracks, kind, Item { key: key.clone(), start: Some(now), ..material.item.clone() }, seconds, layout);
    } else {
        let target = target.copied().unwrap_or_else(|| match main.filter(|main| !tracks[*main].locked.unwrap_or(false)) {
            Some(main) => DropTarget { track: DropTrack::Existing(main), kind, index: None, start: None },
            None => DropTarget { track: DropTrack::New, kind, index: None, start: Some(now) },
        });

        match target.track {
            DropTrack::New => {
                let item = Item { key: key.clone(), start: Some(target.start.unwrap_or(0.0)), transform: overlay, ..material.item.clone() };
                let track = new_track(kind, false, vec![item]);

                if kind == TrackKind::Audio { tracks.push(track) } else { tracks.insert(0, track) }
            }
            DropTrack::Existing(index) => {
                let track = tracks.get_mut(index)?;
                let item = if track.is_main() {
                    Item { key: key.clone(), ..material.item.clone() }
                } else {
                    Item { key: key.clone(), start: Some(target.start.unwrap_or(0.0)), transform: overlay, ..material.item.clone() }
                };
                let position =
                    if track.is_main() { target.index.unwrap_or(track.items.len()).min(track.items.len()) } else { track.items.len() };

                track.items.insert(position, item);
            }
        }
    }

    Some(Edited { timeline: Timeline { tracks, ratio: timeline.ratio.clone() }, created: key })
}

/// 加为画中画：放到 `now` 处一条空闲的叠加视频轨，缩小放在右上角
pub fn add_overlay(timeline: &Timeline, layout: &Layout, material: &Material, now: f64) -> Edited {
    let item = Item { key: new_key(), start: Some(now), transform: Some(OVERLAY_TRANSFORM), ..material.item.clone() };
    let created = item.key.clone();
    let seconds = if material.seconds > 0.0 { material.seconds } else { DEFAULT_SECONDS };

    Edited { timeline: place_on_track(timeline, TrackKind::Video, item, seconds, layout), created }
}

/// 加入文字：按预设的样式、位置与动画，放到 `now` 处一条空闲的文字轨，时长 3 秒；字幕预设放进字幕轨
pub fn add_text(timeline: &Timeline, layout: &Layout, preset: TextPresetKey, now: f64) -> Edited {
    let item = text_item(preset, now);
    let created = item.key.clone();

    Edited { timeline: place_on_track(timeline, TrackKind::Text, item, DEFAULT_SECONDS, layout), created }
}

/// 加入片头模板：各段文字从时间线开头起放到空闲的文字轨，主轨换上模板的片头转场；主轨比片头短时，文字在主轨结尾处结束，至少留 1 秒。
/// `label` 给出各段文字的内容；返回标题片段与文字都已显示的一刻
pub fn add_opening(timeline: &Timeline, layout: &Layout, opening: &Opening, label: impl Fn(TextPresetKey) -> String) -> (Edited, f64) {
    let mut next = timeline.clone();
    let mut layout = layout.clone();
    let mut end = f64::INFINITY;

    // 有素材的时长还没读到时不按主轨的长度截短
    let measured = timeline
        .tracks
        .iter()
        .flat_map(|track| &track.items)
        .all(|item| layout.placements.get(&item.key).is_some_and(|place| place.length > 0.0));

    if let Some(track) = next.tracks.iter_mut().find(|track| track.is_main() && !track.items.is_empty()) {
        track.intro = Some(opening.intro);

        if measured {
            end = track.items.iter().map(|item| layout.placements[&item.key]).map(|place| place.start + place.length).fold(0.0, f64::max);
        }
    }

    let mut created = String::new();
    let mut shown: f64 = 0.0;

    for text in &opening.texts {
        let length = text.duration.min((end - text.start).max(1.0));
        let item = Item {
            key: new_key(),
            text: Some(label(text.role)),
            style: Some(text.style.clone()),
            transform: Some(text.transform),
            animation: Some(text.animation.clone()),
            duration: Some(length),
            start: Some(text.start),
            ..Default::default()
        };
        let key = item.key.clone();

        place_in(&mut next.tracks, TrackKind::Text, item, length, &layout);
        layout.placements.insert(key.clone(), Placement { start: text.start, length, track: 0, index: 0, overlap: 0.0 });
        shown = shown.max(text.start + text.animation.duration);

        if text.role == TextPresetKey::Title {
            created = key;
        }
    }

    (Edited { timeline: next, created }, shown)
}

/// 分离原声：视频片段静音，同一素材的声音成为音频轨上的片段，起点、入出点、速度、音量（含音量关键帧）与淡入淡出相同
pub fn detach_audio(timeline: &Timeline, layout: &Layout, key: &str) -> Option<Edited> {
    let (_, item) = find_item(timeline, key)?;
    let place = layout.placements.get(key)?;
    let keyframes = item
        .keyframes
        .as_ref()
        .and_then(|keyframes| keyframes.get("volume"))
        .map(|frames| [("volume".to_owned(), frames.clone())].into_iter().collect());
    let audio = Item {
        key: new_key(),
        shot: item.shot.clone(),
        media: item.media.clone(),
        upload: item.upload.clone(),
        board_node: item.board_node.clone(),
        version: item.version,
        output_index: item.output_index,
        source_in: item.source_in,
        source_out: item.source_out,
        speed: item.speed,
        volume: item.volume,
        fade_in: item.fade_in,
        fade_out: item.fade_out,
        keyframes,
        start: Some(place.start),
        fx: item.fx.as_ref().and_then(|fx| {
            let sound = Fx { effects: fx.effects.clone(), curve: fx.curve.clone(), ..Default::default() };

            (sound != Fx::default()).then_some(sound)
        }),
        ..Default::default()
    };
    let created = audio.key.clone();
    let mut next = timeline.clone();

    for track in &mut next.tracks {
        for entry in &mut track.items {
            if entry.key == key {
                entry.muted = Some(true);
            }
        }
    }

    place_in(&mut next.tracks, TrackKind::Audio, audio, place.length, layout);

    Some(Edited { timeline: next, created })
}

/// 转场的位置：片头、两个片段之间、片尾
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransitionPlace {
    Intro,
    Join,
    Outro,
}

/// 全部转场类型
pub const TRANSITION_KINDS: [TransitionKind; 11] = [
    TransitionKind::Fade,
    TransitionKind::Black,
    TransitionKind::White,
    TransitionKind::SlideLeft,
    TransitionKind::SlideRight,
    TransitionKind::SlideUp,
    TransitionKind::SlideDown,
    TransitionKind::WipeLeft,
    TransitionKind::WipeRight,
    TransitionKind::Circle,
    TransitionKind::Zoom,
];

/// 片头与片尾可选的转场：叠化在两端与黑场相同，不单列
pub fn edge_transition_kinds() -> Vec<TransitionKind> {
    TRANSITION_KINDS.into_iter().filter(|kind| *kind != TransitionKind::Fade).collect()
}

/// 叠加画面的入场与出场可选的转场：从透明进入、退到透明，没有黑场与白场
pub fn overlay_transition_kinds() -> Vec<TransitionKind> {
    TRANSITION_KINDS.into_iter().filter(|kind| !matches!(kind, TransitionKind::Black | TransitionKind::White)).collect()
}

/// 改转场的类型：时长沿用原来的，没有时为 `DEFAULT_TRANSITION`；`kind` 为空时取消转场
pub fn with_transition_kind(current: Option<Transition>, kind: Option<TransitionKind>) -> Option<Transition> {
    kind.map(|kind| Transition { kind, duration: current.map_or(DEFAULT_TRANSITION, |transition| transition.duration) })
}

/// 播放头所在接缝之前的主轨片段：选中的主轨片段（后面还有片段）优先，否则为播放头所在的片段（后面还有片段时）
pub fn join_at(timeline: &Timeline, layout: &Layout, selected: &[String], time: f64) -> Option<String> {
    let main = timeline.main_track()?;
    let joins = &main.items[..main.items.len().saturating_sub(1)];

    joins
        .iter()
        .find(|item| selected.contains(&item.key))
        .or_else(|| joins.iter().find(|item| layout.placements.get(&item.key).is_some_and(|place| time < place.start + place.length)))
        .map(|item| item.key.clone())
}

/// 设置主轨转场：片头与片尾记在主轨上、跟随第一段与最后一段；接缝处记在前一个片段上，`all` 时设到全部接缝，否则只设 `target`；`kind` 为空时取消；
/// `pack` 为接缝处的转场包；没有可设的位置时返回 `None`
pub fn apply_transition(
    timeline: &Timeline,
    kind: Option<TransitionKind>,
    place: TransitionPlace,
    target: Option<&str>,
    all: bool,
    pack: Option<&Effect>,
) -> Option<Timeline> {
    let mut next = timeline.clone();
    let main = next.tracks.iter_mut().find(|track| track.is_main())?;

    match place {
        TransitionPlace::Intro | TransitionPlace::Outro => {
            main.items.first()?;

            let slot = if place == TransitionPlace::Intro { &mut main.intro } else { &mut main.outro };

            *slot = with_transition_kind(*slot, kind);
        }
        TransitionPlace::Join => {
            if !all && target.is_none() {
                return None;
            }

            let last = main.items.len().saturating_sub(1);

            for (index, item) in main.items.iter_mut().enumerate() {
                if if all { index < last } else { Some(item.key.as_str()) == target } {
                    item.transition = with_transition_kind(item.transition, kind);
                    *item = set_transition_pack(item, pack.cloned());
                }
            }
        }
    }

    Some(next)
}

/// 重置片段的转场：主轨清掉所在位置的片头、片尾与接缝转场，其余轨道清掉入场与出场
pub fn reset_transition(timeline: &Timeline, key: &str) -> Timeline {
    let mut next = timeline.clone();

    for track in &mut next.tracks {
        let first = track.items.first().is_some_and(|item| item.key == key);
        let last = track.items.last().is_some_and(|item| item.key == key);
        let main = track.is_main();

        if main && first {
            track.intro = None;
        }

        if main && last {
            track.outro = None;
        }

        for item in track.items.iter_mut().filter(|item| item.key == key) {
            if main {
                item.transition = None;
                *item = set_transition_pack(item, None);
            } else {
                item.enter = None;
                item.exit = None;
            }
        }
    }

    next
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::layout::{SourceInfo, SourceKind, layout_timeline};
    use crate::model::Keyframe;
    use crate::ops::empty_timeline;

    fn sources() -> HashMap<String, SourceInfo> {
        ["a", "b", "o"]
            .iter()
            .map(|key| (key.to_string(), SourceInfo { kind: SourceKind::Video, src: String::new(), duration: 10.0, width: 0, height: 0 }))
            .collect()
    }

    fn clip(key: &str, out: f64) -> Item {
        Item { key: key.into(), upload: Some(format!("{key}.mp4")), source_out: Some(out), ..Default::default() }
    }

    #[test]
    fn free_track_and_placement() {
        let sources = sources();
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![clip("a", 4.0)];

        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));
        // 没有叠加轨：新建在最上面
        let first = place_on_track(&timeline, TrackKind::Video, Item { start: Some(1.0), ..clip("o", 2.0) }, 2.0, &layout);

        assert_eq!((first.tracks.len(), first.tracks[0].items[0].key.as_str()), (2, "o"));

        // 时间不重叠时放进同一条轨道，重叠时新建
        let layout = layout_timeline(&first, |item| sources.get(&item.key));
        let apart = place_on_track(&first, TrackKind::Video, Item { start: Some(3.0), ..clip("b", 2.0) }, 2.0, &layout);
        let overlap = place_on_track(&first, TrackKind::Video, Item { start: Some(2.0), ..clip("b", 2.0) }, 2.0, &layout);

        assert_eq!((apart.tracks.len(), overlap.tracks.len()), (2, 3));
        // 音频新建在最下面；字幕与普通文字不混放
        let audio = place_on_track(&first, TrackKind::Audio, Item { start: Some(0.0), ..clip("b", 2.0) }, 2.0, &layout);

        assert_eq!(audio.tracks.last().unwrap().kind, TrackKind::Audio);

        let text = add_text(&first, &layout, TextPresetKey::Title, 0.0);
        let layout2 = layout_timeline(&text.timeline, |item| sources.get(&item.key));
        let caption = add_text(&text.timeline, &layout2, TextPresetKey::Caption, 5.0);

        assert_eq!(caption.timeline.tracks.len(), text.timeline.tracks.len() + 1);
    }

    #[test]
    fn insert_and_detach() {
        let sources = sources();
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![clip("a", 4.0)];

        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));
        let material = Material { kind: MaterialKind::Video, item: clip("b", 3.0), seconds: 3.0 };
        let appended = insert_material(&timeline, &layout, &material, None, 0.0).unwrap();

        assert_eq!(appended.timeline.tracks[0].items.len(), 2);
        assert_eq!(appended.timeline.tracks[0].items[1].key, appended.created);

        let target = DropTarget { track: DropTrack::New, kind: TrackKind::Video, index: None, start: Some(2.0) };
        let dropped = insert_material(&timeline, &layout, &material, Some(&target), 0.0).unwrap();

        assert_eq!(
            (dropped.timeline.tracks[0].items[0].start, dropped.timeline.tracks[0].items[0].transform),
            (Some(2.0), Some(OVERLAY_TRANSFORM))
        );

        // 分离原声：原片段静音，音频轨上的片段起点相同，只带音量关键帧
        let mut with_keys = timeline.clone();

        with_keys.tracks[0].items[0].keyframes = Some(
            [
                ("volume".to_owned(), vec![Keyframe { t: 0.0, v: 0.5, ease: None }]),
                ("x".to_owned(), vec![Keyframe { t: 0.0, v: 0.1, ease: None }]),
            ]
            .into_iter()
            .collect(),
        );

        let detached = detach_audio(&with_keys, &layout, "a").unwrap();

        assert_eq!(detached.timeline.tracks[0].items[0].muted, Some(true));

        let audio = detached.timeline.tracks.last().unwrap();

        assert_eq!((audio.kind, audio.items[0].start, audio.items[0].keyframes.as_ref().unwrap().len()), (TrackKind::Audio, Some(0.0), 1));
    }

    #[test]
    fn transitions() {
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![clip("a", 4.0), clip("b", 4.0), clip("c", 4.0)];

        let sources = sources();
        let layout = layout_timeline(&timeline, |item| sources.get(&item.key));

        assert_eq!(join_at(&timeline, &layout, &[], 5.0).as_deref(), Some("b"));
        assert_eq!(join_at(&timeline, &layout, &["c".into()], 5.0).as_deref(), Some("b"));
        assert_eq!(join_at(&timeline, &layout, &["a".into()], 5.0).as_deref(), Some("a"));
        assert_eq!(join_at(&timeline, &layout, &[], 99.0), None);

        let all = apply_transition(&timeline, Some(TransitionKind::Circle), TransitionPlace::Join, None, true, None).unwrap();

        assert_eq!(all.tracks[0].items.iter().map(|item| item.transition.is_some()).collect::<Vec<_>>(), [true, true, false]);
        assert_eq!(all.tracks[0].items[0].transition.unwrap().duration, DEFAULT_TRANSITION);

        let intro = apply_transition(&timeline, Some(TransitionKind::Black), TransitionPlace::Intro, None, false, None).unwrap();

        assert_eq!(intro.tracks[0].intro.unwrap().kind, TransitionKind::Black);
        assert!(apply_transition(&empty_timeline(), Some(TransitionKind::Black), TransitionPlace::Outro, None, false, None).is_none());

        let cleared = reset_transition(&intro, "a");

        assert!(cleared.tracks[0].intro.is_none());
        assert!(edge_transition_kinds().len() == 10 && overlay_transition_kinds().len() == 9);
    }

    #[test]
    fn opening_ends_with_the_main_track() {
        let mut timeline = empty_timeline();

        timeline.tracks[0].items = vec![Item { duration: Some(3.0), ..clip("a", 3.0) }];

        let layout = Layout {
            placements: [("a".to_owned(), Placement { start: 0.0, length: 3.0, track: 0, index: 0, overlap: 0.0 })].into(),
            duration: 3.0,
        };
        let [cinema, ..] = crate::text::openings();
        let (edited, shown) = add_opening(&timeline, &layout, &cinema, |role| role.as_str().to_owned());
        let tracks = &edited.timeline.tracks;

        // 标题与副标题时间重叠，分在两条文字轨上，都在主轨结尾处结束
        assert_eq!(tracks.iter().map(|track| track.kind).collect::<Vec<_>>(), [TrackKind::Text, TrackKind::Text, TrackKind::Video]);
        assert_eq!((tracks[1].items[0].text.as_deref(), tracks[1].items[0].duration), (Some("title"), Some(2.4)));
        assert_eq!((tracks[0].items[0].text.as_deref(), tracks[0].items[0].duration), (Some("subtitle"), Some(1.6)));
        assert_eq!((tracks[2].intro, tracks[1].items[0].key == edited.created), (Some(cinema.intro), true));
        assert!((shown - 2.2).abs() < 1e-9);
    }
}
