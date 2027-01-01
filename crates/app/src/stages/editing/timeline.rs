//! 多轨时间轴：工具条、时间尺、轨道头、片段块（缩略图条与波形）、转场与关键帧标记、播放头，以及拖动、修剪、框选与定位

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{
    DropTarget, DropTrack, Edit, Item, Lane, Layout, MaterialKind, Placement, SNAP_RANGE, SourceKind, Timeline, Track, TrackKind, TrimSide,
    drag_target_track, drop_target, edge_length, find_item, insert_index, item_length, keyframe_times, lane_at, move_in_main, move_item,
    snap_points, snap_start, source_elapsed, source_span, speed_of, transition_length, trimmed_clip,
};

use super::bar::Action;
use super::widgets::{Tip as _, divider, drop_button, inset_ring, inset_ring2, tool_button};
use super::{EditingStage, Gesture, HEADER, INSET, LANE_GAP, Look, MaterialTab, PropTab, RULER, TAIL};
use crate::i18n::t;
use crate::images::Thumb;
use crate::store::editing::{DEFAULT_ZOOM, FPS, ZOOM_RANGE, edit_id};
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

/// 拖动或框选时指针离两端多近开始滚动，与每次滚动的距离
const EDGE_ZONE: f32 = 32.;
const EDGE_STEP: f32 = 8.;
/// 指针停在两端时每隔这么久滚动一步
const EDGE_INTERVAL: std::time::Duration = std::time::Duration::from_millis(16);
/// 播放时跟随滚动后，播放头离可见区域左端的距离
const FOLLOW_MARGIN: f32 = 48.;

/// 时间轴工具条的高度
const TOOLBAR: f32 = 48.;
/// 片段与轨道上下边的距离
const CLIP_INSET: f32 = 6.;
/// 视频片段里缩略图条的上边与左右内缩
const STRIP_TOP: f32 = 22.;
const STRIP_INSET: f32 = 4.;
/// 缩略图条里每一格的最大宽高比
const FRAME_RATIO: f32 = 1.05;
/// 平均长过这么多秒的音频轨算作配乐
const MUSIC_LENGTH: f64 = 12.;

/// 轨道的用途：决定名称、图标、高度与片段配色
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Subtitle,
    Text,
    Video,
    Overlay,
    Speech,
    Music,
    Effect,
    Audio,
}

impl Role {
    fn icon(self) -> &'static str {
        match self {
            Self::Subtitle | Self::Text => "text",
            Self::Video => "film",
            Self::Overlay => "layers",
            Self::Speech => "mic",
            Self::Music => "music-note",
            Self::Effect | Self::Audio => "voice",
        }
    }

    fn label(self) -> String {
        t(match self {
            Self::Subtitle => "desktop.cut.tracks.subtitle",
            Self::Text => "desktop.cut.tracks.text",
            Self::Video => "desktop.cut.tracks.video",
            Self::Overlay => "desktop.cut.tracks.overlay",
            Self::Speech => "desktop.cut.tracks.speech",
            Self::Music => "desktop.cut.tracks.music",
            Self::Effect => "desktop.cut.tracks.effect",
            Self::Audio => "desktop.cut.tracks.audio",
        })
    }

    fn height(self) -> f32 {
        match self {
            Self::Subtitle | Self::Text => 44.,
            Self::Video => 88.,
            Self::Overlay => 72.,
            Self::Music => 66.,
            Self::Speech | Self::Effect | Self::Audio => 60.,
        }
    }

    fn tint(self) -> Tint {
        match self {
            Self::Subtitle | Self::Text => Tint::Subtitle,
            Self::Video | Self::Overlay => Tint::Video,
            Self::Music => Tint::Music,
            Self::Speech | Self::Effect | Self::Audio => Tint::Speech,
        }
    }
}

/// 片段的配色
#[derive(Clone, Copy)]
pub enum Tint {
    Subtitle,
    Video,
    Speech,
    Music,
}

/// 片段的底色，以及文字与波形的颜色
#[derive(Clone, Copy)]
pub struct Tone {
    pub back: Rgba,
    pub text: Rgba,
}

impl Tint {
    pub fn tone(self, p: Palette) -> Tone {
        let (back, text) = match (self, p.dark) {
            (Self::Subtitle, true) => (0x58432c, 0xf5d6a0),
            (Self::Subtitle, false) => (0xf3e2c4, 0x7a5524),
            (Self::Video, true) => (0x42434f, 0xebeaf8),
            (Self::Video, false) => (0xdddce8, 0x42434f),
            (Self::Speech, true) => (0x263e50, 0x84bce1),
            (Self::Speech, false) => (0xd2e4f0, 0x2b5c7e),
            (Self::Music, true) => (0x24433f, 0x7ac4b8),
            (Self::Music, false) => (0xcfe7e2, 0x2a6b5f),
        };

        Tone { back: rgb(back), text: rgb(text) }
    }
}

/// 整条时间线恰好放进宽度 `width` 的缩放（每秒像素）
pub fn fit_zoom(width: f32, duration: f64) -> f64 {
    ((width - HEADER - INSET - TAIL - 8.) as f64 / duration.max(1.0)).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1)
}

/// 时间尺的刻度间隔：长刻度至少相隔 80，短刻度把长刻度分成 5 份或 2 份
fn ticks(pps: f64) -> (f64, f64) {
    const INTERVALS: [f64; 11] = [0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0];
    let major = INTERVALS.into_iter().find(|value| value * pps >= 80.0).unwrap_or(600.0);
    let parts = if major == 2.0 || major == 0.5 {
        4.0
    } else if major == 15.0 {
        3.0
    } else {
        5.0
    };

    (major, major / parts)
}

/// 时间：分、秒与百分之一秒，总时长不带小数
pub fn format_time(seconds: f64, fraction: bool) -> String {
    let whole = seconds.max(0.0).floor() as u64;
    let base = format!("{:02}:{:02}", whole / 60, whole % 60);

    if fraction { format!("{base}.{:02}", ((seconds.max(0.0) - whole as f64) * 100.0).floor() as u64) } else { base }
}

/// 时长：取整的分秒
pub fn duration_label(seconds: f64) -> String {
    let total = seconds.round().max(0.0) as u64;

    format!("{:02}:{:02}", total / 60, total % 60)
}

/// 片段拖动：主轨为要放到的序号，其余轨道为预览的起点与轨道
#[derive(Clone)]
pub struct ClipDrag {
    edit: Rc<Edit>,
    pub key: String,
    pub track: usize,
    pub origin: Point<Pixels>,
    pub grab: f32,
    pub started: bool,
    pub pointer: f32,
    pub index: Option<usize>,
    pub start: Option<f64>,
    pub target: Option<usize>,
    pub shift: bool,
}

#[derive(Clone)]
pub struct TrimDrag {
    pub key: String,
    pub side: TrimSide,
    pub origin: f32,
    edit: String,
    track: String,
    main: bool,
    base: Rc<Item>,
    expected: Rc<Item>,
    place: Placement,
    pub tag: String,
    pub shift: f64,
}

#[derive(Clone)]
pub struct Marquee {
    pub origin: (f32, f32),
    pub current: (f32, f32),
    pub additive: bool,
    pub base: Vec<String>,
    pub moved: bool,
    pub press: Point<Pixels>,
}

#[derive(Clone, Copy)]
struct ClipBox {
    x: f32,
    width: f32,
    track: usize,
}

impl EditingStage {
    /// 指针在时间轴内容里的位置：横向为时间 0 起算的像素，纵向为内容坐标
    fn content_point(&self, position: Point<Pixels>) -> Option<(f32, f32)> {
        let area = self.bounds_of("tl-area")?;

        Some((
            f32::from(position.x - area.origin.x) - HEADER + self.scroll.x - INSET,
            f32::from(position.y - area.origin.y) + self.scroll.y,
        ))
    }

    /// 轨道的用途：音频按画布节点的用途，没有记录时较长的算作配乐
    pub(super) fn role_of(&self, track: &Track, cx: &App) -> Role {
        match track.kind {
            TrackKind::Text if track.subtitles.unwrap_or(false) => Role::Subtitle,
            TrackKind::Text => Role::Text,
            TrackKind::Video if track.is_main() => Role::Video,
            TrackKind::Video => Role::Overlay,
            TrackKind::Audio => {
                let store = self.store.read(cx);
                let sound = track.items.iter().find_map(|item| store.canvas_clip_sounds.get(item.board_node.as_ref()?)).map(String::as_str);

                match sound {
                    Some("speech") => Role::Speech,
                    Some("music") => Role::Music,
                    Some("effect") => Role::Effect,
                    _ => {
                        let total: f64 = track.items.iter().map(|item| item_length(item, store.sources.get(&item.key))).sum();

                        if !track.items.is_empty() && total / track.items.len() as f64 >= MUSIC_LENGTH { Role::Music } else { Role::Audio }
                    }
                }
            }
        }
    }

    fn lanes(&self, timeline: &Timeline, cx: &App) -> Vec<Lane> {
        let mut top = (RULER + LANE_GAP) as f64;

        timeline
            .tracks
            .iter()
            .map(|track| {
                let lane = Lane { top, height: self.role_of(track, cx).height() as f64 };
                top += lane.height + LANE_GAP as f64;
                lane
            })
            .collect()
    }

    fn pps(&self, cx: &App) -> f64 {
        self.store.read(cx).editing.zoom
    }

    pub(super) fn scrub_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((x, _)) = self.content_point(position) else { return };
        let pps = self.pps(cx);
        let duration = self.snapshot(cx).1.duration;
        let time = (x as f64 / pps).clamp(0.0, duration);

        self.store.update(cx, |store, cx| store.seek(time, cx));
        self.edge_scroll(position, cx);
    }

    /// 指针靠近两端时持续滚动时间轴，指针不动时也按原位置继续拖动
    fn edge_scroll(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.edge_pointer = position;

        if self.edge_delta(cx) == 0. {
            self.edge_task = None;
            return;
        }
        if self.edge_task.is_some() {
            return;
        }

        self.edge_task = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(EDGE_INTERVAL).await;

                let rolling = this.update(cx, |this, cx| {
                    let delta = this.edge_delta(cx);

                    if this.gesture.is_none() || delta == 0. {
                        this.edge_task = None;
                        return false;
                    }

                    this.scroll.x += delta;
                    this.drag_to(this.edge_pointer, Modifiers::default(), cx);
                    cx.notify();
                    this.edge_task.is_some()
                });

                if !rolling.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// 指针停在两端时这一步的滚动量，已到头时为 0
    fn edge_delta(&self, cx: &App) -> f32 {
        let Some(area) = self.bounds_of("tl-area") else { return 0. };
        let left = area.origin.x + px(HEADER);

        if self.edge_pointer.x < left + px(EDGE_ZONE) {
            -EDGE_STEP.min(self.scroll.x)
        } else if self.edge_pointer.x > area.origin.x + area.size.width - px(EDGE_ZONE) {
            EDGE_STEP.min((self.max_scroll_x(cx) - self.scroll.x).max(0.))
        } else {
            0.
        }
    }

    /// 时间轴最多能横向滚动的距离
    fn max_scroll_x(&self, cx: &App) -> f32 {
        let view = self.bounds_of("tl-area").map_or(800., |bounds| f32::from(bounds.size.width)) - HEADER;

        (INSET + (self.snapshot(cx).1.duration * self.pps(cx)) as f32 + TAIL - view).max(0.)
    }

    /// 播放时播放头走出可见区域，时间轴逐步滚动到播放头靠左的位置；拖动期间不跟随
    pub(super) fn follow_playhead(&mut self, cx: &mut Context<Self>) {
        let store = self.store.read(cx);

        if !store.editing.playing || store.editing.version.is_some() || self.gesture.is_some() {
            self.follow = None;
            return;
        }

        let Some(area) = self.bounds_of("tl-area") else { return };
        let position = INSET + (store.editing.playhead * store.editing.zoom) as f32;
        let view = self.follow.unwrap_or(self.scroll.x);
        let visible = f32::from(area.size.width) - HEADER;

        if position < view + INSET || position > view + visible - EDGE_ZONE {
            self.follow = Some((position - FOLLOW_MARGIN).clamp(0., self.max_scroll_x(cx)));
        }

        if let Some(target) = self.follow {
            let rest = target - self.scroll.x;

            if rest.abs() < 1. {
                self.scroll.x = target;
                self.follow = None;
            } else {
                self.scroll.x += rest * 0.25;
            }
        }
    }

    // —— 片段拖动 ——

    pub(super) fn clip_down(&mut self, key: &str, track: usize, position: Point<Pixels>, shift: bool, cx: &mut Context<Self>) {
        let Some(edit) = self.store.read(cx).current_edit() else { return };
        let Some(info) = edit.timeline.tracks.get(track) else { return };

        if info.locked.unwrap_or(false) {
            // 锁定轨道上的片段只能选中
            self.gesture = Some(Gesture::Clip(ClipDrag {
                edit: Rc::new(edit),
                key: key.to_owned(),
                track,
                origin: position,
                grab: 0.,
                started: false,
                pointer: 0.,
                index: None,
                start: None,
                target: None,
                shift,
            }));
            return;
        }

        // 只选中这一个片段时，按在两端 6 以内为拖动把手
        let selected = self.store.read(cx).editing.selected.clone();

        if selected.len() == 1
            && selected[0] == key
            && let Some(bounds) = self.bounds_of(&format!("clip:{key}"))
        {
            let (left, right) = (f32::from(bounds.origin.x), f32::from(bounds.origin.x + bounds.size.width));
            let x = f32::from(position.x);

            if (x - left).abs() <= 6.0 || (x - right).abs() <= 6.0 {
                let side = if (x - left).abs() <= 6.0 { TrimSide::In } else { TrimSide::Out };

                self.trim_down(key, side, position, cx);
                return;
            }
        }

        let grab = self.content_point(position).map_or(0., |(x, _)| x) - self.clip_x(key, cx);

        self.gesture = Some(Gesture::Clip(ClipDrag {
            edit: Rc::new(edit),
            key: key.to_owned(),
            track,
            origin: position,
            grab,
            started: false,
            pointer: position.x.into(),
            index: None,
            start: None,
            target: None,
            shift,
        }));
        cx.notify();
    }

    fn clip_x(&self, key: &str, cx: &App) -> f32 {
        let (_, layout) = self.snapshot(cx);
        let pps = self.pps(cx);

        layout.placements.get(key).map_or(0., |place| (place.start * pps) as f32)
    }

    pub(super) fn clip_move(&mut self, position: Point<Pixels>, modifiers: Modifiers, cx: &mut Context<Self>) {
        let Some(Gesture::Clip(drag)) = self.gesture.as_ref() else { return };
        let mut drag = drag.clone();
        let (timeline, layout) = self.snapshot(cx);
        let locked = timeline.tracks.get(drag.track).is_none_or(|track| track.locked.unwrap_or(false));

        if locked {
            return;
        }

        let moved = ((f32::from(position.x - drag.origin.x)).powi(2) + (f32::from(position.y - drag.origin.y)).powi(2)).sqrt();

        if !drag.started && moved <= 4.0 {
            return;
        }

        if !drag.started {
            drag.started = true;

            if !self.store.read(cx).editing.selected.contains(&drag.key) {
                let key = drag.key.clone();
                self.store.update(cx, |store, cx| store.select_items(vec![key], cx));
            }
        }

        let Some((x, y)) = self.content_point(position) else { return };
        let pps = self.pps(cx);
        let track = &timeline.tracks[drag.track];
        drag.pointer = f32::from(position.x);

        if track.is_main() {
            drag.index = Some(insert_index(track, &layout, x as f64 / pps, Some(&drag.key)));
        } else {
            let length = layout.placements.get(&drag.key).map_or(0.0, |place| place.length);
            let raw = ((x - drag.grab) as f64 / pps).max(0.0);
            let snapping = self.store.read(cx).editing.snapping;
            let mut start = raw;

            if snapping {
                let mut points = snap_points(&layout, &HashSet::from([drag.key.clone()]));
                points.push(self.store.read(cx).editing.playhead);
                start = snap_start(raw, length, &points, SNAP_RANGE / pps);
            }

            let hovered = lane_at(&self.lanes(&timeline, cx), y as f64, LANE_GAP as f64);

            drag.start = Some(start.max(0.0));
            drag.target = Some(drag_target_track(&timeline, hovered, drag.track));
        }

        let _ = modifiers;
        self.gesture = Some(Gesture::Clip(drag));
        self.edge_scroll(position, cx);
        cx.notify();
    }

    pub(super) fn clip_end(&mut self, drag: ClipDrag, cancel: bool, cx: &mut Context<Self>) {
        if cancel {
            return;
        }
        // 移动目标按轨道序号与片段顺序定位，放下时重新核对方案
        let Some(edit) = self
            .store
            .read(cx)
            .current_edit_ref()
            .filter(|edit| edit_id(edit) == edit_id(&drag.edit) && edit.timeline == drag.edit.timeline)
        else {
            crate::ui::toast::error(cx, t("canvasCuts.review"));
            return;
        };
        if !drag.started {
            // 没有拖动：点击选中，按住 Shift、⌘ 或 Ctrl 时加选或取消选中
            let selected = self.store.read(cx).editing.selected.clone();
            let key = drag.key.clone();
            let keys = if drag.shift {
                if selected.contains(&key) {
                    selected.into_iter().filter(|item| item != &key).collect()
                } else {
                    [selected, vec![key]].concat()
                }
            } else {
                vec![key]
            };

            self.store.update(cx, |store, cx| store.select_items(keys, cx));
            return;
        }

        let timeline = &edit.timeline;
        let next = match (drag.index, drag.start) {
            (Some(index), _) => move_in_main(timeline, &drag.key, index),
            (None, Some(start)) => move_item(timeline, &drag.key, start, drag.target),
            _ => None,
        };

        if let Some(next) = next {
            self.store.update(cx, |store, cx| store.change(next, None, cx));
        }
    }

    // —— 修剪 ——

    pub(super) fn trim_down(&mut self, key: &str, side: TrimSide, position: Point<Pixels>, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        let Some(edit) = store.current_edit_ref() else { return };
        let Some((index, item)) = find_item(&edit.timeline, key) else { return };
        let track = &edit.timeline.tracks[index];
        if track.locked == Some(true) {
            return;
        }
        let Some(&place) = store.current_layout(&edit.timeline).placements.get(key) else { return };
        let base = Rc::new(item.clone());
        let origin = self.content_point(position).map_or(0., |(x, _)| x);
        let tag = format!("gesture:trim:{}", shotpoet_editor::new_key());

        self.trimming = Some((key.to_owned(), side == TrimSide::In));
        self.gesture = Some(Gesture::Trim(TrimDrag {
            key: key.to_owned(),
            side,
            origin,
            edit: edit_id(edit),
            track: track.key.clone(),
            main: track.is_main(),
            expected: base.clone(),
            base,
            place,
            tag,
            shift: 0.0,
        }));
        cx.notify();
    }

    pub(super) fn trim_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Trim(drag)) = self.gesture.as_ref() else { return };
        let mut drag = drag.clone();
        let Some((x, _)) = self.content_point(position) else { return };
        let pps = self.pps(cx);
        let delta = (x - drag.origin) as f64 / pps;
        // 其他轨道或片段可同时修改。当前片段已被移动、替换或锁定时中止本次拖动
        let store = self.store.read(cx);
        let mut edit = store.current_edit().filter(|edit| edit_id(edit) == drag.edit);
        let current = edit
            .as_mut()
            .and_then(|edit| {
                edit.timeline
                    .tracks
                    .iter_mut()
                    .find(|track| track.key == drag.track && track.is_main() == drag.main && track.locked != Some(true))
            })
            .and_then(|track| track.items.iter_mut().find(|item| item.key == drag.key && **item == *drag.expected));
        let Some(current) = current else {
            self.gesture = None;
            self.trimming = None;
            crate::ui::toast::error(cx, t("canvasCuts.review"));
            cx.notify();
            return;
        };
        let (patch, shift) = trimmed_clip(&drag.base, drag.place, drag.main, store.sources.get(&drag.key), drag.side, delta);
        drag.shift = shift;
        if *current != patch {
            *current = patch.clone();
            drag.expected = Rc::new(patch);

            let tag = drag.tag.clone();
            let side = drag.side;
            let key = drag.key.clone();
            let timeline = edit.unwrap().timeline;

            self.store.update(cx, |store, cx| {
                store.change(timeline, Some(tag), cx);

                // 预览停在被调整一端的画面
                let layout = store.current_layout(&store.current_timeline());

                if let Some(place) = layout.placements.get(&key) {
                    let time = if side == TrimSide::In { place.start } else { (place.start + place.length - 1.0 / FPS).max(place.start) };
                    store.editing.playing = false;
                    store.editing.playhead = time;
                }
            });
        }

        self.gesture = Some(Gesture::Trim(drag));
        self.edge_scroll(position, cx);
        cx.notify();
    }

    // —— 框选 ——

    pub(super) fn marquee_down(&mut self, position: Point<Pixels>, additive: bool, cx: &mut Context<Self>) {
        let Some(origin) = self.content_point(position) else { return };
        let base = if additive { self.store.read(cx).editing.selected.clone() } else { Vec::new() };

        self.gesture = Some(Gesture::Marquee(Marquee { origin, current: origin, additive, base, moved: false, press: position }));
        cx.notify();
    }

    pub(super) fn marquee_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(Gesture::Marquee(marquee)) = self.gesture.as_ref() else { return };
        let mut marquee = marquee.clone();

        if !marquee.moved {
            let dx = f32::from(position.x - marquee.press.x);
            let dy = f32::from(position.y - marquee.press.y);

            if (dx * dx + dy * dy).sqrt() <= 4.0 {
                return;
            }

            marquee.moved = true;
        }

        let Some(current) = self.content_point(position) else { return };
        marquee.current = current;

        let (timeline, layout) = self.snapshot(cx);
        let pps = self.pps(cx) as f32;
        let (left, right) = (marquee.origin.0.min(current.0), marquee.origin.0.max(current.0));
        let (top, bottom) = (marquee.origin.1.min(current.1), marquee.origin.1.max(current.1));
        let lanes = self.lanes(&timeline, cx);
        let boxes = self.boxes(&timeline, &layout, pps as f64, None);
        let mut hits: Vec<String> = Vec::new();

        for (key, item_box) in &boxes {
            if let Some(lane) = lanes.get(item_box.track)
                && item_box.x < right
                && item_box.x + item_box.width > left
                && (lane.top as f32) < bottom
                && (lane.top + lane.height) as f32 > top
            {
                hits.push(key.clone());
            }
        }

        let mut selected = marquee.base.clone();

        for hit in hits {
            if !selected.contains(&hit) {
                selected.push(hit);
            }
        }

        self.store.update(cx, |store, cx| store.select_items(selected, cx));
        self.gesture = Some(Gesture::Marquee(marquee));
        self.edge_scroll(position, cx);
        cx.notify();
    }

    pub(super) fn marquee_end(&mut self, marquee: Marquee, cx: &mut Context<Self>) {
        if !marquee.moved && !marquee.additive {
            self.store.update(cx, |store, cx| store.select_items(Vec::new(), cx));
        }
    }

    // —— 素材拖到时间轴 ——

    /// 素材拖到 `position` 时的落点，指针不在时间轴上时为空
    pub(super) fn drop_at(
        &mut self,
        position: Point<Pixels>,
        kind: MaterialKind,
        seconds: f64,
        cx: &mut Context<Self>,
    ) -> Option<DropTarget> {
        let panel = self.bounds_of("tl-panel")?;

        if position.x < panel.origin.x
            || position.x > panel.origin.x + panel.size.width
            || position.y < panel.origin.y - px(24.)
            || position.y > panel.origin.y + panel.size.height + px(24.)
        {
            self.incoming = None;
            return None;
        }

        let (x, y) = self.content_point(position)?;
        let (timeline, layout) = self.snapshot(cx);
        let pps = self.pps(cx);
        let target = drop_target(&timeline, &layout, &self.lanes(&timeline, cx), LANE_GAP as f64, kind, x as f64 / pps, y as f64);
        let width = (if seconds > 0.0 { seconds } else { 3.0 } * pps) as f32;

        self.incoming = Some((target, width));
        self.edge_scroll(position, cx);

        Some(target)
    }

    // —— 滚轮 ——

    pub(super) fn on_timeline_scroll(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        self.follow = None;

        let delta = event.delta.pixel_delta(px(16.));
        let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));

        if event.modifiers.platform || event.modifiers.control {
            let Some(area) = self.bounds_of("tl-area") else { return };
            let current = self.pps(cx);
            let next = (current * (-(dy as f64) * 0.004).exp()).clamp(ZOOM_RANGE.0, ZOOM_RANGE.1);
            let offset = f32::from(event.position.x - area.origin.x) - HEADER;
            let time = (self.scroll.x + offset - INSET) as f64 / current;

            self.store.update(cx, |store, cx| store.set_zoom(next, true, cx));
            self.scroll.x = ((time * next) as f32 + INSET - offset).max(0.0);
            cx.notify();
            return;
        }

        let (timeline, layout) = self.snapshot(cx);
        let pps = self.pps(cx);
        let area = self.bounds_of("tl-area").map_or((800., 300.), |bounds| (f32::from(bounds.size.width), f32::from(bounds.size.height)));
        let content_h = self.lanes(&timeline, cx).last().map_or(RULER, |lane| (lane.top + lane.height) as f32) + LANE_GAP + 12.;
        let content_w = (INSET + (layout.duration * pps) as f32 + TAIL).max(area.0 - HEADER);
        let max_y = (content_h - area.1).max(0.0);
        let max_x = (content_w - (area.0 - HEADER)).max(0.0);

        if dx.abs() >= dy.abs() {
            self.scroll.x = (self.scroll.x - dx).clamp(0.0, max_x);
        } else if max_y > 0.0 {
            self.scroll.y = (self.scroll.y - dy).clamp(0.0, max_y);
        } else {
            self.scroll.x = (self.scroll.x - dy).clamp(0.0, max_x);
        }

        cx.notify();
    }

    /// 片段在内容坐标里的位置：拖动中的主轨按预览顺序排开，调整入点时这一段与主轨上其后的片段保持原位
    fn boxes(&self, timeline: &Timeline, layout: &Layout, pps: f64, drag: Option<&ClipDrag>) -> HashMap<String, ClipBox> {
        let mut boxes = HashMap::new();
        let trim = match self.gesture.as_ref() {
            Some(Gesture::Trim(trim)) if trim.side == TrimSide::In => Some((trim.key.clone(), trim.shift)),
            _ => None,
        };

        for (index, track) in timeline.tracks.iter().enumerate() {
            if track.is_main() {
                let mut items: Vec<&Item> = track.items.iter().collect();

                if let Some(drag) = drag.filter(|drag| drag.index.is_some() && drag.started)
                    && let Some(position) = items.iter().position(|item| item.key == drag.key)
                {
                    let moving = items.remove(position);
                    items.insert(drag.index.unwrap_or(0).min(items.len()), moving);
                }

                let dragging = drag.is_some_and(|drag| drag.index.is_some() && drag.started);
                // 放入素材时，落点之后的片段让出素材的宽度
                let slot = self
                    .incoming
                    .as_ref()
                    .filter(|(target, _)| matches!(target.track, DropTrack::Existing(track) if track == index))
                    .and_then(|(target, width)| Some((target.index?, f64::from(*width) / pps)));
                let mut cursor = 0.0;
                let mut shift = 0.0;

                for (position, item) in items.into_iter().enumerate() {
                    let place = layout.placements.get(&item.key);
                    let length = place.map_or(0.0, |place| place.length);

                    if let Some((_, room)) = slot.filter(|(at, _)| *at == position) {
                        cursor += room;
                    }

                    let start = if dragging || slot.is_some() { cursor } else { place.map_or(cursor, |place| place.start) };

                    if let Some((_, moved)) = trim.as_ref().filter(|(key, _)| key == &item.key) {
                        shift = *moved;
                    }

                    boxes.insert(
                        item.key.clone(),
                        ClipBox { x: ((start + shift) * pps) as f32, width: ((length * pps) as f32).max(4.0), track: index },
                    );
                    cursor = start + length - if dragging { 0.0 } else { place.map_or(0.0, |place| place.overlap) };
                }

                continue;
            }

            for item in &track.items {
                let place = layout.placements.get(&item.key);
                let moving = drag.filter(|drag| drag.started && drag.key == item.key && drag.start.is_some());
                let start = moving.and_then(|drag| drag.start).unwrap_or_else(|| place.map_or(0.0, |place| place.start));
                let lane = moving.and_then(|drag| drag.target).unwrap_or(index);

                boxes.insert(
                    item.key.clone(),
                    ClipBox {
                        x: (start * pps) as f32,
                        width: (((place.map_or(0.0, |place| place.length)) * pps) as f32).max(4.0),
                        track: lane,
                    },
                );
            }
        }

        boxes
    }

    fn clip_label(&self, item: &Item, cx: &App) -> String {
        if let Some(text) = &item.text {
            return if text.is_empty() { t("agent.editing.textClip") } else { text.clone() };
        }

        self.store.read(cx).clip_name(item)
    }

    /// 时间轴面板
    pub(super) fn render_timeline(
        &mut self,
        p: Palette,
        timeline: &Timeline,
        layout: &Layout,
        height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = self.store.read(cx);
        let pps = store.editing.zoom;
        let selected = store.editing.selected.clone();
        let playhead = store.editing.playhead;
        let (snapping, linked) = (store.editing.snapping, store.editing.linked);
        let (can_undo, can_redo) = (store.can_undo(), store.can_redo());
        let updates = store.canvas_board.as_ref().map(|_| store.replacements(timeline));
        let zoom_value = pps;
        let drag = match self.gesture.as_ref() {
            Some(Gesture::Clip(drag)) if drag.started => Some(drag.clone()),
            _ => None,
        };
        let _ = window;

        let area = self.bounds_of("tl-area").map_or((f32::from(self.last_size.width) - 32.0, height - TOOLBAR), |bounds| {
            (f32::from(bounds.size.width), f32::from(bounds.size.height))
        });
        let view_w = (area.0 - HEADER).max(0.0);
        let lanes = self.lanes(timeline, cx);
        let content_h = lanes.last().map_or(RULER, |lane| (lane.top + lane.height) as f32) + LANE_GAP;
        let content_w = (INSET + (layout.duration * pps) as f32 + TAIL).max(view_w);
        let max_x = (content_w - view_w).max(0.0);
        let max_y = (content_h + 12.0 - area.1).max(0.0);

        self.scroll.x = self.scroll.x.clamp(0.0, max_x);
        self.scroll.y = self.scroll.y.clamp(0.0, max_y);

        // 没有手动缩放过时，打开、换方案与剪辑台宽度变化后按宽度适应：整条时间线放得下，至多为默认缩放
        let fit_key = (
            self.store.read(cx).current_edit().map(|edit| crate::store::editing::edit_id(&edit)),
            (area.0 / 8.0) as i64,
            layout.duration > 0.0,
        );

        if self.fit_for.as_ref() != Some(&fit_key) {
            self.fit_for = Some(fit_key);

            if self.store.read(cx).editing.auto_zoom && layout.duration > 0.0 && self.bounds_of("tl-area").is_some() {
                let zoom = fit_zoom(area.0 + 0.0, layout.duration).min(DEFAULT_ZOOM);
                self.store.update(cx, |store, cx| store.set_zoom(zoom, false, cx));
            }
        }

        let boxes = self.boxes(timeline, layout, pps, drag.as_ref());
        let scroll = self.scroll;
        let editing_key = self.store.read(cx).current_edit().map(|edit| crate::store::editing::edit_id(&edit)).unwrap_or_default();
        let _ = editing_key;

        // 时间轴的缩放滑块：按对数刻度在缩放范围内移动
        let zoom_slider = self.zoom_slider(
            zoom_value.ln(),
            ZOOM_RANGE.0.ln(),
            ZOOM_RANGE.1.ln(),
            p,
            |this, value, cx| this.store.update(cx, |store, cx| store.set_zoom(value.exp(), true, cx)),
            cx,
        );

        let (bookmarks, bookmarked) = self.store.update(cx, |store, _| (store.bookmarks(), store.bookmarked()));
        let croppable = match selected.as_slice() {
            [key] => find_item(timeline, key).is_some_and(|(track, _)| timeline.tracks[track].kind == TrackKind::Video),
            _ => false,
        };
        let toolbar = div()
            .h_flex()
            .h(px(TOOLBAR))
            .flex_none()
            .pl(px(7.))
            .gap(px(4.))
            .items_center()
            .border_b_1()
            .border_color(p.border)
            .child(tool_button("tl-select", "cursor-solid", t("desktop.cut.select"), None, true, false, p).on_click(cx.listener(
                |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.store.update(cx, |store, cx| store.select_items(Vec::new(), cx));
                },
            )))
            .child(divider(p).mx(px(4.)))
            .child(
                tool_button("tl-undo", "undo", t("agent.editing.undo"), Some("⌘Z"), false, !can_undo, p)
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.undo(cx)))),
            )
            .child(
                tool_button("tl-redo", "redo", t("agent.editing.redo"), Some("⇧⌘Z"), false, !can_redo, p)
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.redo(cx)))),
            )
            .child(divider(p).mx(px(4.)))
            .child(
                tool_button("tl-split", "scissors", t("agent.editing.split"), Some("S"), false, selected.is_empty(), p)
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.split_at_playhead(cx)))),
            )
            .child(tool_button("tl-crop", "crop-line", t("desktop.cut.crop"), None, false, !croppable, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    if croppable {
                        this.prop = PropTab::Picture;
                        this.look = Look::Basic;
                        this.folds.insert("crop", false);
                        this.reveal("group:crop".to_owned(), cx);
                        cx.notify();
                    }
                },
            )))
            .child(
                tool_button("tl-delete", "trash", t("agent.editing.delete"), Some("⌫"), false, selected.is_empty(), p)
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.remove_selected(cx)))),
            )
            .child(divider(p).mx(px(4.)))
            .child(
                tool_button(
                    "tl-bookmark",
                    "bookmark",
                    t(if bookmarked { "desktop.cut.bookmark.remove" } else { "desktop.cut.bookmark.add" }),
                    Some("M"),
                    bookmarked,
                    layout.duration <= 0.0,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.toggle_bookmark(cx)))),
            )
            .child(div().flex_1().min_w_0())
            .child(
                tool_button("tl-audio", "mic", t("desktop.cut.addAudio"), None, false, false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.show_tab(MaterialTab::Audio, cx))),
            )
            .child(divider(p).mx(px(4.)))
            .child(tool_button("tl-snap", "magnet-snap", t("agent.editing.snapping"), None, snapping, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.editing.snapping = !store.editing.snapping;
                        cx.notify();
                    })
                },
            )))
            .child(tool_button("tl-link", "link", t("desktop.cut.linked"), None, linked, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.store.update(cx, |store, cx| {
                        store.editing.linked = !store.editing.linked;
                        cx.notify();
                    })
                },
            )))
            .child(divider(p).mx(px(4.)))
            .child(tool_button("tl-fit", "swap", t("agent.editing.fitTimeline"), None, false, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    let width = this.bounds_of("tl-area").map_or(800., |bounds| f32::from(bounds.size.width));
                    let duration = this.snapshot(cx).1.duration;
                    this.scroll.x = 0.;
                    this.store.update(cx, |store, cx| store.set_zoom(fit_zoom(width, duration), true, cx));
                },
            )))
            .child(tool_button("tl-zoom-out", "zoom-out", t("agent.editing.zoomOut"), None, false, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    let zoom = this.pps(cx) / 1.4;
                    this.store.update(cx, |store, cx| store.set_zoom(zoom, true, cx));
                },
            )))
            .child(div().flex_none().child(zoom_slider))
            .child(tool_button("tl-zoom-in", "zoom-in", t("agent.editing.zoomIn"), None, false, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    let zoom = this.pps(cx) * 1.4;
                    this.store.update(cx, |store, cx| store.set_zoom(zoom, true, cx));
                },
            )));

        // 内容区：片段、转场标记与关键帧，横向纵向按滚动位置平移
        let mut content: Vec<AnyElement> = Vec::new();
        let lane_x = |x: f32| INSET + x - scroll.x;
        let in_view = |x: f32, width: f32| lane_x(x) + width > -120. && lane_x(x) < view_w + 120.;

        for (index, track) in timeline.tracks.iter().enumerate() {
            let lane = lanes[index];

            content.push(
                div()
                    .id(SharedString::from(format!("lane-{}", track.key)))
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(lane.top as f32 - scroll.y))
                    .h(px(lane.height as f32 + LANE_GAP))
                    .border_b_1()
                    .border_color(p.border)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            let additive = event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
                            this.marquee_down(event.position, additive, cx);
                        }),
                    )
                    .into_any_element(),
            );
        }

        // 轨道下方的空白也能框选
        let below = lanes.last().map_or(RULER + LANE_GAP, |lane| (lane.top + lane.height) as f32 + LANE_GAP);

        content.push(
            div()
                .id("lane-rest")
                .absolute()
                .left_0()
                .right_0()
                .top(px(below - scroll.y))
                .bottom_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        let additive = event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
                        this.marquee_down(event.position, additive, cx);
                    }),
                )
                .into_any_element(),
        );

        if timeline.tracks.iter().all(|track| track.items.is_empty()) && self.incoming.is_none() {
            let lane = lanes.first().copied().unwrap_or(Lane { top: (RULER + LANE_GAP) as f64, height: 64. });

            content.push(
                div()
                    .absolute()
                    .left(px(INSET))
                    .top(px(lane.top as f32 - scroll.y))
                    .h(px(lane.height as f32))
                    .flex()
                    .items_center()
                    .t_body()
                    .text_color(p.tertiary)
                    .child(t("agent.editing.emptyTrack"))
                    .into_any_element(),
            );
        }

        // 放入素材时的落点
        if let Some((target, width)) = self.incoming.as_ref() {
            match target.track {
                DropTrack::New => {
                    let x = (target.start.unwrap_or(0.0) * pps) as f32;
                    content.push(
                        div()
                            .absolute()
                            .left(px(lane_x(x)))
                            .top(px(below - scroll.y + CLIP_INSET))
                            .h(px(44.))
                            .w(px(*width))
                            .rounded(px(8.))
                            .shadow(vec![inset_ring2(p.accent)])
                            .into_any_element(),
                    );
                }
                DropTrack::Existing(index) => {
                    if let Some(lane) = lanes.get(index) {
                        let track = &timeline.tracks[index];
                        let x = match target.index {
                            Some(at) => {
                                let before = at.min(track.items.len()).checked_sub(1).map(|index| &track.items[index]);

                                before.and_then(|item| boxes.get(&item.key)).map_or(0.0, |item_box| item_box.x + item_box.width)
                            }
                            None => (target.start.unwrap_or(0.0) * pps) as f32,
                        };

                        content.push(
                            div()
                                .absolute()
                                .left(px(lane_x(x)))
                                .top(px(lane.top as f32 - scroll.y + CLIP_INSET))
                                .h(px(lane.height as f32 - CLIP_INSET * 2.))
                                .w(px(*width - 2.))
                                .rounded(px(8.))
                                .bg(p.alpha1)
                                .shadow(vec![inset_ring2(p.accent)])
                                .into_any_element(),
                        );
                    }
                }
            }
        }

        // 片段
        let handles_for = if selected.len() == 1 { selected.first().cloned() } else { None };

        // 选中与拖动中的片段画在最上面
        let mut clip_elements: Vec<(bool, AnyElement)> = Vec::new();

        for (track_index, track) in timeline.tracks.iter().enumerate() {
            for item in &track.items {
                let Some(item_box) = boxes.get(&item.key).copied() else { continue };
                let lane = lanes.get(item_box.track).copied().unwrap_or(lanes[track_index]);
                let moving = drag.as_ref().is_some_and(|drag| drag.key == item.key);
                let x = match (&drag, moving) {
                    (Some(drag), true) if track.is_main() => {
                        let left = self.bounds_of("tl-area").map_or(0., |area| f32::from(area.origin.x));

                        drag.pointer - left - HEADER + scroll.x - INSET - drag.grab
                    }
                    _ => item_box.x,
                };

                if !in_view(x, item_box.width) && !moving {
                    continue;
                }

                let length = layout.placements.get(&item.key).map_or(0.0, |place| place.length);
                let element = self.render_clip(
                    item,
                    updates.as_ref().is_some_and(|updates| updates.contains_key(&item.key)),
                    track,
                    track_index,
                    item_box.width,
                    length,
                    lane,
                    selected.contains(&item.key),
                    handles_for.as_ref() == Some(&item.key),
                    moving,
                    lane_x(x),
                    lane.top as f32 - scroll.y,
                    pps,
                    p,
                    cx,
                );

                clip_elements.push((selected.contains(&item.key) || moving, element));
            }
        }

        clip_elements.sort_by_key(|(top, _)| *top);
        content.extend(clip_elements.into_iter().map(|(_, element)| element));

        // 主轨的转场标记
        if !drag.as_ref().is_some_and(|drag| drag.index.is_some()) {
            for (track_index, track) in timeline.tracks.iter().enumerate() {
                if !track.is_main() || track.items.is_empty() {
                    continue;
                }

                self.transition_marks(track, track_index, layout, &lanes[track_index], pps, scroll, p, cx, &mut content);
            }
        }

        // 选中片段的关键帧
        if let [key] = selected.as_slice()
            && let Some((track_index, item)) = find_item(timeline, key)
            && item.keyframes.is_some()
            && let Some(item_box) = boxes.get(key)
        {
            let lane = lanes.get(item_box.track).copied().unwrap_or(lanes[track_index]);
            let start = layout.placements.get(key).map_or(0.0, |place| place.start);

            for (index, time) in keyframe_times(item).into_iter().enumerate() {
                let x = lane_x(item_box.x + (time * pps) as f32);

                content.push(
                    div()
                        .id(SharedString::from(format!("keyframe-{index}")))
                        .absolute()
                        .left(px(x - 6.))
                        .top(px((lane.top + lane.height) as f32 - scroll.y - CLIP_INSET - 14.))
                        .size(px(12.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(diamond(p.primary, p.accent, 8.))
                        .tip(t("agent.editing.keyframe"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.seek(start + time, cx))))
                        .into_any_element(),
                );
            }
        }

        // 框选框
        if let Some(Gesture::Marquee(marquee)) =
            self.gesture.as_ref().filter(|gesture| matches!(gesture, Gesture::Marquee(marquee) if marquee.moved))
        {
            let (left, right) = (marquee.origin.0.min(marquee.current.0), marquee.origin.0.max(marquee.current.0));
            let (top, bottom) = (marquee.origin.1.min(marquee.current.1), marquee.origin.1.max(marquee.current.1));

            content.push(
                div()
                    .absolute()
                    .left(px(INSET + left - scroll.x))
                    .top(px(top - scroll.y))
                    .w(px(right - left))
                    .h(px(bottom - top))
                    .rounded(px(4.))
                    .bg(Rgba { a: 0.1, ..p.accent })
                    .shadow(vec![inset_ring(p.accent)])
                    .into_any_element(),
            );
        }

        // 时间尺：吸顶，长刻度标时间
        let (major, minor) = ticks(pps);
        let ruler = {
            let first = (((scroll.x - INSET) as f64 / pps) / minor).floor().max(0.0) as i64;
            let last = ((((scroll.x + view_w - INSET) as f64) / pps) / minor).ceil() as i64;
            let mut labels: Vec<AnyElement> = Vec::new();
            let mut marks: Vec<(f32, bool)> = Vec::new();

            for step in first..=last.max(first) {
                let time = step as f64 * minor;
                let is_major = ((time / major).round() * major - time).abs() < 1e-6;
                let x = lane_x((time * pps) as f32);

                marks.push((x, is_major));

                if is_major {
                    labels.push(
                        div()
                            .absolute()
                            .left(px(x + 4.))
                            .top(px(7.))
                            .t_caption_strong()
                            .tabular()
                            .text_color(p.secondary)
                            .whitespace_nowrap()
                            .child(format_time(time, major < 1.0))
                            .into_any_element(),
                    );
                }
            }

            let major_color = p.tertiary;
            let minor_color = p.border;
            let flags = bookmarks.iter().copied().map(|time| {
                div()
                    .id(SharedString::from(format!("bookmark-{}", (time * 1000.0).round() as i64)))
                    .absolute()
                    .left(px(lane_x((time * pps) as f32) - 8.))
                    .top(px(1.))
                    .size(px(16.))
                    .cursor_pointer()
                    .child(icon("bookmark-solid", 16, p.accent))
                    .tip(t("desktop.cut.bookmark.hint"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.seek(time, cx))))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.store.update(cx, |store, cx| store.remove_bookmark(time, cx));
                        }),
                    )
                    .into_any_element()
            });
            let flags: Vec<AnyElement> = flags.collect();

            div()
                .id("tl-ruler")
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(px(RULER + LANE_GAP))
                .bg(p.surface)
                .border_b_1()
                .border_color(p.border)
                .cursor_pointer()
                .child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, _| {
                            for (x, is_major) in marks {
                                let height = if is_major { 10. } else { 4. };
                                let color = if is_major { major_color } else { minor_color };

                                window.paint_quad(fill(
                                    Bounds::new(
                                        point(bounds.origin.x + px(x), bounds.origin.y + bounds.size.height - px(height)),
                                        size(px(1.), px(height)),
                                    ),
                                    color,
                                ));
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                )
                .children(labels)
                .children(flags)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        this.gesture = Some(Gesture::Scrub);
                        this.scrub_to(event.position, cx);
                    }),
                )
        };

        // 轨道头：贴住左侧，首行为方案下拉
        let label = self.timeline_label(cx);
        let headers = div()
            .absolute()
            .left_0()
            .top_0()
            .bottom_0()
            .w(px(HEADER))
            .overflow_hidden()
            .bg(p.surface)
            .border_r_1()
            .border_color(p.border)
            .children(
                timeline.tracks.iter().enumerate().map(|(index, track)| self.track_header(track, index, lanes[index], scroll.y, p, cx)),
            )
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right_0()
                    .h(px(RULER + LANE_GAP))
                    .pl(px(3.))
                    .bg(p.surface)
                    .border_b_1()
                    .border_color(p.border)
                    .child(
                        drop_button("tl-cuts", label, false, p)
                            .child(self.measure("tl-cuts"))
                            .on_click(cx.listener(|this, _, _, cx| this.open_cuts("tl-cuts", cx))),
                    ),
            );

        // 播放头：贯穿时间尺与轨道的 2px 竖线，顶部为盾形滑块
        let head_x = lane_x((playhead * pps) as f32);
        let playhead_visible = head_x >= -7. && head_x <= view_w + 7.;
        let playhead_el = playhead_visible.then(|| {
            let accent = p.accent;

            div()
                .absolute()
                .left(px(HEADER + head_x - 7.))
                .top(px(3.))
                .w(px(14.))
                .bottom_0()
                .child(div().absolute().top(px(14.)).bottom_0().left(px(6.)).w(px(2.)).bg(accent))
                .child(
                    div()
                        .id("playhead")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(14.))
                        .h(px(18.))
                        .cursor_ew_resize()
                        .tip(t("agent.editing.playhead"))
                        .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_head(bounds, accent, window)).absolute().size_full())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                this.gesture = Some(Gesture::Scrub);
                                this.scrub_to(event.position, cx);
                            }),
                        ),
                )
        });
        // 横向滚动条：内容放不下时显示，可拖动
        let scrollbar = (max_x > 0.5).then(|| {
            let track_w = (view_w - 16.).max(1.);
            let thumb = (track_w * view_w / content_w).max(32.);
            let left = 8. + (track_w - thumb) * (scroll.x / max_x);

            div()
                .id("tl-scrollbar")
                .absolute()
                .left(px(HEADER + left))
                .bottom(px(2.))
                .w(px(thumb))
                .h(px(9.))
                .py(px(2.))
                .group("tl-scrollbar")
                .child(div().size_full().rounded_full().bg(p.border).group_hover("tl-scrollbar", |bar| bar.bg(p.border_strong)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.follow = None;
                        this.gesture = Some(Gesture::Scrollbar {
                            origin: event.position.x.into(),
                            start: this.scroll.x,
                            factor: max_x / (track_w - thumb).max(1.),
                        });
                        cx.notify();
                    }),
                )
        });

        let area_el = div()
            .id("tl-area")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(self.measure("tl-area"))
            .child(div().absolute().left(px(HEADER)).top_0().right_0().bottom_0().overflow_hidden().children(content))
            .child(div().absolute().left(px(HEADER)).top_0().right_0().h(px(RULER + LANE_GAP)).child(ruler))
            .child(headers)
            .children(playhead_el)
            .children(scrollbar)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| this.on_timeline_scroll(event, cx)));

        div()
            .id("tl-panel")
            .relative()
            .v_flex()
            .size_full()
            .child(self.measure("tl-panel"))
            .child(toolbar)
            .child(area_el)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn transition_marks(
        &self,
        track: &Track,
        track_index: usize,
        layout: &Layout,
        lane: &Lane,
        pps: f64,
        scroll: Point<f32>,
        p: Palette,
        cx: &mut Context<Self>,
        content: &mut Vec<AnyElement>,
    ) {
        let _ = track_index;
        let first = &track.items[0];
        let last = &track.items[track.items.len() - 1];
        // `x` 为标记的中心，`from`、`to` 为转场在时间线上的起止（秒）
        struct Mark {
            key: String,
            place: &'static str,
            item: String,
            transition: Option<shotpoet_editor::Transition>,
            x: f64,
            from: f64,
            to: f64,
        }

        let mut marks: Vec<Mark> = Vec::new();

        if let Some(head) = layout.placements.get(&first.key) {
            marks.push(Mark {
                key: format!("intro-{}", first.key),
                place: "intro",
                item: first.key.clone(),
                transition: track.intro,
                x: head.start * pps + 12.,
                from: head.start,
                to: head.start + edge_length(track.intro, head.length),
            });
        }

        for item in &track.items[..track.items.len() - 1] {
            if let Some(place) = layout.placements.get(&item.key) {
                marks.push(Mark {
                    key: format!("join-{}", item.key),
                    place: "join",
                    item: item.key.clone(),
                    transition: item.transition,
                    x: (place.start + place.length - place.overlap / 2.0) * pps,
                    from: place.start + place.length - place.overlap,
                    to: place.start + place.length,
                });
            }
        }

        if let Some(end) = layout.placements.get(&last.key) {
            marks.push(Mark {
                key: format!("outro-{}", last.key),
                place: "outro",
                item: last.key.clone(),
                transition: track.outro,
                x: (end.start + end.length) * pps - 12.,
                from: end.start + end.length - edge_length(track.outro, end.length),
                to: end.start + end.length,
            });
        }

        let _ = transition_length;

        // 只选中一个片段时，它两端的位置留给修剪把手：没有转场的标记不显示，已有转场的标记移到标题行
        let selected = &self.store.read(cx).editing.selected;
        let chosen = track.items.iter().position(|item| selected.len() == 1 && selected[0] == item.key);

        for mark in marks {
            let top = lane.top as f32 - scroll.y;
            let index = track.items.iter().position(|item| item.key == mark.item);
            let beside =
                chosen.is_some_and(|chosen| index == Some(chosen) || mark.place == "join" && index.map(|index| index + 1) == Some(chosen));

            if mark.transition.is_some() && mark.to > mark.from {
                content.push(
                    div()
                        .absolute()
                        .left(px(INSET + (mark.from * pps) as f32 - scroll.x))
                        .w(px((((mark.to - mark.from) * pps) as f32 - 2.).max(2.)))
                        .top(px(top + lane.height as f32 - CLIP_INSET - 3.))
                        .h(px(3.))
                        .rounded_full()
                        .bg(p.accent)
                        .into_any_element(),
                );
            }

            let active = mark.transition.is_some();

            if beside && !active {
                continue;
            }

            let label = match mark.transition {
                Some(transition) => format!(
                    "{} · {}",
                    t(&format!("agent.editing.places.{}", mark.place)),
                    t(&format!("agent.editing.transitions.{}", transition_key(transition.kind)))
                ),
                None => t(match mark.place {
                    "intro" => "agent.editing.addIntro",
                    "outro" => "agent.editing.addOutro",
                    _ => "agent.editing.addTransition",
                }),
            };
            let item = mark.item.clone();
            let place = mark.place;

            content.push(
                div()
                    .id(SharedString::from(mark.key))
                    .absolute()
                    .left(px(INSET + mark.x as f32 - scroll.x - 10.))
                    .top(px(top + CLIP_INSET + if beside { 1. } else { STRIP_TOP + 15. }))
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .shadow(p.popover())
                    .cursor_pointer()
                    .bg(if active { p.accent } else { p.surface })
                    .when(!active, |button| button.opacity(0.).hover(|style| style.opacity(1.)))
                    .child(icon("transition", 12, if active { p.on_image } else { p.secondary }))
                    .tip(label)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let key = item.clone();
                        this.place = match place {
                            "intro" => shotpoet_editor::TransitionPlace::Intro,
                            "outro" => shotpoet_editor::TransitionPlace::Outro,
                            _ => shotpoet_editor::TransitionPlace::Join,
                        };
                        this.prop = PropTab::Motion;
                        this.store.update(cx, |store, cx| store.select_items(vec![key], cx));
                        this.reveal(format!("transition:{place}"), cx);
                    }))
                    .into_any_element(),
            );
        }
    }

    /// 属性面板换成选中片段的内容后，滚动到 `anchor` 处的一组属性
    fn reveal(&self, anchor: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(60)).await;

            let _ = this.update(cx, |this, cx| {
                let Some(field) = this.bounds_of(&anchor) else { return };
                let view = this.inspector_scroll.bounds();
                let mut offset = this.inspector_scroll.offset();

                if field.top() < view.top() {
                    offset.y += view.top() - field.top();
                } else if field.bottom() > view.bottom() {
                    offset.y -= field.bottom() - view.bottom();
                } else {
                    return;
                }

                this.inspector_scroll.set_offset(offset);
                cx.notify();
            });
        })
        .detach();
    }

    /// 轨道头：图标与名称，锁定，以及画面的显示或声音的开关；悬停时图标换成更多操作（视频轨静音、删除轨道）
    fn track_header(&self, track: &Track, index: usize, lane: Lane, scroll_y: f32, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = track.key.clone();
        let role = self.role_of(track, cx);
        let group = SharedString::from(format!("header-{key}"));
        let button = |id: String, name: &'static str, label: String, on: bool| {
            div()
                .id(SharedString::from(id))
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .wash(p.surface_hover)
                .child(icon(name, 16, if on { p.accent } else { p.primary }))
                .tip(label)
        };
        let (locked, hidden, muted) = (track.locked.unwrap_or(false), track.hidden.unwrap_or(false), track.muted.unwrap_or(false));
        let audio = track.kind == TrackKind::Audio;
        let video = track.kind == TrackKind::Video;
        let main = track.is_main();
        let anchor = format!("track-more-{key}");

        div()
            .id(SharedString::from(format!("track-header-{index}")))
            .group(group.clone())
            .absolute()
            .left_0()
            .right_0()
            .top(px(lane.top as f32 - scroll_y))
            .h(px(lane.height as f32 + LANE_GAP))
            .border_b_1()
            .border_color(p.border)
            .h_flex()
            .pl(px(15.))
            .pr(px(9.))
            .gap(px(4.))
            .items_center()
            .child(icon(role.icon(), 16, p.secondary))
            .child(div().ml(px(2.)).flex_1().min_w_0().truncate().t_caption_strong().text_color(p.secondary).child(role.label()))
            .child(
                button(
                    format!("lock-{key}"),
                    if locked { "lock" } else { "unlock-line" },
                    t(if locked { "agent.editing.unlockTrack" } else { "agent.editing.lockTrack" }),
                    locked,
                )
                .on_click({
                    let key = key.clone();

                    cx.listener(move |this, _, _, cx| {
                        this.change_track(&key, |track| track.locked = (!track.locked.unwrap_or(false)).then_some(true), cx);
                    })
                }),
            )
            .child(if audio {
                let key = key.clone();

                button(
                    format!("mute-{key}"),
                    if muted { "sound-off" } else { "sound" },
                    t(if muted { "agent.editing.unmuteTrack" } else { "agent.editing.muteTrack" }),
                    muted,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_track(&key, |track| track.muted = (!track.muted.unwrap_or(false)).then_some(true), cx);
                }))
            } else {
                let key = key.clone();

                button(
                    format!("hide-{key}"),
                    if hidden { "eye-off" } else { "eye" },
                    t(if hidden { "agent.editing.showTrack" } else { "agent.editing.hideTrack" }),
                    hidden,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.change_track(&key, |track| track.hidden = (!track.hidden.unwrap_or(false)).then_some(true), cx);
                }))
            })
            .when(!main || video, |row| {
                let label = t("common.more");

                row.child(
                    div()
                        .absolute()
                        .top(px(lane.height as f32 / 2.0 - 12.))
                        .left(px(11.))
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            button(anchor.clone(), "more", label, false).relative().bg(p.surface).child(self.measure(&anchor)).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let mut rows = Vec::new();

                                    if video {
                                        let key = key.clone();
                                        let label = t(if muted { "agent.editing.unmuteTrack" } else { "agent.editing.muteTrack" });

                                        rows.push(Action::new(if muted { "sound" } else { "sound-off" }, label, move |this, _, cx| {
                                            this.change_track(
                                                &key,
                                                |track| track.muted = (!track.muted.unwrap_or(false)).then_some(true),
                                                cx,
                                            );
                                        }));
                                    }

                                    if !main {
                                        let key = key.clone();

                                        rows.push(
                                            Action::new("trash", t("agent.editing.deleteTrack"), move |this, _, cx| {
                                                this.store.update(cx, |store, cx| {
                                                    let mut timeline = store.current_timeline();

                                                    timeline.tracks.retain(|track| track.key != key);
                                                    store.change(timeline, None, cx);
                                                });
                                            })
                                            .apart(),
                                        );
                                    }

                                    this.open_actions(&anchor, 200., rows, cx);
                                }),
                            ),
                        ),
                )
            })
            .into_any_element()
    }

    fn change_track(&mut self, key: &str, change: impl FnOnce(&mut Track), cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            let mut timeline = store.current_timeline();

            if let Some(track) = timeline.tracks.iter_mut().find(|track| track.key == key) {
                change(track);
            }

            store.change(timeline, None, cx);
        });
    }

    /// 片段的右键菜单：没有选中时先选中它
    fn clip_menu(&mut self, key: &str, sound: bool, muted: bool, cx: &mut Context<Self>) {
        if !self.store.read(cx).editing.selected.iter().any(|item| item == key) {
            let keys = vec![key.to_owned()];

            self.store.update(cx, |store, cx| store.select_items(keys, cx));
        }

        let single = self.store.read(cx).editing.selected.len() == 1;
        let target = key.to_owned();
        let mut rows = vec![
            Action::new("scissors", t("agent.editing.split"), |this, _, cx| this.store.update(cx, |store, cx| store.split_at_playhead(cx))),
            Action::new("copy", t("agent.editing.duplicate"), |this, _, cx| {
                this.store.update(cx, |store, cx| store.duplicate_selected(cx))
            })
            .enabled(single),
        ];

        if sound {
            let label = t(if muted { "agent.editing.unmute" } else { "agent.editing.mute" });

            rows.push(
                Action::new(if muted { "sound" } else { "sound-off" }, label, move |this, _, cx| {
                    this.edit_item(&target, &format!("mute:{target}"), cx, |item| Item {
                        muted: (!item.muted.unwrap_or(false)).then_some(true),
                        ..item.clone()
                    });
                })
                .enabled(single),
            );
        }

        rows.push(
            Action::new("trash", t("agent.editing.delete"), |this, _, cx| this.store.update(cx, |store, cx| store.remove_selected(cx)))
                .apart(),
        );
        self.open_actions(&format!("clip:{key}"), 200., rows, cx);
    }

    /// 片段：视频与图片为名称加缩略图条，音频为名称与波形，文字只有一行；选中时为 `accent` 底
    #[allow(clippy::too_many_arguments)]
    fn render_clip(
        &mut self,
        item: &Item,
        updated: bool,
        track: &Track,
        track_index: usize,
        box_width: f32,
        length: f64,
        lane: Lane,
        active: bool,
        handles: bool,
        dragging: bool,
        left: f32,
        top: f32,
        pps: f64,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let width = (box_width - 2.).max(4.);
        let store = self.store.read(cx);
        let images = store.images.clone();
        let source = store.sources.get(&item.key).cloned();
        let file = super::media::file_of(store, item);
        let note = if store.erasing_clip(item) { Some("canvasCuts.erasing") } else { updated.then_some("canvas.cut.updated") };
        let _ = store;
        let has_source = item.has_source();
        let missing = has_source && source.is_none();
        let name = self.clip_label(item, cx);
        let trimming = self.trimming.as_ref().is_some_and(|(key, _)| key == &item.key);
        let duration = if trimming { format_time(length, true) } else { duration_label(length) };
        let speed = speed_of(item);
        let visual = track.kind == TrackKind::Video;
        let text = track.kind == TrackKind::Text;
        let audio = track.kind == TrackKind::Audio;
        let sound = !text && source.as_ref().is_none_or(|source| source.kind != SourceKind::Image);
        let muted = item.muted.unwrap_or(false);
        let start = source_span(item, source.as_ref()).0;
        let key = item.key.clone();
        let dimmed = track.hidden.unwrap_or(false) || (audio && track.muted.unwrap_or(false));
        let silent = match (&source, &file) {
            (Some(source), Some(file)) if source.kind == SourceKind::Video => {
                self.media_info(file, false, cx).is_some_and(|info| !info.has_audio)
            }
            _ => false,
        };
        let role = self.role_of(track, cx);
        let tone = role.tint().tone(p);
        let (background, ink) = if active { (p.accent, p.on_image) } else { (tone.back, tone.text) };
        let height = lane.height as f32 - CLIP_INSET * 2.;
        let title_height = if text { height } else { STRIP_TOP };
        let radius = px(if visual { 12. } else { 8. });

        // 缩略图条与波形
        let body: Option<AnyElement> = if visual {
            let tile_h = height - STRIP_TOP - STRIP_INSET;
            let strip_area = div()
                .absolute()
                .left(px(STRIP_INSET))
                .right(px(STRIP_INSET))
                .bottom(px(STRIP_INSET))
                .top(px(STRIP_TOP))
                .overflow_hidden()
                .rounded_b(px(8.))
                .bg(Rgba { a: 0.24, ..rgb(0x000000) });

            let content: AnyElement = if missing {
                div().size_full().flex().items_center().justify_center().child(icon("film", 20, ink)).into_any_element()
            } else if source.as_ref().is_some_and(|source| source.kind == SourceKind::Image) {
                match source.as_ref().and_then(|source| images.get(&source.src)) {
                    Some(Thumb::Ready(image)) => {
                        let tile_w = tile_h * 16.0 / 9.0;
                        let count = (width / tile_w).ceil().max(1.0) as usize;

                        div()
                            .h_flex()
                            .size_full()
                            .children((0..count).map(|_| {
                                img(ImageSource::Image(image.clone()))
                                    .w(px(tile_w))
                                    .h(px(tile_h))
                                    .aspect_ratio(tile_w / tile_h)
                                    .flex_none()
                                    .object_fit(ObjectFit::Cover)
                            }))
                            .into_any_element()
                    }
                    _ => div().into_any_element(),
                }
            } else {
                let strip = file.as_ref().and_then(|file| self.media_strip(file, cx));
                let duration_total = file.as_ref().and_then(|file| self.media_info(file, false, cx)).map_or(0.0, |info| info.duration);

                match strip {
                    Some((frames, ratio)) => {
                        // 画面比格子宽时左右裁切，格子接近方形
                        let tile_w = (tile_h * ratio.min(FRAME_RATIO)).max(8.0);
                        let image_w = (tile_h * ratio).max(tile_w);
                        let tiles = (width / tile_w).ceil().max(1.0) as usize;
                        let count = frames.len();
                        let clip = item.clone();

                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                for index in 0..tiles {
                                    let x = index as f32 * tile_w;
                                    let center = x + tile_w / 2.0;
                                    let time = start + source_elapsed(&clip, center as f64 / pps, length);
                                    let at = if duration_total > 0.0 {
                                        ((time / duration_total) * count as f64).floor().clamp(0.0, count as f64 - 1.0) as usize
                                    } else {
                                        0
                                    };
                                    let left = bounds.origin.x + px(x);
                                    let right = (left + px(tile_w)).min(bounds.right());
                                    let cell = Bounds::new(point(left, bounds.origin.y), size(right - left, bounds.size.height));
                                    let tile = Bounds::new(
                                        point(left - px((image_w - tile_w) / 2.0), bounds.origin.y),
                                        size(px(image_w), bounds.size.height),
                                    );
                                    let corner = |on: bool| px(if on { 8. } else { 0. });
                                    let corners = Corners {
                                        bottom_left: corner(index == 0),
                                        bottom_right: corner(index + 1 == tiles),
                                        ..Corners::default()
                                    };
                                    let _ = window.paint_image(cell, tile, corners, frames[at].clone(), 0, false);
                                }
                            },
                        )
                        .absolute()
                        .size_full()
                        .into_any_element()
                    }
                    None => div().into_any_element(),
                }
            };

            Some(strip_area.child(content).into_any_element())
        } else if audio && let Some(file) = file.as_ref() {
            match self.media_peaks(file, cx) {
                Some(peaks) if !peaks.is_empty() => {
                    let color = if muted { Rgba { a: 0.4, ..ink } } else { ink };
                    let wave = height - STRIP_TOP - 2.;
                    let clip = item.clone();

                    Some(
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, _| {
                                let pixels = f32::from(bounds.size.width);
                                let mid = bounds.origin.y + bounds.size.height / 2.0;
                                let bar_h = f32::from(bounds.size.height);
                                let mut x = 0.0;

                                while x < pixels {
                                    let time = start + source_elapsed(&clip, f64::from(x / pixels) * length, length);
                                    let at = ((time * super::media::PEAKS_PER_SECOND) as usize).min(peaks.len() - 1);
                                    let bar = (peaks[at] * (bar_h - 2.0)).max(1.0);

                                    window.paint_quad(fill(
                                        Bounds::new(point(bounds.origin.x + px(x), mid - px(bar / 2.0)), size(px(1.), px(bar))),
                                        color,
                                    ));
                                    x += 2.5;
                                }
                            },
                        )
                        .absolute()
                        .left(px(6.))
                        .right(px(6.))
                        .bottom(px(3.))
                        .h(px(wave))
                        .into_any_element(),
                    )
                }
                _ => None,
            }
        } else {
            None
        };

        let title = div()
            .h_flex()
            .relative()
            .h(px(title_height))
            .pl(px(if text { 10. } else { 8. }))
            .pr(px(6.))
            .items_center()
            .overflow_hidden()
            .t_caption_strong()
            .text_color(ink)
            .when_some(note, |row, note| {
                row.child(
                    div()
                        .id(SharedString::from(format!("clip-note-{key}")))
                        .mr(px(4.))
                        .size(px(8.))
                        .flex_none()
                        .rounded_full()
                        .bg(if active { p.on_image } else { p.accent })
                        .tip(t(note)),
                )
            })
            .when(width > 24., |row| row.child(div().min_w_0().truncate().child(name.clone())))
            .when(matches!(role, Role::Video | Role::Overlay | Role::Music) && width > 84., |row| {
                row.child(div().ml(px(12.)).flex_none().whitespace_nowrap().tabular().child(duration.clone()))
            })
            .when(speed != 1.0 && width > 130., |row| row.child(div().ml(px(8.)).flex_none().child(format!("{speed}×"))))
            .child(div().flex_1().min_w_0())
            .when(sound && muted && width > 40., |row| {
                row.child(
                    div()
                        .id(SharedString::from(format!("clip-muted-{key}")))
                        .flex_none()
                        .child(icon("sound-off", 14, ink))
                        .tip(t("desktop.cut.muted")),
                )
            });
        let menu_key = item.key.clone();
        let can_mute = sound && !silent;

        div()
            .id(SharedString::from(format!("clip-{}", item.key)))
            .absolute()
            .left(px(left))
            .top(px(top + CLIP_INSET))
            .w(px(width))
            .h(px(height))
            .rounded(radius)
            .bg(background)
            .cursor_grab()
            .when(dragging, |clip| clip.shadow(p.popover()))
            .when(dimmed, |clip| clip.opacity(0.48))
            .child(self.measure(&format!("clip:{}", item.key)))
            .child(title)
            .children(body)
            .when(missing, |clip| {
                clip.child(div().absolute().top_0().left_0().size_full().rounded(radius).shadow(vec![inset_ring(p.warning)]))
            })
            .when(active && handles && !missing && !track.locked.unwrap_or(false), |clip| {
                clip.child(trim_handle(&item.key, TrimSide::In, height, p)).child(trim_handle(&item.key, TrimSide::Out, height, p))
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    let shift = event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
                    this.clip_down(&key, track_index, event.position, shift, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.clip_menu(&menu_key, can_mute, muted, cx);
                }),
            )
            .into_any_element()
    }
}

/// 播放头的滑块：上边圆角的矩形，下端收成尖角
fn paint_head(bounds: Bounds<Pixels>, color: Rgba, window: &mut Window) {
    let at = |x: f32, y: f32| point(bounds.origin.x + px(x), bounds.origin.y + px(y));
    let mut path = PathBuilder::fill();

    path.move_to(at(2., 0.));
    path.line_to(at(12., 0.));
    path.curve_to(at(14., 2.), at(14., 0.));
    path.line_to(at(14., 10.5));
    path.curve_to(at(13.2, 12.2), at(14., 11.6));
    path.line_to(at(8., 16.4));
    path.curve_to(at(6., 16.4), at(7., 17.2));
    path.line_to(at(0.8, 12.2));
    path.curve_to(at(0., 10.5), at(0., 11.6));
    path.line_to(at(0., 2.));
    path.curve_to(at(2., 0.), at(0., 0.));
    path.close();

    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

fn transition_key(kind: shotpoet_editor::TransitionKind) -> &'static str {
    use shotpoet_editor::TransitionKind::*;

    match kind {
        Fade => "fade",
        Black => "black",
        White => "white",
        SlideLeft => "slideLeft",
        SlideRight => "slideRight",
        SlideUp => "slideUp",
        SlideDown => "slideDown",
        WipeLeft => "wipeLeft",
        WipeRight => "wipeRight",
        Circle => "circle",
        Zoom => "zoom",
    }
}

pub fn transition_label(kind: shotpoet_editor::TransitionKind) -> String {
    t(&format!("agent.editing.transitions.{}", transition_key(kind)))
}

pub fn transition_value(kind: shotpoet_editor::TransitionKind) -> &'static str {
    transition_key(kind)
}

/// 入点与出点的把手：可拖动的范围宽 12，居中于片段边缘；可见部分为 7 宽的 `accent` 圆角条，中间一条白线
fn trim_handle(key: &str, side: TrimSide, height: f32, p: Palette) -> AnyElement {
    let inn = side == TrimSide::In;
    let bar = (height - 20.).clamp(16., 56.);

    div()
        .id(SharedString::from(format!("trim-{key}-{inn}")))
        .absolute()
        .top(px((height - bar) / 2.))
        .h(px(bar))
        .w(px(12.))
        .when(inn, |handle| handle.left(px(-5.)))
        .when(!inn, |handle| handle.right(px(-5.)))
        .cursor_ew_resize()
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(7.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(3.5))
                .bg(p.accent)
                .when(inn, |bar| bar.left(px(4.)))
                .when(!inn, |bar| bar.right(px(4.)))
                .child(div().w(px(1.)).h(px(16.)).bg(p.on_image)),
        )
        .into_any_element()
}

/// 关键帧的菱形：`size` 为边长，`ring` 为描边色
pub fn diamond(color: Rgba, ring: Rgba, size_px: f32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let center = bounds.center();
            let half = px(size_px * 0.72);

            for (extra, fill_color) in [(px(1.), ring), (px(0.), color)] {
                let mut builder = PathBuilder::fill();
                builder.move_to(point(center.x, center.y - half - extra));
                builder.line_to(point(center.x + half + extra, center.y));
                builder.line_to(point(center.x, center.y + half + extra));
                builder.line_to(point(center.x - half - extra, center.y));
                builder.close();

                if let Ok(path) = builder.build() {
                    window.paint_path(path, fill_color);
                }
            }
        },
    )
    .size(px(size_px + 4.))
}
