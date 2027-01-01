//! 视频标注以帧号定位，预览和提交均定位每帧中点

use super::*;
use crate::stages::storyboard::player::render_image;
use layer::Gesture;

#[derive(Clone, Copy)]
pub(super) enum Handle {
    Cursor,
    Start,
    End,
}

pub(super) struct Video {
    pub source: Option<Source>,
    pub player: Option<Entity<ShotPlayer>>,
    pub cursor: u32,
    pub start: u32,
    pub end: u32,
    pub playing: bool,
    pub frames: u32,
    fps: f64,
    duration: f64,
    muted: bool,
    strip: BoundsCell,
    images: Vec<Arc<RenderImage>>,
}

pub(super) fn time(t: f64) -> String {
    let ticks = (t * 100.).floor() as usize;
    format!("{:02}:{:02}.{:02}", ticks / 6000, ticks / 100 % 60, ticks % 100)
}

impl Video {
    pub fn new(asset: &Asset) -> Self {
        Self {
            source: None,
            player: None,
            cursor: 0,
            start: 0,
            end: 0,
            playing: false,
            frames: 0,
            fps: if asset.rate > 0. { asset.rate } else { 24. },
            duration: 0.,
            muted: true,
            strip: BoundsCell::default(),
            images: vec![],
        }
    }
    pub fn picture(&self, cx: &App) -> Option<Arc<RenderImage>> {
        self.player.as_ref()?.read(cx).preview_frame().0
    }
    pub fn seconds(&self, frame: u32) -> f64 {
        f64::from(frame) / self.fps
    }
    pub fn seek_time(&self, frame: u32) -> f64 {
        ((f64::from(frame) + 0.5) / self.fps).min((self.duration - 0.001).max(0.))
    }
    pub fn stop(&mut self, cx: &mut App) {
        if let Some(player) = self.player.take() {
            player.update(cx, |p, cx| {
                if self.playing {
                    p.preview_at(self.seek_time(self.cursor), false, cx);
                }
                if let (Some(image), _) = p.preview_frame() {
                    cx.drop_image(image, None);
                }
            });
        }
        self.playing = false;
        self.source = None;
        for frame in self.images.drain(..) {
            cx.drop_image(frame, None);
        }
    }
}

impl Marks {
    pub(super) fn load_video(
        &mut self,
        source: Source,
        info: shotpoet_player::MediaInfo,
        poster: Option<ImageSource>,
        cx: &mut Context<Self>,
    ) {
        self.size = (info.width.max(1) as f32, info.height.max(1) as f32);
        let aspect = self.aspect();
        let Some(v) = self.video.as_mut() else { return };
        if self.source.rate <= 0. && info.fps.is_finite() && info.fps > 0. {
            v.fps = info.fps
        }
        let first = v.duration == 0.;
        v.duration = info.duration;
        v.frames = (v.fps * v.duration).round().max(1.) as u32;
        v.cursor = v.cursor.min(v.frames);
        if v.end == 0 || v.end > v.frames || v.start >= v.end {
            v.start = 0;
            v.end = v.frames;
        }
        v.source = Some(source.clone());
        v.muted = true;
        let player = cx.new(|cx| ShotPlayer::new(source.clone(), poster, aspect, v.duration, cx));
        cx.observe(&player, |this, player, cx| {
            let Some(v) = this.video.as_mut().filter(|v| v.player.as_ref() == Some(&player)) else { return };
            let player = player.read(cx);
            let (position, _, playing) = player.transport();
            let (frame, failed) = player.preview_frame();
            if failed {
                this.error = Some(t("detail.frameUnreadable"));
            }
            this.ready = frame.is_some() && !failed;
            if v.playing {
                v.cursor = ((position * v.fps).round() as u32).min(v.frames);
                if v.cursor >= v.end || !playing {
                    v.cursor = v.cursor.min(v.end);
                    this.pause(cx);
                }
            }
            cx.notify();
        })
        .detach();
        player.update(cx, |p, cx| {
            p.toggle_mute();
            p.preview_at(v.seek_time(v.cursor), false, cx)
        });
        v.player = Some(player);
        if first {
            self.normalize_duration();
        } else {
            self.normalize();
        }
        self.loading = Some(cx.spawn(async move |this, cx| {
            let frames = shotpoet_player::spawn(move || {
                shotpoet_player::filmstrip(&source, 12, 68).map(|images| images.iter().map(render_image).collect())
            })
            .await;
            let _ = this.update(cx, |s, cx| {
                if let Some(v) = &mut s.video {
                    v.images = frames.unwrap_or_default();
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn normalize_duration(&mut self) {
        if self.draft["kind"] == "video"
            && let Some(v) = &self.video
        {
            self.draft["duration"] = json!(v.seconds(v.end - v.start).round().max(1.) as i64);
        }
        self.normalize();
    }

    pub(super) fn seek(&mut self, frame: u32, play: bool, cx: &mut Context<Self>) {
        let Some(v) = self.video.as_mut() else { return };
        let Some(player) = &v.player else { return };
        v.cursor = frame.min(v.frames);
        v.playing = play;
        let at = v.seek_time(v.cursor);
        player.update(cx, |p, cx| p.preview_at(at, play, cx));
        cx.notify();
    }

    pub(super) fn pause(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &self.video
            && v.playing
        {
            self.seek(v.cursor, false, cx);
        }
    }

    pub(super) fn capture(&mut self, action: Submit, cx: &mut Context<Self>) {
        if self.ready && !self.busy {
            self.pause(cx);
            cx.emit(action);
        }
    }

    pub(super) fn video_key(&mut self, key: &str, shift: bool, repeat: bool, cx: &mut Context<Self>) -> bool {
        let Some(v) = self.video.as_mut() else { return false };
        if !self.ready || repeat && matches!(key, "space" | "k" | "m" | "i" | "o" | "s") {
            return true;
        }
        match key {
            "space" | "k" => self.transport("space", cx),
            "m" => self.transport("mute", cx),
            "s" => self.capture(if shift { Submit::Reference } else { Submit::Current }, cx),
            "i" | "o" => {
                let span = (v.fps * 0.5).ceil() as u32;
                if key == "i" && (shift || v.end.saturating_sub(v.cursor) >= span) {
                    v.start = if shift { 0 } else { v.cursor };
                } else if key == "o" && (shift || v.cursor.saturating_sub(v.start) >= span) {
                    v.end = if shift { v.frames } else { v.cursor };
                } else {
                    return true;
                }
                self.normalize_duration();
                self.error = None;
                cx.notify();
            }
            _ => {
                let step = if shift { 1 } else { v.fps.round() as u32 };
                let at = match key {
                    "home" => v.start,
                    "end" => v.end,
                    "left" => v.cursor.saturating_sub(step),
                    "right" => v.cursor.saturating_add(step),
                    "," => v.cursor.saturating_sub(1),
                    "." => v.cursor.saturating_add(1),
                    _ => return false,
                };
                let at = at.clamp(v.start, v.end);
                self.seek(at, false, cx);
            }
        }
        true
    }

    fn transport(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(v) = self.video.as_ref() else { return };
        if !self.ready || self.busy {
            return;
        }
        match key {
            "space" if v.playing => self.pause(cx),
            "space" => self.seek(if v.cursor >= v.end || v.cursor < v.start { v.start } else { v.cursor }, true, cx),
            "left" => self.seek(v.cursor.saturating_sub(1).clamp(v.start, v.end), false, cx),
            "right" => self.seek(v.cursor.saturating_add(1).clamp(v.start, v.end), false, cx),
            "mute" => {
                if let Some(v) = &mut self.video
                    && let Some(player) = &v.player
                {
                    player.update(cx, |p, _| p.toggle_mute());
                    v.muted = !v.muted;
                }
                cx.notify();
            }
            _ => {}
        }
    }

    pub(super) fn scrub(&mut self, x: Pixels, handle: Handle, cx: &mut Context<Self>) {
        let Some(v) = self.video.as_mut() else { return };
        let bounds = v.strip.get();
        let at = ((x - bounds.origin.x) / bounds.size.width.max(px(1.))).clamp(0., 1.);
        let frame = (f64::from(at) * f64::from(v.frames)).round() as u32;
        let min = (0.5 * v.fps).ceil() as u32;
        let target = match handle {
            Handle::Cursor => frame.clamp(v.start, v.end),
            Handle::Start => {
                v.start = frame.min(v.end.saturating_sub(min));
                v.start
            }
            Handle::End => {
                v.end = frame.max(v.start.saturating_add(min)).min(v.frames);
                v.end
            }
        };
        if !matches!(handle, Handle::Cursor) {
            self.normalize_duration();
        }
        self.error = None;
        self.seek(target, false, cx);
    }

    pub(super) fn timeline(&self, v: &Video, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let ratio = |n: u32| n as f32 / v.frames.max(1) as f32;
        let begin = |handle: Handle| {
            cx.listener(move |s, e: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                if s.busy || !s.ready {
                    return;
                }
                s.focus.focus(window, cx);
                s.drag = Some(Gesture::Seek(handle));
                s.scrub(e.position.x, handle, cx);
            })
        };
        let bar = div()
            .id("marks-strip")
            .relative()
            .w_full()
            .h(px(34.))
            .flex_none()
            .rounded(px(6.))
            .bg(p.surface_hover)
            .cursor_pointer()
            .child(v.strip.track())
            .on_mouse_down(MouseButton::Left, begin(Handle::Cursor))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .h_flex()
                    .overflow_hidden()
                    .rounded(px(6.))
                    .children(v.images.iter().map(|frame| img(frame.clone()).min_w_0().flex_1().h_full().object_fit(ObjectFit::Cover))),
            )
            .child(div().absolute().left_0().top_0().h_full().w(relative(ratio(v.start))).bg(p.overlay_image))
            .child(div().absolute().right_0().top_0().h_full().w(relative(1. - ratio(v.end))).bg(p.overlay_image))
            .child(
                div()
                    .absolute()
                    .left(relative(ratio(v.start)))
                    .w(relative(ratio(v.end - v.start)))
                    .h_full()
                    .border_1()
                    .border_color(p.accent),
            )
            .children(
                self.items
                    .iter()
                    .filter_map(|m| m.frame)
                    .map(|n| div().absolute().left(relative(ratio(n))).top(px(2.)).size(px(6.)).rounded_full().bg(p.accent)),
            )
            .children([("marks-start", Handle::Start, v.start), ("marks-end", Handle::End, v.end)].into_iter().map(|(id, handle, f)| {
                div()
                    .id(id)
                    .absolute()
                    .left(relative(ratio(f)))
                    .ml(px(-5.))
                    .w(px(10.))
                    .h_full()
                    .rounded(px(4.))
                    .bg(p.accent)
                    .cursor(CursorStyle::ResizeLeftRight)
                    .on_mouse_down(MouseButton::Left, begin(handle))
            }))
            .child(div().absolute().left(relative(ratio(v.cursor))).w(px(2.)).h_full().bg(p.on_image));
        let (play, glyph) = if v.playing { ("detail.video.pause", "pause") } else { ("detail.video.play", "play") };
        let (mute, speaker) = if v.muted { ("detail.video.unmute", "sound-off") } else { ("detail.video.mute", "sound") };
        let actions = [
            ("left", "chevron-left", "detail.timeline.previousFrame"),
            ("space", glyph, play),
            ("right", "chevron-right", "detail.timeline.nextFrame"),
            ("mute", speaker, mute),
        ];
        let range = format!("{} – {}", time(v.seconds(v.start)), time(v.seconds(v.end)));
        let frames = ["current", "first", "last", "use"].into_iter().map(|key| (t(&format!("detail.frame.{key}")), json!(key))).collect();
        let row = div()
            .h_flex()
            .items_center()
            .h(px(34.))
            .w_full()
            .gap(px(4.))
            .children(actions.into_iter().map(|(key, icon, label)| {
                bar::glyph(SharedString::from(format!("marks-{key}")), icon, t(label), false, true, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.transport(key, cx)
                    },
                ))
            }))
            .child(div().t_small().child(time(v.seconds(v.cursor))))
            .child(div().flex_1().min_w_0().t_caption().truncate().text_color(p.secondary).child(range))
            .child(div().t_caption().text_color(p.secondary).child(t(if self.clip_mode() {
                "canvasMarks.clip"
            } else {
                "canvasMarks.still"
            })))
            .child(self.pick("capture", t("detail.frame.capture"), frames, cx));
        div().v_flex().gap(px(4.)).w_full().h(px(72.)).flex_none().child(bar).child(row)
    }
}
