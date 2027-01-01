//! 图片上的选区与扩图外框，鼠标移出图片后继续接收当前手势

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Dot, Frame, Mode, Repaint};
use crate::canvas::photo::bar::rail_fraction;
use crate::i18n::t_with;
use crate::theme::{Palette, ThemeExt};
use crate::ui::{icon, tooltip};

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
        let room = |side: i8, start: f32, end: f32| match side {
            -1 => end,
            1 => 1. - start,
            _ if locked => 1.,
            _ => end - start,
        };
        let (max_w, max_h) = (room(grip.0, self.x, right), room(grip.1, self.y, bottom));
        let mut w = (self.w + f32::from(grip.0) * dx).max(0.02).min(max_w);
        let mut h = (self.h + f32::from(grip.1) * dy).max(0.02).min(max_h);
        if locked {
            let ratio = self.w / self.h;
            w = match grip {
                (_, 0) => w,
                (0, _) => h * ratio,
                _ => w.max(h * ratio),
            }
            .min(max_w)
            .min(max_h * ratio);
            h = w / ratio;
        }
        // 拖动一边时，另一方向以中线为准
        let place = |side: i8, start: f32, end: f32, span: f32| match side {
            -1 => end - span,
            1 => start,
            _ => ((start + end - span) / 2.).clamp(0., (1. - span).max(0.)),
        };
        Self { x: place(grip.0, self.x, right, w), y: place(grip.1, self.y, bottom, h), w, h }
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

/// 宫格之间的缝
const SEAM: f32 = 4.;

/// 控制柄：裁剪框的角为直角折线，扩图框的角为 12 的方块；边中点为 8 宽的短条
fn handle((gx, gy): Grip, long: f32, crop: bool, p: Palette) -> Vec<Div> {
    let block = |w: f32, h: f32, x: f32, y: f32| {
        div().absolute().left(px(16. + x)).top(px(16. + y)).w(px(w)).h(px(h)).rounded(px(4.)).bg(p.primary)
    };
    let edged = |d: Div| if crop { d } else { d.border_1().border_color(p.surface) };
    match (gx, gy) {
        (0, _) => vec![edged(block(long, 8., -long / 2., -4.))],
        (_, 0) => vec![edged(block(8., long, -4., -long / 2.))],
        _ if crop => {
            let along = |side: i8| if side < 0 { -4. } else { 4. - long };
            vec![block(long, 8., along(gx), -4.), block(8., long, -4., along(gy))]
        }
        _ => vec![edged(block(12., 12., -6., -6.))],
    }
}

/// 用卡面颜色填住圆角以外的四角
pub(super) fn corners(radius: f32, p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let r = px(radius);
            let (left, top) = (bounds.origin.x, bounds.origin.y);
            let (right, bottom) = (left + bounds.size.width, top + bounds.size.height);
            for (corner, next, end) in [
                (point(left, top), point(left + r, top), point(left, top + r)),
                (point(right, top), point(right, top + r), point(right - r, top)),
                (point(right, bottom), point(right - r, bottom), point(right, bottom - r)),
                (point(left, bottom), point(left, bottom - r), point(left + r, bottom)),
            ] {
                let mut path = PathBuilder::fill();
                path.move_to(corner);
                path.line_to(next);
                path.curve_to(end, corner);
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, p.surface);
                }
            }
        },
    )
    .absolute()
    .inset_0()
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
                self.brush = 1. + (rail_fraction(position.x, &self.slider) * 39.).round();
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

    /// 裁剪框与扩图框，八个方向的控制柄都可以拖动
    fn frame_layer(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let Frame { x, y, w, h } = self.frame;
        let crop = self.tool == "crop";
        let bounds = self.bounds.get().size;
        let (width, height) = (w * f32::from(bounds.width), h * f32::from(bounds.height));
        let mut layer = div().absolute().inset_0().child(self.bounds.track());
        if crop {
            for (x, y, w, h) in [(0., 0., 1., y), (0., y + h, 1., 1. - y - h), (0., y, x, h), (x + w, y, 1. - x - w, h)] {
                if w > 0. && h > 0. {
                    layer = layer.child(area(x, y, w, h).bg(p.overlay_image));
                }
            }
        }
        let mut frame = area(x, y, w, h)
            .id("outpaint-frame")
            .occlude()
            .cursor(cursor((0, 0)))
            .on_mouse_down(MouseButton::Left, self.frame_drag((0, 0), cx));
        if crop {
            for n in [1., 2.] {
                frame = frame
                    .child(div().absolute().left(relative(n / 3.)).top_0().h_full().w(px(1.)).bg(p.on_image.opacity(0.72)))
                    .child(div().absolute().top(relative(n / 3.)).left_0().w_full().h(px(1.)).bg(p.on_image.opacity(0.72)));
            }
        }
        frame = frame.child(div().absolute().inset_0().border(px(if crop { 2. } else { 1. })).border_color(p.primary));
        let long = 32_f32.min(width.min(height) * 0.25).max(10.);
        for gy in -1..=1_i8 {
            for gx in -1..=1_i8 {
                if (gx, gy) == (0, 0) {
                    continue;
                }
                let index = ((gy + 1) * 3 + gx + 1) as usize;
                frame = frame.child(
                    div()
                        .id(("outpaint-handle", index))
                        .absolute()
                        .left(relative(f32::from(gx + 1) / 2.))
                        .top(relative(f32::from(gy + 1) / 2.))
                        .ml(px(-16.))
                        .mt(px(-16.))
                        .size(px(32.))
                        .cursor(cursor((gx, gy)))
                        .on_mouse_down(MouseButton::Left, self.frame_drag((gx, gy), cx))
                        .children(handle((gx, gy), long, crop, p)),
                );
            }
        }
        layer.child(frame)
    }

    /// 宫格：每格单独成块，选中的格子描边并打勾，格子之间的缝可以拖动
    fn grid_layer(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut grid = div().absolute().inset_0().child(self.bounds.track());
        let (columns, rows) = (self.grid.columns.len() + 1, self.grid.rows.len() + 1);
        for i in 0..self.grid.total() {
            let Frame { x, y, w, h } = self.grid.cell(i);
            let skipped = self.grid.skipped & (1 << i) != 0;
            let half = |edge: bool| px(if edge { 0. } else { SEAM / 2. });
            let (column, row) = (i % columns, i / columns);
            let cell = area(x, y, w, h)
                .id(("picture-cell", i))
                .occlude()
                .cursor_pointer()
                .pl(half(column == 0))
                .pr(half(column + 1 == columns))
                .pt(half(row == 0))
                .pb(half(row + 1 == rows))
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
                        .relative()
                        .size_full()
                        .child(corners(12., p))
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(12.))
                                .bg(if skipped { p.overlay_image } else { rgba(0x00000029) })
                                .when(!skipped, |d| d.border_2().border_color(p.accent)),
                        )
                        .child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .right(px(8.))
                                .size(px(24.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(skipped, |d| d.border_2().border_color(p.on_image.opacity(0.72)).bg(p.overlay_image))
                                .when(!skipped, |d| d.bg(p.accent).child(icon("check", 16, p.on_image))),
                        ),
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
                    .when(vertical, |d| d.top_0().left(relative(at)).ml(px(-6.)).w(px(12.)).h_full().cursor(CursorStyle::ResizeLeftRight))
                    .when(!vertical, |d| d.left_0().top(relative(at)).mt(px(-6.)).h(px(12.)).w_full().cursor(CursorStyle::ResizeUpDown))
                    .child(div().bg(p.surface).when(vertical, |d| d.h_full().w(px(SEAM))).when(!vertical, |d| d.w_full().h(px(SEAM))))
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
            .rounded(px(12.))
            .occlude()
            .overflow_hidden()
            .cursor(CursorStyle::Crosshair)
            .child(self.bounds.track())
            .when_some(self.image.clone(), |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Fill).opacity(0.56)))
            .when_some(ring, |d, (x, y)| {
                let size = self.brush / 100.;
                let w = size / self.aspect().max(1.);
                let h = size * self.aspect().min(1.);
                d.child(
                    area(x - w / 2., y - h / 2., w, h)
                        .rounded_full()
                        .border_2()
                        .border_color(rgba(0x000000D9))
                        .child(div().absolute().inset(px(-1.)).rounded_full().border_1().border_color(p.on_image)),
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
