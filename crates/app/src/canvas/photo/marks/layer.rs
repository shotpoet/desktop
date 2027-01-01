//! 选区坐标按原图归一化。只在抬起指针时提交拖动，一次移动或缩放对应一步撤销

use super::*;
use crate::ui::motion::{cubic_out, element_tween};

pub(super) struct Overlay(WeakEntity<Marks>);

impl Render for Overlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.0.update(cx, |s, cx| s.layer(window, cx)).unwrap_or_else(|_| div())
    }
}

#[derive(Clone, Copy)]
pub(super) enum Gesture {
    Draw(XY),
    Change(Mark, XY, (i8, i8)),
    Seek(video::Handle),
}

/// 画笔的笔迹
fn stroke(trail: Vec<XY>, p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let at = |(x, y): XY| bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
            let mut path = PathBuilder::stroke(px(4.));
            for (i, position) in trail.iter().enumerate() {
                if i == 0 { path.move_to(at(*position)) } else { path.line_to(at(*position)) }
            }
            if let Ok(path) = path.build() {
                window.paint_path(path, p.on_image);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn rect(start: XY, end: XY) -> Region {
    Region { x: start.0.min(end.0), y: start.1.min(end.1), width: (start.0 - end.0).abs(), height: (start.1 - end.1).abs() }
}

impl Region {
    fn point((x, y): XY, aspect: f32) -> Self {
        let width = 0.18 / aspect.max(1.);
        let height = 0.18 * aspect.min(1.);
        Self { x: (x - width / 2.).clamp(0., 1. - width), y: (y - height / 2.).clamp(0., 1. - height), width, height }
    }

    fn adjusted(self, (dx, dy): XY, (gx, gy): (i8, i8)) -> Self {
        let axis = |start: f32, length: f32, delta: f32, grip: i8| match grip {
            -1 => {
                let at = (start + delta).clamp(0., (start + length - 0.01).max(0.));
                (at, start + length - at)
            }
            1 => (start, (length + delta).clamp(0.01_f32.min(1. - start), 1. - start)),
            _ => ((start + delta).clamp(0., (1. - length).max(0.)), length),
        };
        let (x, width) = axis(self.x, self.width, dx, gx);
        let (y, height) = axis(self.y, self.height, dy, gy);
        Self { x, y, width, height }
    }

    /// 扩大到包含指定位置
    fn including(self, (x, y): XY) -> Self {
        let (left, top) = (self.x.min(x), self.y.min(y));
        let (right, bottom) = ((self.x + self.width).max(x), (self.y + self.height).max(y));
        Self { x: left, y: top, width: right - left, height: bottom - top }
    }

    fn area(self) -> Div {
        div().absolute().left(relative(self.x)).top(relative(self.y)).w(relative(self.width)).h(relative(self.height))
    }
}

impl Marks {
    pub(in crate::canvas::photo) fn overlay(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let owner = cx.entity();
        self.overlay
            .get_or_insert_with(|| {
                cx.new(|cx| {
                    cx.observe(&owner, |_, _, cx| cx.notify()).detach();
                    Overlay(owner.downgrade())
                })
            })
            .clone()
            .into_any_element()
    }

    fn locate(&self, position: Point<Pixels>) -> XY {
        let b = self.bounds.get();
        (
            ((position.x - b.origin.x) / b.size.width.max(px(1.))).clamp(0., 1.),
            ((position.y - b.origin.y) / b.size.height.max(px(1.))).clamp(0., 1.),
        )
    }

    pub(super) fn visible(&self) -> impl Iterator<Item = &Mark> {
        self.items.iter().filter(|m| self.video.as_ref().is_none_or(|v| !v.playing && m.frame == Some(v.cursor)))
    }

    pub(super) fn aspect(&self) -> f32 {
        self.size.0.max(1.) / self.size.1.max(1.)
    }

    fn begin(&mut self, change: Option<(Mark, (i8, i8))>, e: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if self.busy || !self.ready || self.prompt.read(cx).is_composing() {
            return;
        }
        self.focus.focus(window, cx);
        if self.video.as_ref().is_some_and(|v| v.playing) {
            self.pause(cx);
            return;
        }
        if change.is_none() && self.items.len() >= 10 {
            self.error = Some(t("canvasMarks.limit"));
            cx.notify();
            return;
        }
        let start = self.locate(e.position);
        if change.is_none_or(|(mark, _)| self.chosen != Some(mark.id)) {
            self.release();
        }
        self.trail.clear();
        self.drag = Some(change.map_or(Gesture::Draw(start), |(m, grip)| Gesture::Change(m, start, grip)));
        self.pending = None;
        cx.notify();
    }

    fn advance(&mut self, position: Point<Pixels>, finish: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if finish {
            self.drag = None;
        }
        if let Gesture::Seek(handle) = drag {
            self.scrub(position.x, handle, cx);
            return;
        }
        let at = self.locate(position);
        let size = self.bounds.get().size;
        let distance = |x: f32, y: f32| (x.abs() * f32::from(size.width), y.abs() * f32::from(size.height));
        let mark = match drag {
            Gesture::Draw(start) => {
                let brush = self.pick == Pick::Brush;
                if brush {
                    self.trail.push(at);
                }
                let r = if brush { self.trail.iter().fold(rect(start, at), |r, p| r.including(*p)) } else { rect(start, at) };
                let (w, h) = distance(r.width, r.height);
                let point = w <= 4. || h <= 4.;
                Mark {
                    id: if self.items.is_empty() { 1 } else { self.last + 1 },
                    point,
                    region: if point { Region::point(start, self.aspect()) } else { r },
                    frame: self.video.as_ref().map(|v| v.cursor),
                }
            }
            Gesture::Change(mut item, start, grip) => {
                let diff = (at.0 - start.0, at.1 - start.1);
                let (w, h) = distance(diff.0, diff.1);
                if finish && w < 2. && h < 2. {
                    self.pending = None;
                    self.chosen = Some(item.id);
                    cx.notify();
                    return;
                }
                item.region = item.region.adjusted(diff, grip);
                if self.moving && grip == (0, 0) {
                    let from = item.id;
                    item.id = self.last.max(from) + 1;
                    if finish {
                        self.pending = None;
                        self.place(from, item, window, cx);
                        return;
                    }
                }
                item
            }
            Gesture::Seek(_) => return,
        };
        if !finish {
            self.pending = Some(mark);
            cx.notify();
            return;
        }
        self.pending = None;
        self.trail.clear();
        self.chosen = Some(mark.id);
        self.remember();
        let mut next = self.items.clone();
        if let Some(old) = next.iter_mut().find(|m| m.id == mark.id) {
            *old = mark;
        } else {
            self.last = mark.id;
            next.push(mark);
        }
        self.apply(next, window, cx);
    }

    fn draw_mark(&self, mark: Mark, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let r = mark.region;
        let marker = div()
            .size(px(22.))
            .rounded_full()
            .bg(p.accent)
            .border_1()
            .border_color(p.on_image)
            .text_color(p.on_image)
            .flex()
            .items_center()
            .justify_center()
            .t_small()
            .child(mark.id.to_string());
        let hit = if mark.point {
            div().absolute().left(relative(r.x + r.width / 2.)).top(relative(r.y + r.height / 2.)).mt(px(-11.)).ml(px(-11.)).child(marker)
        } else {
            let mut area =
                r.area().border_1().border_color(p.on_image).bg(p.on_image.opacity(0.15)).child(marker.absolute().left(px(6.)).top(px(6.)));
            for (i, (x, y)) in [(-1, -1), (1, -1), (1, 1), (-1, 1)].into_iter().enumerate() {
                area = area.child(
                    div()
                        .id(("mark-grip", mark.id as usize * 4 + i))
                        .absolute()
                        .left(relative(if x < 0 { 0. } else { 1. }))
                        .top(relative(if y < 0 { 0. } else { 1. }))
                        .mt(px(-8.))
                        .ml(px(-8.))
                        .size(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(8.)).bg(rgb(0xB6B0A7)).border_1().border_color(p.on_image))
                        .cursor(if x == y { CursorStyle::ResizeUpLeftDownRight } else { CursorStyle::ResizeUpRightDownLeft })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, e, window, cx| this.begin(Some((mark, (x, y))), e, window, cx)),
                        ),
                );
            }
            area
        };
        hit.id(("mark-area", mark.id as usize))
            .cursor(CursorStyle::OpenHand)
            .on_mouse_down(MouseButton::Left, cx.listener(move |s, e, window, cx| s.begin(Some((mark, (0, 0))), e, window, cx)))
            .into_any_element()
    }

    fn layer(&self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.theme();
        let empty = self.ready && self.video.is_none() && self.items.is_empty() && self.pending.is_none();
        let dim = element_tween(window, cx, "marks-dim", if empty && !self.hovered { 1. } else { 0. }, 320, cubic_out);
        let tools = self.tools(window, cx);
        let owner = cx.entity();
        let trail = (self.pick == Pick::Brush && self.drag.is_some()).then(|| self.trail.clone());
        let frame = self.video.as_ref().and_then(|v| v.picture(cx));
        let active = self.pending.map(|m| m.id);
        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("mark-layer")
                    .absolute()
                    .inset_0()
                    .rounded(px(12.))
                    .overflow_hidden()
                    .occlude()
                    .cursor(CursorStyle::Crosshair)
                    .child(self.bounds.track())
                    .when_some(frame, |d, f| d.child(img(f).size_full().object_fit(ObjectFit::Fill)))
                    .children(self.visible().filter(|m| Some(m.id) != active).copied().chain(self.pending).map(|m| self.draw_mark(m, cx)))
                    .children(trail.map(|trail| stroke(trail, p)))
                    .when(dim > 0., |d| {
                        d.child(
                            div()
                                .absolute()
                                .inset_0()
                                .rounded(px(12.))
                                .bg(rgba(0x0000007A))
                                .opacity(dim)
                                .flex()
                                .items_center()
                                .justify_center()
                                .t_heading()
                                .font_weight(FontWeight::NORMAL)
                                .text_color(p.on_image)
                                .child(t("desktop.canvas.photo.markHint")),
                        )
                    })
                    .on_hover(cx.listener(|s, over: &bool, _, cx| {
                        s.hovered = *over;
                        cx.notify();
                    }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|s, e, w, cx| s.begin(None, e, w, cx))),
            )
            .children(tools)
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        let moved = owner.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && moved.read(cx).drag.is_some() {
                                moved.update(cx, |s, cx| {
                                    if event.pressed_button == Some(MouseButton::Left) {
                                        s.advance(event.position, false, window, cx)
                                    } else {
                                        s.pending = None;
                                        s.drag = None;
                                        cx.notify()
                                    }
                                });
                                cx.stop_propagation();
                            }
                        });
                        let done = owner.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture && event.button == MouseButton::Left && done.read(cx).drag.is_some() {
                                done.update(cx, |s, cx| s.advance(event.position, true, window, cx));
                                cx.stop_propagation();
                            }
                        })
                    },
                )
                .absolute()
                .inset_0(),
            )
    }
}
