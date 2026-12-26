//! 图片上的选区与扩图外框，鼠标移出图片后继续接收当前手势

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Dot, Frame, Mode, Repaint};
use crate::i18n::t_with;
use crate::theme::{ThemeExt, Typography};
use crate::ui::tooltip;

type Grip = (i8, i8);

pub(super) enum Drag {
    Draw(Vec<Dot>),
    Size,
    Line { vertical: bool, index: usize, offset: f32 },
    Frame { grip: Grip, start: Point<Pixels>, size: Size<Pixels>, frame: Frame },
}

impl Frame {
    fn crop_drag(self, grip: Grip, dx: f32, dy: f32, locked: bool) -> Self {
        if grip == (0, 0) {
            return Self { x: (self.x + dx).clamp(0., (1. - self.w).max(0.)), y: (self.y + dy).clamp(0., (1. - self.h).max(0.)), ..self };
        }
        let (right, bottom) = (self.x + self.w, self.y + self.h);
        let max_w = if grip.0 < 0 { right } else { 1. - self.x };
        let max_h = if grip.1 < 0 { bottom } else { 1. - self.y };
        let mut w = (self.w + f32::from(grip.0) * dx).max(0.02).min(max_w);
        let mut h = (self.h + f32::from(grip.1) * dy).max(0.02).min(max_h);
        if locked {
            let ratio = self.w / self.h;
            w = w.max(h * ratio).min(max_w).min(max_h * ratio);
            h = w / ratio;
        }
        Self { x: if grip.0 < 0 { right - w } else { self.x }, y: if grip.1 < 0 { bottom - h } else { self.y }, w, h }
    }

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
            Drag::Line { vertical, index, offset } => {
                let (x, y) = self.locate(position);
                self.grid.set_line(*vertical, *index, (if *vertical { x } else { y }) - *offset);
            }
            Drag::Size => {
                let rail = self.slider.get();
                let fraction = (position.x - rail.origin.x - px(24.)) / (rail.size.width - px(32.)).max(px(1.));
                self.brush = 1. + (fraction.clamp(0., 1.) * 39.).round();
            }
            Drag::Frame { grip, start, size, frame } => {
                let dx = (position.x - start.x) / size.width.max(px(1.));
                let dy = (position.y - start.y) / size.height.max(px(1.));
                if self.tool == "crop" {
                    self.frame = frame.crop_drag(*grip, dx, dy, self.ratio != "free");
                } else {
                    self.frame = frame.dragged(*grip, dx, dy);
                    if *grip != (0, 0) && (dx != 0. || dy != 0.) {
                        self.ratio = "free";
                    }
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
        let Frame { x, y, w, h } = self.frame;
        let crop = self.tool == "crop";
        let mut layer = div().absolute().inset_0().child(self.bounds.track());
        let areas = if crop {
            [(0., 0., 1., y), (0., y + h, 1., 1. - y - h), (0., y, x, h), (x + w, y, 1. - x - w, h)]
        } else {
            [(x, y, w, -y), (x, 1., w, y + h - 1.), (x, 0., -x, 1.), (1., 0., x + w - 1., 1.)]
        };
        for (x, y, w, h) in areas {
            if w > 0. && h > 0. {
                layer = layer.child(area(x, y, w, h).bg(if crop { p.overlay_image } else { p.accent.opacity(0.16) }));
            }
        }
        let mut frame = area(x, y, w, h)
            .id("outpaint-frame")
            .occlude()
            .cursor(cursor((0, 0)))
            .on_mouse_down(MouseButton::Left, self.frame_drag((0, 0), cx))
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .border(px(1.5))
                    .when(crop, |d| d.border_color(p.on_image))
                    .when(!crop, |d| d.border_dashed().border_color(p.accent)),
            );
        if crop {
            for n in [1., 2.] {
                frame = frame
                    .child(div().absolute().left(relative(n / 3.)).top_0().h_full().w(px(1.)).bg(p.on_image.opacity(0.5)))
                    .child(div().absolute().top(relative(n / 3.)).left_0().w_full().h(px(1.)).bg(p.on_image.opacity(0.5)));
            }
        }
        for gy in -1..=1 {
            for gx in -1..=1 {
                let grip = (gx, gy);
                if grip == (0, 0) || (crop && self.ratio != "free" && (gx == 0 || gy == 0)) {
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

    fn grid_layer(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut grid = div().absolute().inset_0().rounded(px(16.)).overflow_hidden().child(self.bounds.track());
        for i in 0..self.grid.total() {
            let Frame { x, y, w, h } = self.grid.cell(i);
            let skipped = self.grid.skipped & (1 << i) != 0;
            let cell = area(x, y, w, h)
                .id(("picture-cell", i))
                .occlude()
                .cursor_pointer()
                .when(skipped, |d| d.bg(p.overlay_image))
                .tooltip(tooltip::text(t_with("canvas.picture.cell", &[("number", (i + 1).to_string())])))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if !this.busy {
                        this.grid.skipped ^= 1 << i;
                        this.grid.edited = true;
                        cx.notify();
                    }
                }))
                .child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .left(px(6.))
                        .rounded(px(6.))
                        .py(px(3.))
                        .px(px(6.))
                        .t_caption()
                        .text_color(p.on_image)
                        .bg(if skipped { p.overlay_image } else { p.accent })
                        .child((i + 1).to_string()),
                );
            grid = grid.child(cell);
        }
        for (vertical, lines) in [(true, &self.grid.columns), (false, &self.grid.rows)] {
            for (i, &at) in lines.iter().enumerate() {
                let line = div()
                    .id(("picture-line", i * 2 + usize::from(vertical)))
                    .absolute()
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(vertical, |d| d.top_0().left(relative(at)).ml(px(-8.)).w(px(16.)).h_full().cursor(CursorStyle::ResizeLeftRight))
                    .when(!vertical, |d| d.left_0().top(relative(at)).mt(px(-8.)).h(px(16.)).w_full().cursor(CursorStyle::ResizeUpDown))
                    .child(
                        div()
                            .bg(p.on_image)
                            .shadow(p.tile())
                            .when(vertical, |d| d.h_full().w(px(2.)))
                            .when(!vertical, |d| d.w_full().h(px(2.))),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                            let (x, y) = this.locate(e.position);
                            this.begin(Drag::Line { vertical, index: i, offset: (if vertical { x } else { y }) - at }, e, window, cx);
                        }),
                    );
                grid = grid.child(line);
            }
        }
        grid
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
        let layer = match self.tool.as_str() {
            "outpaint" | "crop" => self.frame_layer(cx).into_any_element(),
            "split" => self.grid_layer(cx).into_any_element(),
            _ => self.mask_layer(cx).into_any_element(),
        };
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
