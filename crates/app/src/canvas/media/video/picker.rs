//! 视频截取面板。拖动片段或两端的边界时，播放器显示相应位置的画面

use super::*;
use crate::stages::storyboard::player::{ShotPlayer, render_image};
use crate::ui::popup::BoundsCell;
use std::sync::Arc;

const MIN: f64 = 0.5;
const MAX: f64 = 30.;
const LIMIT: usize = 5;

#[derive(Clone, Copy)]
struct Range {
    start: f64,
    end: f64,
}

#[derive(Clone, Copy)]
enum Drag {
    Time,
    Start(usize),
    End(usize),
    Move(usize, f64),
}

pub(super) struct Picker {
    player: Entity<ShotPlayer>,
    source: Source,
    clips: bool,
    duration: f64,
    segments: Vec<Range>,
    initialized: bool,
    playing: Option<usize>,
    frames: Vec<Arc<RenderImage>>,
    strip: BoundsCell,
    drag: Option<Drag>,
    pub(super) saving: bool,
}

impl EventEmitter<Vec<Extract>> for Picker {}

impl Picker {
    pub(super) fn new(source: Source, image: Option<ImageSource>, ratio: f32, duration: f64, clips: bool, cx: &mut Context<Self>) -> Self {
        let player = cx.new(|cx| ShotPlayer::new(source.clone(), image, ratio, duration, cx));
        cx.observe(&player, |this, _, cx| this.advance(cx)).detach();
        player.update(cx, |p, cx| p.preview_at(0., false, cx));
        let mut this = Self {
            player,
            source,
            clips,
            duration,
            segments: vec![],
            initialized: false,
            playing: None,
            frames: vec![],
            strip: BoundsCell::default(),
            drag: None,
            saving: false,
        };
        if clips {
            this.load_strip(cx);
        }
        this
    }

    fn load_strip(&mut self, cx: &mut Context<Self>) {
        if !self.frames.is_empty() {
            return;
        }
        let source = self.source.clone();
        cx.spawn(async move |this, cx| {
            let frames = shotpoet_player::spawn(move || {
                shotpoet_player::filmstrip(&source, 16, 72).map(|frames| frames.iter().map(render_image).collect::<Vec<_>>())
            })
            .await;
            if let Ok(frames) = frames {
                let _ = this.update(cx, |this, cx| {
                    this.frames = frames;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn advance(&mut self, cx: &mut Context<Self>) {
        let (position, duration, playing) = self.player.read(cx).transport();
        if duration > 0. && (self.duration != duration || !self.initialized) {
            self.initialized = true;
            self.duration = duration;
            self.segments.clear();
            if duration >= MIN {
                self.segments.push(Range { start: 0., end: duration.min(5.) });
            }
        }
        if let Some(index) = self.playing
            && let Some(segment) = self.segments.get(index)
        {
            if position >= segment.end - 0.025 {
                if let Some(next) = self.segments.get(index + 1) {
                    self.playing = Some(index + 1);
                    self.player.update(cx, |player, cx| player.preview_at(next.start, true, cx));
                } else {
                    self.playing = None;
                    self.player.update(cx, |player, cx| player.preview_at(segment.end - 0.001, false, cx));
                }
            } else if !playing {
                self.playing = None;
            }
        }
        if self.clips {
            cx.notify();
        }
    }

    pub(super) fn set_saving(&mut self, saving: bool, cx: &mut Context<Self>) {
        self.saving = saving;
        if saving {
            self.playing = None;
            self.drag = None;
            self.player.update(cx, |player, cx| player.preview_at(player.transport().0, false, cx));
        }
        cx.notify();
    }

    fn at(&self, x: Pixels) -> f64 {
        let bounds = self.strip.get();
        (f64::from(f32::from(x - bounds.left())) / f64::from(f32::from(bounds.size.width).max(1.))).clamp(0., 1.) * self.duration
    }

    fn scrub(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        let mut at = (self.at(x) * 10.).round() / 10.;
        if let Drag::Start(i) | Drag::End(i) | Drag::Move(i, _) = drag {
            let before = if i == 0 { 0. } else { self.segments[i - 1].end };
            let after = self.segments.get(i + 1).map_or(self.duration, |s| s.start);
            let Some(s) = self.segments.get_mut(i) else { return };
            match drag {
                Drag::Start(_) => {
                    s.start = at.max(before.max(s.end - MAX)).min(s.end - MIN);
                    at = s.start;
                }
                Drag::End(_) => {
                    s.end = at.min(after.min(s.start + MAX)).max(s.start + MIN);
                    at = s.end - 0.001;
                }
                Drag::Move(_, offset) => {
                    let length = s.end - s.start;
                    s.start = ((at - offset) * 10.).round() / 10.;
                    s.start = s.start.max(before).min(after - length);
                    s.end = s.start + length;
                    at = s.start;
                }
                _ => {}
            }
        }
        self.playing = None;
        self.player.update(cx, |p, cx| p.preview_at(at.min(self.duration), false, cx));
        cx.notify();
    }

    fn capture_drag(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && moved.read(cx).drag.is_some() {
                        moved.update(cx, |this, cx| this.scrub(event.position.x, cx));
                        cx.stop_propagation();
                    }
                });
                let done = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left && done.read(cx).drag.is_some() {
                        done.update(cx, |this, cx| {
                            this.scrub(event.position.x, cx);
                            this.drag = None;
                        });
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn vacant(&self) -> Option<(usize, Range)> {
        if self.segments.len() >= LIMIT {
            return None;
        }
        let mut start = 0.;
        for (i, end) in self.segments.iter().map(|s| s.start).chain([self.duration]).enumerate() {
            if end - start >= MIN {
                return Some((i, Range { start, end: end.min(start + 5.) }));
            }
            if let Some(item) = self.segments.get(i) {
                start = item.end;
            }
        }
        None
    }

    fn timeline(&self, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let duration = self.duration.max(0.001);
        let ratio = |value: f64| relative((value / duration).clamp(0., 1.) as f32);
        let mut strip = div()
            .id("extract-strip")
            .relative()
            .h(px(70.))
            .w_full()
            .h_flex()
            .items_center()
            .rounded(px(10.))
            .overflow_hidden()
            .bg(p.background)
            .child(self.strip.track())
            .children(
                self.frames
                    .iter()
                    .map(|frame| div().flex_1().min_w_0().h_full().child(img(frame.clone()).size_full().object_fit(ObjectFit::Cover))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    if !this.saving {
                        this.drag = Some(Drag::Time);
                        this.scrub(event.position.x, cx);
                    }
                }),
            );
        for (i, s) in self.segments.iter().enumerate() {
            let mut range = div()
                .id(("extract-range", i))
                .absolute()
                .top_0()
                .left(ratio(s.start))
                .w(ratio(s.end - s.start))
                .h_full()
                .rounded(px(8.))
                .border_2()
                .border_color(p.accent)
                .bg(Hsla::from(p.accent).opacity(0.2))
                .cursor(CursorStyle::OpenHand)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        if !this.saving {
                            this.drag = Some(Drag::Move(i, this.at(event.position.x) - this.segments[i].start));
                            this.scrub(event.position.x, cx);
                        }
                        cx.stop_propagation();
                    }),
                );
            for start in [true, false] {
                range = range.child(
                    div()
                        .id(("extract-handle", i * 2 + usize::from(start)))
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .when(start, |el| el.left_0())
                        .when(!start, |el| el.right_0())
                        .w(px(10.))
                        .rounded(px(4.))
                        .bg(p.accent)
                        .cursor(CursorStyle::ResizeLeftRight)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                if !this.saving {
                                    this.drag = Some(if start { Drag::Start(i) } else { Drag::End(i) });
                                    this.scrub(event.position.x, cx);
                                }
                                cx.stop_propagation();
                            }),
                        ),
                );
            }
            strip = strip.child(range);
        }
        let head = self.player.read(cx).transport().0;
        strip = strip.child(div().absolute().top_0().bottom_0().left(ratio(head)).w(px(2.)).bg(p.on_image));
        let mut actions = div().h_flex().w_full().gap(px(5.)).items_center().flex_wrap();
        for (i, s) in self.segments.iter().enumerate() {
            actions = actions.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(2.))
                    .rounded(px(9.))
                    .pl(px(8.))
                    .bg(p.surface_hover)
                    .child(div().t_caption().child(format!("{} – {}", time(s.start, 1), time(s.end, 1))))
                    .child(tool(("remove-extract", i), "close", "common.delete", false, p).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.saving && i < this.segments.len() {
                            this.playing = None;
                            this.segments.remove(i);
                            cx.notify();
                        }
                    }))),
            );
        }
        if let Some((i, range)) = self.vacant() {
            actions = actions.child(tool("extract-more", "plus", "canvas.extract.clip", false, p).on_click(cx.listener(
                move |this, _, _, cx| {
                    if !this.saving {
                        this.playing = None;
                        this.segments.insert(i, range);
                        this.player.update(cx, |p, cx| p.preview_at(range.start, false, cx));
                        cx.notify();
                    }
                },
            )));
        }
        let hint = if self.duration > 0. && self.duration < MIN { "canvas.extract.tooShort" } else { "canvas.extract.hint" };
        let previewing = self.playing.is_some();
        let disabled = self.segments.is_empty() || self.saving;
        div()
            .v_flex()
            .gap(px(8.))
            .w_full()
            .child(strip)
            .child(actions)
            .child(
                div()
                    .h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .t_caption()
                            .text_color(p.secondary)
                            .child(t_with(hint, &[("count", LIMIT.to_string()), ("min", MIN.to_string()), ("max", MAX.to_string())])),
                    )
                    .child(
                        button::outline("preview-segments", t(if previewing { "canvas.extract.pause" } else { "canvas.extract.play" }))
                            .small()
                            .disabled(disabled)
                            .on_click(cx.listener(|this, _, _, cx| {
                                let Some(first) = this.segments.first() else { return };
                                let play = this.playing.is_none();
                                let start = if play { first.start } else { this.player.read(cx).transport().0 };
                                this.playing = play.then_some(0);
                                this.player.update(cx, |p, cx| p.preview_at(start, play, cx));
                                cx.notify();
                            })),
                    )
                    .child(
                        button::primary(
                            "save-segments",
                            t_with("canvas.extract.save", &[("count", self.segments.len().max(1).to_string())]),
                        )
                        .small()
                        .busy(self.saving)
                        .disabled(disabled)
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(this.segments.iter().map(|s| Extract::Clip(s.start, s.end)).collect::<Vec<_>>())
                        })),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Picker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let mut actions = div().h_flex().items_center().justify_center().gap(px(8.)).flex_wrap();
        for (key, action) in [
            ("detail.frame.current", Extract::Current(0.)),
            ("detail.frame.first", Extract::First),
            ("detail.frame.last", Extract::Last),
            ("canvas.extract.audio", Extract::Audio),
        ] {
            actions =
                actions.child(button::outline(key, t(key)).small().disabled(self.saving).on_click(cx.listener(move |this, _, _, cx| {
                    let current = this.player.read(cx).transport().0;
                    cx.emit(vec![if matches!(action, Extract::Current(_)) { Extract::Current(current) } else { action }]);
                })));
        }
        actions = actions.child(button::outline("extract-clip", t("canvas.extract.clip")).small().disabled(self.saving).on_click(
            cx.listener(|this, _, _, cx| {
                this.clips = !this.clips;
                if this.clips {
                    this.load_strip(cx);
                }
                cx.notify();
            }),
        ));
        div()
            .size_full()
            .v_flex()
            .items_center()
            .gap(px(12.))
            .child(div().w_full().min_h_0().flex_1().child(self.player.clone()))
            .child(
                div()
                    .v_flex()
                    .flex_none()
                    .max_w_full()
                    .p(px(12.))
                    .gap(px(12.))
                    .rounded(px(16.))
                    .bg(p.surface)
                    .when(self.clips, |el| el.w_full().child(self.timeline(cx)))
                    .child(actions),
            )
            .child(self.capture_drag(cx))
    }
}
