//! 在来源视频上选取编辑时段或续写时间点，拖动和键盘共用同一组约束

use super::ranges::{Drag, Strip};
use super::segments::{Limits, Side, Span};
use super::*;
use crate::ui::tooltip;
use crate::ui::wash::Wash as _;

fn clock(seconds: f64) -> String {
    let n = (seconds * 10.).round() as u64;
    format!("{:02}:{:02}.{}", n / 600, n / 10 % 60, n % 10)
}

enum Action {
    Toggle,
    Add(Option<Pixels>),
    Remove(usize),
    Adjust(Drag, f64),
}

impl Drag {
    fn index(self) -> usize {
        match self {
            Self::Point => 0,
            Self::Edge(i, side) => 2 * i + usize::from(matches!(side, Side::End)),
        }
    }

    fn title(self) -> String {
        match self {
            Self::Point => t("canvas.videoEdit.at.title"),
            Self::Edge(i, side) => {
                let key = if matches!(side, Side::End) { "end" } else { "start" };
                t_with(&format!("canvas.videoEdit.segments.{key}"), &[("number", (i + 1).to_string())])
            }
        }
    }
}

impl Canvas {
    fn range_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let draft = &edit.value["draft"];
        let Some(model) = self.video_edit_model(draft) else { return };
        let limits = Limits::of(model);
        let mut spec = draft["videoEdit"].clone();
        let extend = spec["operation"] == "extend";
        let duration = self.media_length(&self.launch_fields(edit)).unwrap_or_default();
        let point = limits.extend(spec["direction"] == "before", duration);
        let mut parts = segments::read(&spec).unwrap_or_default();
        let mut preview = None;
        match action {
            Action::Toggle if extend => {
                if spec["at"].as_f64().is_some_and(|t| t > 0.) {
                    remove(&mut spec, "at");
                } else if let Some(r) = point {
                    let at = segments::tenth((r.start + r.end) / 2.).clamp(r.start, r.end);
                    spec["at"] = json!(at);
                    preview = Some(at);
                }
            }
            Action::Toggle if !array(&spec["segments"]).is_empty() => remove(&mut spec, "segments"),
            Action::Toggle | Action::Add(_) => {
                let Some(view) = self.inspector.ranges.current.as_mut() else { return };
                let x = if let Action::Add(x) = action { x } else { None };
                let Some((i, span)) = limits.vacant(&parts, duration, x.map(|x| view.time_at(x, duration))) else { return };
                parts.insert(i, span);
                spec["segments"] = json!(parts);
                preview = Some(span.start);
                if x.is_some() {
                    let drag = Drag::Edge(i, Side::End);
                    view.drag = Some(drag);
                    view.handles[drag.index()].focus(window, cx);
                }
            }
            Action::Remove(i) => {
                if i >= parts.len() {
                    return;
                }
                parts.remove(i);
                preview = parts.get(i).or_else(|| parts.last()).map(|s| s.start);
                spec["segments"] = json!(parts);
            }
            Action::Adjust(Drag::Point, time) => {
                let Some(r) = point else { return };
                let at = segments::tenth(time).clamp(r.start, r.end);
                spec["at"] = json!(at);
                preview = Some(at);
            }
            Action::Adjust(Drag::Edge(i, side), time) => {
                preview = limits.adjust(&mut parts, duration, i, side, time);
                spec["segments"] = json!(parts);
            }
        }
        self.update_range_spec(spec, window, cx);
        if let Some(at) = preview {
            self.preview_range(at, cx);
        }
        cx.notify();
    }

    fn focus_range(&mut self, drag: Drag, at: f64, moving: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.inspector.ranges.current.as_mut() else { return };
        let Some(handle) = view.handles.get(drag.index()) else { return };
        handle.focus(window, cx);
        view.drag = moving.then_some(drag);
        self.preview_range(at, cx);
        cx.notify();
    }

    fn scrub_range(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.inspector.ranges.current.as_ref() else { return };
        let Some(drag) = view.drag else { return };
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let Some(duration) = self.media_length(&self.launch_fields(edit)) else { return };
        self.range_action(Action::Adjust(drag, view.time_at(x, duration)), window, cx);
    }

    fn capture_ranges(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let entity = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = entity.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && moved.read(cx).inspector.ranges.current.as_ref().is_some_and(|v| v.drag.is_some())
                    {
                        moved.update(cx, |this, cx| {
                            if event.pressed_button == Some(MouseButton::Left) {
                                this.scrub_range(event.position.x, window, cx);
                            } else if let Some(view) = this.inspector.ranges.current.as_mut() {
                                view.drag = None;
                            }
                        });
                        cx.stop_propagation();
                    }
                });
                let done = entity.clone();
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && event.button == MouseButton::Left
                        && done.read(cx).inspector.ranges.current.as_ref().is_some_and(|v| v.drag.is_some())
                    {
                        done.update(cx, |this, _| {
                            if let Some(view) = this.inspector.ranges.current.as_mut() {
                                view.drag = None;
                            }
                        });
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }

    fn range_handle(&self, view: &Strip, drag: Drag, at: f64, duration: f64, unit: f64, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let point = matches!(drag, Drag::Point);
        div()
            .id(("video-range-handle", drag.index()))
            .track_focus(&view.handles[drag.index()])
            .role(Role::Slider)
            .aria_label(drag.title())
            .aria_numeric_value(at)
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(duration)
            .absolute()
            .top_0()
            .bottom_0()
            .when(point, |d| d.left(relative((at / duration).clamp(0., 1.) as f32)).ml(px(-5.)))
            .when(matches!(drag, Drag::Edge(_, Side::Start)), |d| d.left_0())
            .when(matches!(drag, Drag::Edge(_, Side::End)), |d| d.right_0())
            .flex()
            .items_center()
            .justify_center()
            .w(px(if point { 10. } else { 7. }))
            .rounded(px(4.))
            .bg(p.accent)
            .child(div().h(px(14.)).w(px(2.)).rounded_full().bg(p.on_image))
            .focus_visible(|style| style.border_2().border_color(p.on_image))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.focus_range(drag, at, true, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                let step = if event.keystroke.modifiers.shift { unit * 5. } else { unit };
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => at - step,
                    "right" | "up" => at + step,
                    _ => return,
                };
                this.range_action(Action::Adjust(drag, next), window, cx);
                cx.stop_propagation();
            }))
    }

    fn range_strip(&self, view: &Strip, spec: &Value, parts: &[Span], duration: f64, unit: f64, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let point = spec["at"].as_f64().filter(|time| *time > 0.);
        let ratio = |time: f64| relative((time / duration).clamp(0., 1.) as f32);
        let shade = |start, end| div().absolute().top_0().bottom_0().left(ratio(start)).w(ratio(end - start)).bg(p.overlay_image);
        let mut strip = div()
            .id("video-range-strip")
            .cursor_pointer()
            .relative()
            .h(px(54.))
            .w_full()
            .h_flex()
            .items_center()
            .flex_none()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(p.background)
            .child(view.bounds.track())
            .child(self.capture_ranges(cx))
            .children(
                view.frames
                    .iter()
                    .map(|frame| div().flex_1().min_w_0().h_full().child(img(frame.clone()).size_full().object_fit(ObjectFit::Cover))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if point.is_some() {
                        if let Some(view) = this.inspector.ranges.current.as_mut() {
                            view.handles[0].focus(window, cx);
                            view.drag = Some(Drag::Point);
                            this.scrub_range(event.position.x, window, cx);
                        }
                    } else {
                        this.range_action(Action::Add(Some(event.position.x)), window, cx);
                    }
                    cx.stop_propagation();
                }),
            );
        if let Some(at) = point {
            return strip.child(if spec["direction"] == "before" { shade(0., at) } else { shade(at, duration) }).child(self.range_handle(
                view,
                Drag::Point,
                at,
                duration,
                unit,
                cx,
            ));
        }
        let mut previous = 0.;
        for (i, part) in parts.iter().copied().enumerate() {
            if previous < part.start {
                strip = strip.child(shade(previous, part.start));
            }
            previous = part.end;
            strip = strip.child(
                div()
                    .id(("video-range", i))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(ratio(part.start))
                    .w(ratio(part.length()))
                    .rounded(px(4.))
                    .border_2()
                    .border_color(p.accent)
                    .bg(Hsla::from(p.accent).opacity(0.16))
                    .cursor(CursorStyle::OpenHand)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            if let Some(view) = this.inspector.ranges.current.as_ref() {
                                let offset = view.time_at(event.position.x, duration) - part.start;
                                this.focus_range(Drag::Edge(i, Side::Move(offset)), part.start, true, window, cx);
                            }
                            cx.stop_propagation();
                        }),
                    )
                    .child(self.range_handle(view, Drag::Edge(i, Side::Start), part.start, duration, unit, cx))
                    .child(self.range_handle(view, Drag::Edge(i, Side::End), part.end, duration, unit, cx)),
            );
        }
        strip.child(shade(previous, duration))
    }

    fn range_row(&self, i: usize, part: Span, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let time = |side, at| {
            let drag = Drag::Edge(i, side);
            div()
                .id(("video-range-value", drag.index()))
                .px(px(5.))
                .py(px(3.))
                .rounded(px(5.))
                .text_color(p.primary)
                .wash(p.surface_hover)
                .child(clock(at))
                .tooltip(tooltip::text(drag.title()))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.focus_range(drag, at, false, window, cx)))
        };
        div()
            .w_full()
            .h_flex()
            .items_center()
            .gap(px(3.))
            .t_caption()
            .text_color(p.secondary)
            .child(div().w(px(12.)).child((i + 1).to_string()))
            .child(time(Side::Start, part.start))
            .child("–")
            .child(time(Side::End, part.end))
            .child(div().flex_1().min_w_0())
            .child(t_with("composer.seconds", &[("seconds", quote::number(part.length()))]))
            .child(
                div()
                    .id(("video-range-remove", i))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .wash(p.surface_hover)
                    .cursor_pointer()
                    .tooltip(tooltip::text(t_with("canvas.videoEdit.segments.remove", &[("number", (i + 1).to_string())])))
                    .child(icon("close", 14, p.secondary))
                    .on_click(cx.listener(move |this, _, window, cx| this.range_action(Action::Remove(i), window, cx))),
            )
    }

    pub(super) fn range_controls(&self, edit: &Edit, model: &Value, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let spec = &edit.value["draft"]["videoEdit"];
        let extend = spec["operation"] == "extend";
        let title = t(if extend { "canvas.videoEdit.at.title" } else { "canvas.videoEdit.segments.title" });
        let at = spec["at"].as_f64().filter(|t| *t > 0.);
        let selected = if extend { at.is_some() } else { !array(&spec["segments"]).is_empty() };
        let view = self.inspector.ranges.current.as_ref();
        let duration = self.media_length(&self.launch_fields(edit)).unwrap_or_default();
        let limits = Limits::of(model);
        let eligible = if extend {
            limits.extend(spec["direction"] == "before", duration).is_some()
        } else {
            duration <= segments::MAX_DURATION + 0.1 && limits.vacant(&[], duration, None).is_some()
        };
        let enabled = self.can_edit_ranges(edit) && edit.save_error.is_none() && (selected || (view.is_some() && eligible));
        let header = div()
            .id("toggle-video-range")
            .h_flex()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .child(icon(if selected { "checkbox-checked" } else { "checkbox" }, 16, if selected { p.accent } else { p.secondary }))
            .child(div().min_w_0().flex_1().truncate().t_small().text_color(p.primary).child(title.clone()))
            .when(title.chars().count() > 18, |row| row.tooltip(tooltip::text(title)))
            .when(duration > 0., |row| row.child(label(t_with("canvasRanges.source", &[("seconds", quote::number(duration))]), p)))
            .when(!enabled, |row| row.opacity(0.5))
            .when(enabled, |row| {
                row.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.range_action(Action::Toggle, window, cx)))
            });
        let mut block = section().child(header);
        if !selected && !extend && duration > segments::MAX_DURATION + 0.1 {
            return block.child(label(t("canvasRanges.tooLong"), p));
        }
        let Some(view) = view.filter(|_| enabled && selected && duration > 0.) else { return block };
        let Some(parts) = segments::read(spec).filter(|p| p.len() <= segments::LIMIT) else { return block };
        let unit = if extend { 0.1 } else { limits.unit() };
        let preview = div()
            .w_full()
            .h_flex()
            .gap(px(8.))
            .items_center()
            .child(
                div()
                    .w(px(92.))
                    .h(px(54.))
                    .flex_none()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .bg(p.background)
                    .when_some(view.preview.clone(), |d, frame| d.child(img(frame).size_full().object_fit(ObjectFit::Contain))),
            )
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .v_flex()
                    .gap(px(2.))
                    .t_caption()
                    .text_color(p.secondary)
                    .child(div().text_color(p.primary).child(clock(view.preview_time)))
                    .child(if view.busy() {
                        t("canvasRanges.loading")
                    } else if view.unavailable() {
                        t("canvasRanges.unavailable")
                    } else {
                        t_with("canvasRanges.hint", &[("step", quote::number(unit))])
                    }),
            );
        block = block.child(preview).child(self.range_strip(view, spec, &parts, duration, unit, cx));
        if let Some(time) = at {
            let key = if spec["direction"] == "before" { "canvas.videoEdit.at.before" } else { "canvas.videoEdit.at.after" };
            return block.child(label(t_with(key, &[("time", clock(time))]), p));
        }
        let total = parts.iter().map(|s| s.length()).sum();
        block.child(div().v_flex().children(parts.iter().enumerate().map(|(i, part)| self.range_row(i, *part, cx)))).child(
            div()
                .h_flex()
                .items_center()
                .justify_between()
                .child(
                    button::outline("add-video-range", t("canvas.videoEdit.segments.add"))
                        .small()
                        .disabled(limits.vacant(&parts, duration, None).is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.range_action(Action::Add(None), window, cx))),
                )
                .child(label(t_with("canvas.videoEdit.segments.total", &[("seconds", quote::number(total))]), p)),
        )
    }
}
