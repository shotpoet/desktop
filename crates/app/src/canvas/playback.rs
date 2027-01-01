//! 节点共用一条播放通道。播放状态和波形只属于当前画布，不进入协作写入或撤销队列

use super::*;
use std::{sync::Arc, time::Instant};
pub(super) use stream::Input;
use stream::{Face, Wave};
use tokio::sync::Semaphore;

mod controls;
mod preview;
mod stream;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Track {
    node: String,
    asset: String,
    path: String,
    audio: bool,
}

/// 画面左下角的说明：时长与首尾帧
pub(super) fn picture_tag(text: String, p: Palette) -> Div {
    div()
        .absolute()
        .left(px(10.))
        .bottom(px(10.))
        .h(px(24.))
        .px(px(6.))
        .flex()
        .items_center()
        .rounded(px(6.))
        .bg(p.shade())
        .t_caption_strong()
        .text_color(p.on_image)
        .child(text)
}

/// 节点在屏幕上的尺寸够不够显示波形与按钮
fn roomy((w, h): XY) -> bool {
    w >= 92. && h >= 54.
}

impl Track {
    fn from(node: &Value) -> Option<Self> {
        let kind = media(node);
        if !matches!(kind, "audio" | "video") {
            return None;
        }
        let out = output(node);
        if out["status"] != "succeeded" || !out["deletedAt"].is_null() || out["pending"] == true {
            return None;
        }
        let asset = out["id"].as_str().filter(|s| !s.is_empty())?;
        let path = out[kind].as_str().or_else(|| out["file"].as_str()).filter(|s| s.starts_with("/api/"))?;
        Some(Self { node: key(node).into(), asset: asset.into(), path: path.into(), audio: kind == "audio" })
    }
}

#[derive(Clone, Copy)]
enum Action {
    Preview,
    Toggle,
    Mute,
    Seek(f64),
}

enum Gesture {
    Wave(Rc<Track>, Point<Pixels>, f64),
    Seek(Rc<Track>, Bounds<Pixels>),
}

/// 同时读取的波形数，读取会解码整段声音
const READS: usize = 2;
/// 读取失败的波形隔这么久后再试
const RETRY: Duration = Duration::from_secs(30);

fn fraction(x: Pixels, bounds: Bounds<Pixels>) -> f64 {
    (f64::from(f32::from(x - bounds.origin.x)) / f64::from(f32::from(bounds.size.width).max(1.))).clamp(0., 1.)
}

#[derive(Clone)]
enum Controller {
    Node(WeakEntity<Canvas>),
    Preview(WeakEntity<Face>),
}

struct Card {
    controller: Controller,
    track: Rc<Track>,
    size: XY,
    radius: f32,
    selected: bool,
    playing: bool,
    failed: bool,
    muted: bool,
    duration: f64,
    progress: f64,
    wave: Option<Wave>,
}

#[derive(Default)]
pub(super) struct Playback {
    face: Option<Entity<Face>>,
    gate: std::cell::OnceCell<Arc<Semaphore>>,
    waves: HashMap<Rc<Track>, Wave>,
    reading: HashMap<Rc<Track>, Task<()>>,
    unread: HashMap<Rc<Track>, Instant>,
    gesture: Option<Gesture>,
    board: String,
    epoch: u64,
    blurred: bool,
}

impl Playback {
    fn current(&self, track: &Track, cx: &App) -> Option<&Entity<Face>> {
        self.face.as_ref().filter(|view| view.read(cx).ui.track.as_ref() == track)
    }

    pub(super) fn stop(&mut self, cx: &mut App) {
        if let Some(view) = self.face.take() {
            view.update(cx, |face, cx| face.stop(cx));
        }
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.stop(cx);
        self.gesture = None;
    }

    /// 换画布或访问权限变化时丢弃已读取的波形
    pub(super) fn reset(&mut self, cx: &mut App) {
        self.clear(cx);
        self.reading.clear();
        self.unread.clear();
        self.waves.clear();
    }

    pub(super) fn focus(&mut self, active: bool, cx: &mut App) {
        self.blurred = !active;
        if !active {
            self.stop(cx);
            self.gesture = None;
        }
    }

    pub(super) fn busy(&self, cx: &App) -> bool {
        self.blurred || self.face.as_ref().is_some_and(|face| face.read(cx).decoding())
    }

    pub(super) fn take_position(&mut self, node: &str, asset: &str, path: &str, cx: &mut App) -> f64 {
        let at = self
            .face
            .as_ref()
            .map(|face| face.read(cx))
            .filter(|face| {
                let track = &face.ui.track;
                track.node == node && track.asset == asset && track.path == path
            })
            .map_or(0., Face::position);
        self.stop(cx);
        self.gesture = None;
        at
    }
}

impl Canvas {
    pub(super) fn playback_ready(&self, cx: &App) -> bool {
        let client = self.client(cx);
        !self.playback.blurred
            && !self.denied
            && !self.closing
            && !self.board.is_empty()
            && self.guest == client.is_canvas_guest()
            && (self.guest || client.has_session())
            && self.viewer.is_none()
            && !self.studio.active()
            && !self.cut.full()
            && self.director.is_none()
            && ui::dialog::current(cx).is_none()
    }

    /// 节点在屏幕上的尺寸，隐藏或在视野外时为空
    pub(super) fn shown_size(&self, id: &str) -> Option<XY> {
        if self.storyboard_active() {
            return self.board_size(id);
        }
        let r = self.boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let (w, h) = (r.w * self.scale, r.h * self.scale);
        (x + w > 0. && y + h > 0. && x < self.visible_size().0 && y < self.size.1).then_some((w, h))
    }

    fn track_size(&self, track: &Track) -> Option<XY> {
        let size = self.shown_size(&track.node)?;
        let node = self.node(&track.node)?;
        let size = if track.audio || self.storyboard_active() { size } else { self.media_size(node, size) };
        (Track::from(node).as_ref() == Some(track)).then_some(size)
    }

    fn track_radius(&self, track: &Track, size: XY) -> f32 {
        match self.node(&track.node).filter(|_| !track.audio) {
            Some(node) => self.media_radius(node, size),
            None => self.card_radius(size),
        }
    }

    /// 依次读取视野内音频节点的波形，选中的节点优先
    fn read_waves(&mut self, cx: &mut Context<Self>) {
        let free = READS.saturating_sub(self.playback.reading.len());
        if free == 0 {
            return;
        }
        let state = &self.playback;
        let mut found: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| media(node) == "audio" && self.shown_size(key(node)).is_some_and(roomy))
            .filter_map(Track::from)
            .filter(|track| {
                !state.waves.contains_key(track)
                    && !state.reading.contains_key(track)
                    && state.unread.get(track).is_none_or(|at| at.elapsed() > RETRY)
            })
            .collect();
        found.sort_by_key(|track| !self.selected.contains(&track.node));
        for track in found.into_iter().take(free) {
            let Some(input) = self.playback_input(&track.path, cx) else { continue };
            let track = Rc::new(track);
            let ticket = track.clone();
            let read = cx.spawn(async move |this, cx| {
                let wave = Wave::load(input, track.asset.clone()).await;
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.playback;
                    state.reading.remove(&track);
                    if let Some(wave) = wave {
                        if let Some(face) = state.current(&track, cx).cloned() {
                            face.update(cx, |face, cx| face.set_wave(wave, cx));
                        }
                        state.unread.remove(&track);
                        state.waves.insert(track, wave);
                    } else {
                        state.unread.insert(track, Instant::now());
                    }
                    cx.notify();
                });
            });
            self.playback.reading.insert(ticket, read);
        }
    }

    /// 视频的播放条只在单独选中时显示
    fn only_selected(&self, id: &str) -> bool {
        matches!(self.selected.as_slice(), [only] if only == id)
    }

    fn playback_card(&self, node: &Value, track: Rc<Track>, size: XY, selected: bool, cx: &Context<Self>) -> Card {
        let wave = self.playback.waves.get(&track).copied();
        let duration = wave
            .map(|wave| wave.duration)
            .or_else(|| {
                layout::output_seconds(output(node))
                    .or_else(|| self.video_posters.get(node).map(|p| p.seconds))
                    .or_else(|| node["generation"]["duration"].as_f64())
            })
            .unwrap_or_default();
        Card {
            controller: Controller::Node(cx.weak_entity()),
            size,
            radius: self.track_radius(&track, size),
            selected,
            wave,
            duration,
            muted: !self.tools.sound,
            track,
            playing: false,
            failed: false,
            progress: 0.,
        }
    }

    pub(super) fn playback_input(&self, path: &str, cx: &App) -> Option<Input> {
        if !path.starts_with(if self.guest { "/api/canvas/shared/" } else { "/api/files/" }) || path.contains(['\\', '#']) {
            return None;
        }
        let client = self.client(cx);
        let url = client.site().join(path).ok()?;
        if self.denied
            || self.guest != client.is_canvas_guest()
            || url.origin() != client.site().origin()
            || !self.guest && (!client.has_session() || !url.path().starts_with("/api/files/"))
        {
            return None;
        }
        let (url, headers) = client.file_source(path);
        if url.is_empty() || self.guest && !headers.is_empty() {
            return None;
        }
        let gate = self.playback.gate.get_or_init(|| Arc::new(Semaphore::new(2))).clone();
        let local = self.store.read(cx).local.as_ref().filter(|_| !self.guest).map(|l| l.workspace.clone());
        Some(Input { remote: shotpoet_player::Source::url(url, headers), local, gate })
    }

    fn activate_track(&mut self, track: Rc<Track>, cx: &mut Context<Self>) -> Option<Entity<Face>> {
        if !self.playback_ready(cx) {
            return None;
        }
        let size = self.track_size(&track)?;
        if let Some(view) = self.playback.current(&track, cx) {
            return Some(view.clone());
        }
        let input = self.playback_input(&track.path, cx)?;
        self.playback.stop(cx);
        let selected = self.only_selected(&track.node);
        let card = self.playback_card(self.node(&track.node)?, track, size, selected, cx);
        let view = cx.new(|cx| Face::new(card, input, cx));
        self.playback.face = Some(view.clone());
        Some(view)
    }

    pub(super) fn play_agent_video(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(track) = self.node(id).and_then(Track::from).filter(|track| !track.audio) else { return };
        let Some(view) = self.activate_track(Rc::new(track), cx) else { return };
        if self.cut_playing(cx) {
            self.pause_cut(cx);
        }
        view.update(cx, |face, cx| {
            if face.ui.playing {
                face.manual = true;
            } else {
                face.command(Action::Toggle, cx);
            }
        });
        cx.notify();
    }

    pub(super) fn toggle_canvas_sound(&mut self, cx: &mut Context<Self>) {
        self.tools.sound = !self.tools.sound;
        self.tools.save();
        if let Some(view) = &self.playback.face {
            view.update(cx, |face, cx| face.set_muted(!self.tools.sound, cx));
        }
        cx.notify();
    }

    fn play_action(&mut self, track: Rc<Track>, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if self.space || self.hand || self.track_size(&track).is_none() || !self.playback_ready(cx) {
            return;
        }
        self.focus.focus(window, cx);
        if matches!(action, Action::Mute) {
            return self.toggle_canvas_sound(cx);
        }
        if !self.selected.contains(&track.node) {
            self.select(vec![track.node.clone()], cx);
        }
        if self.cut_playing(cx) {
            self.pause_cut(cx);
        }
        if let Some(view) = self.activate_track(track, cx) {
            view.update(cx, |face, cx| face.command(action, cx));
            cx.notify();
        }
    }

    fn hover_track(&mut self, track: Rc<Track>, over: bool, cx: &mut Context<Self>) {
        if !over {
            if self.playback.current(&track, cx).is_some_and(|face| !face.read(cx).manual) {
                self.playback.stop(cx);
                cx.notify();
            }
            return;
        }
        if cx.reduce_motion()
            || self.drag.is_some()
            || self.space
            || self.hand
            || !matches!(self.panel, None | Some(Panel::Nodes | Panel::Groups | Panel::Library | Panel::Templates))
            || self.cut_playing(cx)
            || self.playback.face.as_ref().map(|face| face.read(cx)).is_some_and(|face| face.manual && face.ui.playing)
        {
            return;
        }
        if let Some(view) = self.activate_track(track, cx) {
            view.update(cx, |face, cx| face.command(Action::Preview, cx));
            cx.notify();
        }
    }

    pub(super) fn scrub(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(Gesture::Seek(track, bounds)) = &self.playback.gesture
            && let Some(face) = self.playback.current(track, cx)
        {
            let progress = fraction(event.position.x, *bounds);
            face.update(cx, |face, cx| face.command(Action::Seek(progress), cx));
        }
    }

    pub(super) fn end_scrub(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        match self.playback.gesture.take() {
            Some(Gesture::Wave(track, start, progress))
                if f32::from(start.x - event.position.x).hypot(f32::from(start.y - event.position.y)) < 4. =>
            {
                self.play_action(track, Action::Seek(progress), window, cx);
            }
            Some(Gesture::Seek(track, bounds)) => {
                self.play_action(track, Action::Seek(fraction(event.position.x, bounds)), window, cx);
            }
            _ => {}
        }
    }

    pub(super) fn sync_playback(&mut self, cx: &mut Context<Self>) {
        if self.playback.board != self.board || self.playback.epoch != self.access_epoch {
            self.playback.reset(cx);
            self.playback.board.clone_from(&self.board);
            self.playback.epoch = self.access_epoch;
        }
        self.sync_cut_node(cx);
        if !self.playback_ready(cx) || self.cut_playing(cx) {
            self.playback.stop(cx);
            self.playback.gesture = None;
            return;
        }
        if self.drag.is_none() {
            self.read_waves(cx);
        }
        if let Some(view) = &self.playback.face {
            let face = view.read(cx);
            let selected = self.only_selected(&face.ui.track.node);
            if let Some(size) = self.track_size(&face.ui.track)
                && (selected || !face.manual && !face.ui.track.audio)
                && (face.manual || matches!(self.drag, None | Some(Drag::Move { .. })) || face.ui.track.audio)
            {
                if face.ui.selected != selected || face.ui.size != size {
                    let radius = self.track_radius(&face.ui.track, size);
                    view.update(cx, |face, cx| {
                        face.ui.selected = selected;
                        face.ui.size = size;
                        face.ui.radius = radius;
                        cx.notify();
                    });
                }
                return;
            }
            self.playback.stop(cx);
        }
    }

    pub(super) fn node_playback(&self, node: &Value, size: XY, selected: bool, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if node["cut"].is_object() {
            return Some(self.cut_face(node, size, p, cx));
        }
        let track = Rc::new(Track::from(node)?);
        let mut layer = div().id("node-media").absolute().inset_0();
        if !track.audio {
            let track = track.clone();
            layer = layer.on_hover(cx.listener(move |this, over: &bool, _, cx| this.hover_track(track.clone(), *over, cx)));
        }
        if let Some(face) = self.playback.current(&track, cx) {
            layer = layer.child(face.clone().cached(StyleRefinement::default().size_full()));
        } else if track.audio || selected {
            layer = layer.child(self.playback_card(node, track, size, selected, cx).view(None, p));
        } else if size.0.min(size.1) >= 24. {
            let side = (size.0.min(size.1) * 0.5).min(36.);
            let seconds = layout::output_seconds(output(node))
                .or_else(|| self.video_posters.get(node).map(|poster| poster.seconds))
                .or_else(|| node["generation"]["duration"].as_f64())
                .filter(|seconds| *seconds > 0. && size.0 >= 120. && size.1 >= 76.);
            layer = layer
                .flex()
                .items_center()
                .justify_center()
                .child(div().size(px(side)).rounded_full().bg(p.shade()).flex().items_center().justify_center().child(icon(
                    "play",
                    (side * 20. / 36.) as u32,
                    p.on_image,
                )))
                .when_some(seconds, |d, seconds| d.child(picture_tag(crate::stages::storyboard::logic::clock(seconds), p)));
        }
        Some(layer.into_any_element())
    }
}
