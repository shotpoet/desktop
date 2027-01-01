//! 预览定位、画面选区与互不重叠的精确擦除时段

use super::*;

const MIN_SECONDS: f64 = 0.5;
pub(super) const MAX_RANGES: usize = 5;

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Box(f32, f32),
    Time,
    Range { index: usize, edge: i8, offset: f64 },
}

fn xy(cell: &BoundsCell, position: Point<Pixels>) -> (f32, f32) {
    let bounds = cell.get();
    let x = f32::from(position.x - bounds.left()) / f32::from(bounds.size.width).max(1.);
    let y = f32::from(position.y - bounds.top()) / f32::from(bounds.size.height).max(1.);
    (x.clamp(0., 1.), y.clamp(0., 1.))
}

impl EraseDialog {
    pub(super) fn capture(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && moved.read(cx).drag.is_some() {
                        moved.update(cx, |this, cx| this.advance(event.position, event.pressed_button != Some(MouseButton::Left), cx));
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
        .size_0()
    }

    fn advance(&mut self, position: Point<Pixels>, finish: bool, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if finish {
            self.drag = None;
        }
        match drag {
            Drag::Box(x, y) => {
                let (u, v) = xy(&self.picture, position);
                let area = Area { left: x.min(u), top: y.min(v), right: x.max(u), bottom: y.max(v) };
                self.drawing = (!finish).then_some(area);
                if finish && area.right - area.left >= 0.01 && area.bottom - area.top >= 0.01 {
                    self.boxes.push(area);
                }
                cx.notify();
            }
            Drag::Time => {
                let time = f64::from(xy(&self.slider, position).0) * self.duration;
                self.seek((time * 20.).round() / 20., cx);
            }
            Drag::Range { index, edge, offset } => {
                let time = f64::from(xy(&self.strip, position).0) * self.duration;
                let left = if index == 0 { 0. } else { self.ranges[index - 1].end };
                let right = self.ranges.get(index + 1).map_or(self.duration, |next| next.start);
                let range = &mut self.ranges[index];
                if edge < 0 {
                    range.start = time.max(left).min(range.end - MIN_SECONDS);
                } else if edge > 0 {
                    range.end = time.min(right).max(range.start + MIN_SECONDS);
                } else {
                    let length = range.end - range.start;
                    range.start = (time - offset).min(right - length).max(left);
                    range.end = range.start + length;
                }
                let preview = if edge > 0 { range.end } else { range.start };
                self.seek(preview, cx);
            }
        }
    }

    pub(super) fn picture_view(&self, width: f32, height: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let draw = self.mode != Mode::Auto;
        let mut frame = div()
            .id("erase-picture")
            .relative()
            .w(px(width))
            .h(px(height))
            .rounded(px(12.))
            .overflow_hidden()
            .bg(p.surface_hover)
            .child(self.picture.track())
            .when_some(self.image.clone(), |d, image| d.child(img(image).size_full().object_fit(ObjectFit::Fill)));
        if draw {
            if self.boxes.len() < MAX_BOXES && self.image.is_some() {
                frame = frame.cursor(CursorStyle::Crosshair).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _, cx| {
                        let (x, y) = xy(&this.picture, event.position);
                        this.drag = Some(Drag::Box(x, y));
                        cx.stop_propagation();
                    }),
                );
            }
            for (index, area) in self.boxes.iter().chain(&self.drawing).enumerate() {
                frame = frame.child(
                    div()
                        .absolute()
                        .left(relative(area.left))
                        .top(relative(area.top))
                        .w(relative(area.right - area.left))
                        .h(relative(area.bottom - area.top))
                        .border_1()
                        .border_color(p.accent)
                        .bg(Hsla::from(p.accent).opacity(0.25)),
                );
                if index < self.boxes.len() {
                    frame = frame.child(
                        div()
                            .id(("erase-remove", index))
                            .absolute()
                            .left(px((area.right * width - 10.).max(0.).min((width - 20.).max(0.))))
                            .top(px((area.top * height - 10.).max(0.).min((height - 20.).max(0.))))
                            .size(px(20.))
                            .rounded(px(6.))
                            .bg(p.accent)
                            .border_1()
                            .border_color(p.on_image)
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .child(icon("close", 12, p.on_image))
                            .tip(t_with("common.erase.remove", &[("number", (index + 1).to_string())]))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.boxes.remove(index);
                                cx.notify();
                            })),
                    );
                }
            }
        }
        frame.into_any_element()
    }

    pub(super) fn time_slider(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let percent = (self.time / self.duration.max(0.001)) as f32;
        div()
            .mt_3()
            .h_flex()
            .items_center()
            .gap_3()
            .t_caption()
            .text_color(p.secondary)
            .child(
                div()
                    .id("erase-time")
                    .relative()
                    .h(px(20.))
                    .flex_1()
                    .cursor_ew_resize()
                    .tip(t("common.erase.time"))
                    .child(self.slider.track())
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .w_full()
                            .h(px(4.))
                            .bg(p.border)
                            .rounded_full()
                            .child(div().w(relative(percent)).h_full().bg(p.accent).rounded_full()),
                    )
                    .child(div().absolute().top(px(3.)).left(relative(percent)).ml(px(-7.)).size(px(14.)).bg(p.accent).rounded_full())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            this.drag = Some(Drag::Time);
                            this.advance(event.position, false, cx);
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(format!("{} / {}", format_time(self.time, true), format_time(self.duration, true)))
            .into_any_element()
    }

    fn vacant(&self) -> Option<(usize, Interval)> {
        if self.ranges.len() >= MAX_RANGES {
            return None;
        }
        let length = if self.ranges.is_empty() { (self.duration / 3.).max(MIN_SECONDS) } else { MIN_SECONDS };
        let mut left = 0.;
        let mut available = None;
        for index in 0..=self.ranges.len() {
            let right = self.ranges.get(index).map_or(self.duration, |next| next.start);
            if right - left >= length {
                let start = self.time.clamp(left, right - length);
                let candidate = (index, Interval { start, end: start + length });
                if (left..=right).contains(&self.time) {
                    return Some(candidate);
                }
                available.get_or_insert(candidate);
            }
            if let Some(previous) = self.ranges.get(index) {
                left = previous.end;
            }
        }
        available
    }

    pub(super) fn ranges_view(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let entity = cx.entity();
        let enabled = !self.ranges.is_empty();
        let mut body = div().mt_3().v_flex().gap_2().child(
            div().h_flex().items_center().justify_between().t_body().child(t("common.erase.ranges")).child(switch(
                "erase-time-restricted",
                p,
                enabled,
                move |_, cx| {
                    entity.update(cx, |this, cx| {
                        if enabled {
                            this.ranges.clear();
                        } else if let Some((_, range)) = this.vacant() {
                            this.ranges.push(range);
                        }
                        cx.notify();
                    })
                },
            )),
        );
        if enabled {
            let mut strip = div().relative().h(px(32.)).w_full().bg(p.surface_hover).rounded(px(8.)).child(self.strip.track());
            let mut list = div().h_flex().flex_wrap().gap_2().items_center().t_caption();
            for (index, range) in self.ranges.iter().enumerate() {
                let left = (range.start / self.duration) as f32;
                let width = ((range.end - range.start) / self.duration) as f32;
                let drag = |edge| {
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        let time = f64::from(xy(&this.strip, event.position).0) * this.duration;
                        this.drag = Some(Drag::Range { index, edge, offset: time - this.ranges[index].start });
                        cx.stop_propagation();
                    })
                };
                strip = strip.child(
                    div()
                        .id(("erase-span", index))
                        .absolute()
                        .left(relative(left))
                        .w(relative(width))
                        .h_full()
                        .bg(Hsla::from(p.accent).opacity(0.25))
                        .border_1()
                        .border_color(p.accent)
                        .rounded(px(4.))
                        .cursor_move()
                        .on_mouse_down(MouseButton::Left, drag(0))
                        .children([-1, 1].map(|edge| {
                            let hint = if edge < 0 { "canvas.videoEdit.segments.start" } else { "canvas.videoEdit.segments.end" };
                            div()
                                .id((if edge < 0 { "erase-start" } else { "erase-end" }, index))
                                .absolute()
                                .when(edge < 0, |grip| grip.left(px(-4.)))
                                .when(edge > 0, |grip| grip.right(px(-4.)))
                                .h_full()
                                .w(px(8.))
                                .rounded(px(3.))
                                .bg(p.accent)
                                .cursor_ew_resize()
                                .tip(t_with(hint, &[("number", (index + 1).to_string())]))
                                .on_mouse_down(MouseButton::Left, drag(edge))
                        })),
                );
                let start = range.start;
                list = list.child(
                    div()
                        .id(("erase-times", index))
                        .h_flex()
                        .items_center()
                        .gap_1()
                        .cursor_pointer()
                        .rounded(px(8.))
                        .bg(p.surface_hover)
                        .px_2()
                        .py_1()
                        .child(format!("{} – {}", format_time(range.start, true), format_time(range.end, true)))
                        .on_click(cx.listener(move |this, _, _, cx| this.seek(start, cx)))
                        .child(
                            div()
                                .id(("erase-remove-span", index))
                                .cursor_pointer()
                                .child(icon("close", 12, p.secondary))
                                .tip(t_with("canvas.videoEdit.segments.remove", &[("number", (index + 1).to_string())]))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.ranges.remove(index);
                                    cx.stop_propagation();
                                    cx.notify();
                                })),
                        ),
                );
            }
            if let Some((index, range)) = self.vacant() {
                list = list.child(
                    div()
                        .id("erase-add-span")
                        .h_flex()
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .text_color(p.accent)
                        .child(icon("plus", 12, p.accent))
                        .child(t("canvas.videoEdit.segments.add"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ranges.insert(index, range);
                            this.seek(range.start, cx);
                        })),
                );
            }
            body = body.child(strip).child(list);
        }
        body.into_any_element()
    }
}
