//! 图片上的选区与扩图外框，鼠标移出图片后继续接收当前手势

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Dot, Frame, Mode, Repaint};
use crate::theme::ThemeExt;

type Grip = (i8, i8);

pub(super) enum Drag {
    Draw(Vec<Dot>),
    Size,
    Frame { grip: Grip, start: Point<Pixels>, size: Size<Pixels>, frame: Frame },
}

impl Frame {
    fn dragged(self, grip: Grip, dx: f32, dy: f32) -> Self {
        if grip == (0, 0) {
            return Self { x: (self.x + dx).clamp(1. - self.w, 0.), y: (self.y + dy).clamp(1. - self.h, 0.), ..self };
        }
        let axis = |start: f32, length: f32, side: i8, delta: f32| {
            let end = start + length;
            if side < 0 {
                let next = (start + delta).max(end - 3.).min(0.);
                (next, end - next)
            } else if side > 0 {
                (start, (end + delta).min(start + 3.).max(1.) - start)
            } else {
                (start, length)
            }
        };
        let (x, w) = axis(self.x, self.w, grip.0, dx);
        let (y, h) = axis(self.y, self.h, grip.1, dy);
        Self { x, y, w, h }
    }
}

fn cursor(grip: Grip) -> CursorStyle {
    match grip {
        (0, 0) => CursorStyle::OpenHand,
        (0, _) => CursorStyle::ResizeUpDown,
        (_, 0) => CursorStyle::ResizeLeftRight,
        (x, y) if x == y => CursorStyle::ResizeUpLeftDownRight,
        _ => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn area(x: f32, y: f32, w: f32, h: f32) -> Div {
    div().absolute().left(relative(x)).top(relative(y)).w(relative(w)).h(relative(h))
}

impl Repaint {
    fn locate(&self, position: Point<Pixels>) -> Dot {
        let b = self.bounds.get();
        let x = (position.x - b.origin.x) / b.size.width.max(px(1.));
        let y = (position.y - b.origin.y) / b.size.height.max(px(1.));
        if self.mode.freehand() { (x, y) } else { (x.clamp(0., 1.), y.clamp(0., 1.)) }
    }

    fn spot_at(&mut self, position: Point<Pixels>) {
        self.spot = (self.mode.freehand() && self.bounds.get().contains(&position)).then(|| self.locate(position));
    }

    pub(super) fn begin(&mut self, drag: Drag, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.busy {
            return;
        }
        if matches!(drag, Drag::Size) {
            self.slider_focus.focus(window, cx);
        } else {
            self.focus.focus(window, cx);
        }
        self.drag = Some(drag);
        self.advance(event.position, false, cx);
    }

    fn advance(&mut self, position: Point<Pixels>, finish: bool, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else {
            return;
        };
        match &mut drag {
            Drag::Size => {
                let rail = self.slider.get();
                let fraction = (position.x - rail.origin.x - px(24.)) / (rail.size.width - px(32.)).max(px(1.));
                self.brush = 1. + (fraction.clamp(0., 1.) * 39.).round();
            }
            Drag::Frame { grip, start, size, frame } => {
                let dx = (position.x - start.x) / size.width.max(px(1.));
                let dy = (position.y - start.y) / size.height.max(px(1.));
                self.frame = frame.dragged(*grip, dx, dy);
                if *grip != (0, 0) && (dx != 0. || dy != 0.) {
                    self.ratio = "free";
                }
            }
            Drag::Draw(points) => {
                let point = self.locate(position);
                self.spot_at(position);
                if points.last() != Some(&point) {
                    if self.mode == Mode::Rect {
                        points.truncate(1);
                    }
                    points.push(point);
                }
                let step = self.mode.step(self.brush, points);
                if finish && let Some(step) = step {
                    self.push(step, cx);
                    return;
                }
                self.render_mask(step.as_ref());
            }
        }
        if !finish {
            self.drag = Some(drag);
        }
        cx.notify();
    }

    fn frame_drag(&self, grip: Grip, cx: &Context<Self>) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            let drag = Drag::Frame { grip, start: event.position, size: this.bounds.get().size, frame: this.frame };
            this.begin(drag, event, window, cx);
        })
    }

    fn frame_layer(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let (x, y, w, h) = self.frame();
        let mut layer = div().absolute().inset_0().child(self.bounds.track());
        for (x, y, w, h) in [(x, y, w, -y), (x, 1., w, y + h - 1.), (x, 0., -x, 1.), (1., 0., x + w - 1., 1.)] {
            if w > 0. && h > 0. {
                layer = layer.child(area(x, y, w, h).bg(p.accent.opacity(0.16)));
            }
        }
        let mut frame = area(x, y, w, h)
            .id("outpaint-frame")
            .occlude()
            .cursor(cursor((0, 0)))
            .on_mouse_down(MouseButton::Left, self.frame_drag((0, 0), cx))
            .child(div().absolute().inset_0().border(px(1.5)).border_dashed().border_color(p.accent));
        for gy in -1..=1 {
            for gx in -1..=1 {
                let grip = (gx, gy);
                if grip == (0, 0) {
                    continue;
                }
                let index = ((gy + 1) * 3 + gx + 1) as usize;
                frame = frame.child(
                    div()
                        .id(("outpaint-handle", index))
                        .absolute()
                        .left(relative(f32::from(gx + 1) / 2.))
                        .top(relative(f32::from(gy + 1) / 2.))
                        .ml(px(-14.))
                        .mt(px(-14.))
                        .size(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor(cursor(grip))
                        .on_mouse_down(MouseButton::Left, self.frame_drag(grip, cx))
                        .child(div().size(px(12.)).rounded_full().bg(p.on_image).border_1().border_color(p.overlay_image)),
                );
            }
        }
        layer.child(frame)
    }

    fn mask_layer(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let ring = self.spot.filter(|_| self.mode.freehand() && !self.busy);
        div()
            .id("repaint-mask")
            .absolute()
            .inset_0()
            .rounded(px(16.))
            .occlude()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .child(self.bounds.track())
            .when_some(self.image.clone(), |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Fill).opacity(0.6)))
            .when_some(ring, |d, (x, y)| {
                let size = self.brush / 100.;
                let w = size / self.aspect().max(1.);
                let h = size * self.aspect().min(1.);
                d.child(
                    area(x - w / 2., y - h / 2., w, h)
                        .rounded_full()
                        .border_1()
                        .border_color(p.overlay_image)
                        .child(div().size_full().rounded_full().border(px(1.5)).border_color(p.on_image)),
                )
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.begin(Drag::Draw(Vec::new()), event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.drag.is_none() && this.mode.freehand() && !this.busy {
                    this.spot_at(event.position);
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over && this.spot.take().is_some() {
                    cx.notify();
                }
            }))
    }

    pub(in crate::canvas) fn layer(&self, cx: &Context<Self>) -> AnyElement {
        let layer = if self.tool == "outpaint" { self.frame_layer(cx).into_any_element() } else { self.mask_layer(cx).into_any_element() };
        let entity = cx.entity();
        div()
            .absolute()
            .inset_0()
            .child(layer)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let moved = entity.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && moved.read(cx).drag.is_some() {
                                moved.update(cx, |this, cx| {
                                    if event.pressed_button == Some(MouseButton::Left) {
                                        this.advance(event.position, false, cx);
                                    } else {
                                        this.drag = None;
                                        this.render_mask(None);
                                        cx.notify();
                                    }
                                });
                                cx.stop_propagation();
                            }
                        });
                        let released = entity.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && event.button == MouseButton::Left && released.read(cx).drag.is_some() {
                                released.update(cx, |this, cx| this.advance(event.position, true, cx));
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .size_0(),
            )
            .into_any_element()
    }
}
