//! 视频物体擦除。点位以原片首帧为准，坐标按画面宽高归一化

use super::ranges::Movie;
use super::*;
use crate::ui::{segmented::segmented, tooltip};
use std::rc::Rc;

const LIMIT: usize = 10;

struct Target {
    editor: EntityId,
    movie: Movie,
    spec: Value,
}

enum Action {
    Add(Point<Pixels>),
    Remove(usize),
    Clear,
    Keep(bool),
    Retry,
}

fn coordinate(offset: Pixels, size: Pixels) -> f64 {
    let ratio = f64::from(f32::from(offset)) / f64::from(f32::from(size).max(1.));
    (ratio.clamp(0., 1.) * 10_000.).round() / 10_000.
}

impl Canvas {
    fn object_action(&mut self, target: &Target, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if !self.can_edit_ranges(edit)
            || self.denied
            || self.closing
            || self.failed
            || edit.save_error.is_some()
            || edit.editor.entity_id() != target.editor
            || edit.value["draft"]["videoEdit"] != target.spec
            || self.movie(&self.launch_fields(edit)).as_ref() != Some(&target.movie)
            || !self.node(&edit.key).is_some_and(|node| edit.matches(node))
        {
            return;
        }
        let Some(view) = self.inspector.ranges.current.as_mut().filter(|v| v.editor == target.editor && v.movie == target.movie) else {
            return;
        };
        let mut spec = target.spec.clone();
        let mut points = array(&spec["points"]).to_vec();
        match action {
            Action::Retry => {
                self.inspector.ranges.current = None;
                cx.notify();
                return;
            }
            Action::Keep(keep) => {
                view.keep = keep;
                cx.notify();
                return;
            }
            Action::Add(position) => {
                let rect = view.bounds.get();
                if points.len() >= LIMIT || view.preview.is_none() || !rect.contains(&position) {
                    return;
                }
                let x = coordinate(position.x - rect.left(), rect.size.width);
                let y = coordinate(position.y - rect.top(), rect.size.height);
                let mut point = json!({"x":x,"y":y});
                if view.keep {
                    point["keep"] = json!(true);
                }
                points.push(point);
            }
            Action::Remove(index) => {
                if index >= points.len() {
                    return;
                }
                points.remove(index);
            }
            Action::Clear => points.clear(),
        }
        if points.is_empty() {
            remove(&mut spec, "points");
        } else {
            spec["points"] = Value::Array(points);
        }
        self.focus.focus(window, cx);
        self.update_range_spec(spec, window, cx);
    }

    pub(super) fn object_controls(&self, edit: &Edit, cx: &Context<Self>) -> Option<Div> {
        let view = self.inspector.ranges.current.as_ref()?;
        if view.editor != edit.editor.entity_id() || !self.can_edit_ranges(edit) || edit.save_error.is_some() {
            return None;
        }
        let target = Rc::new(Target { editor: view.editor, movie: view.movie.clone(), spec: edit.value["draft"]["videoEdit"].clone() });
        let p = cx.theme();
        let points = array(&target.spec["points"]);
        let full = points.len() >= LIMIT;
        let mut block = section().child(label(t("canvas.videoEdit.object.frame"), p));
        if let Some(frame) = view.preview.clone() {
            let width = (224. * view.preview_aspect).min(270.);
            let add = target.clone();
            let mut picture = div()
                .id("object-frame")
                .relative()
                .flex_none()
                .w(px(width))
                .h(px(width / view.preview_aspect))
                .overflow_hidden()
                .rounded(px(12.))
                .bg(p.surface_hover)
                .child(view.bounds.track())
                .child(img(frame).size_full().object_fit(ObjectFit::Contain))
                .when(!full, |picture| {
                    picture.cursor(CursorStyle::Crosshair).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.object_action(&add, Action::Add(event.position), window, cx);
                        }),
                    )
                });
            for (index, point) in points.iter().enumerate() {
                let keep = point["keep"] == true;
                let name = if keep { "canvas.videoEdit.object.removeKeep" } else { "canvas.videoEdit.object.removeErase" };
                let at = |field: &str| relative(point[field].as_f64().unwrap_or_default().clamp(0., 1.) as f32);
                let remove = target.clone();
                picture = picture.child(
                    div()
                        .id(("object-point", index))
                        .absolute()
                        .left(at("x"))
                        .top(at("y"))
                        .ml(px(-12.))
                        .mt(px(-12.))
                        .size(px(24.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tooltip(tooltip::text(t_with(name, &[("number", (index + 1).to_string())])))
                        .child(
                            div()
                                .size(px(18.))
                                .rounded_full()
                                .border_2()
                                .border_color(p.on_image)
                                .bg(if keep { p.overlay_image } else { p.accent })
                                .shadow(p.thumb())
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(if keep { "minus" } else { "plus" }, 12, p.on_image)),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.object_action(&remove, Action::Remove(index), window, cx);
                            }),
                        ),
                );
            }
            let canvas = cx.weak_entity();
            let mode = target.clone();
            let options = vec![(false, t("canvas.videoEdit.object.erase").into()), (true, t("canvas.videoEdit.object.keep").into())];
            block = block.child(div().w_full().h_flex().justify_center().child(picture)).child(segmented(
                "object-mode",
                options,
                &view.keep,
                cx,
                move |keep, window, cx| {
                    let _ = canvas.update(cx, |this, cx| this.object_action(&mode, Action::Keep(keep), window, cx));
                },
            ));
        } else if view.unavailable() || view.preview_failed {
            let retry = target.clone();
            block = block.child(label(t("canvas.addTo.loadFailed"), p)).child(
                button::outline("object-retry", t("common.retry")).small().on_click(cx.listener(move |this, _, window, cx| {
                    this.object_action(&retry, Action::Retry, window, cx);
                })),
            );
        } else {
            block = block.child(label(t("canvasPose.loading"), p));
        }
        let hint = if full {
            t_with("canvas.videoEdit.object.full", &[("count", LIMIT.to_string())])
        } else if view.preview.is_some() {
            t("canvas.videoEdit.object.hint")
        } else {
            t("canvas.videoEdit.placeholder.erase")
        };
        let clear = target.clone();
        Some(block.child(
            div().h_flex().gap(px(8.)).items_center().child(div().flex_1().min_w_0().t_caption().text_color(p.secondary).child(hint)).when(
                !points.is_empty(),
                |line| {
                    line.child(
                        button::outline("object-clear", t("canvas.videoEdit.object.clear"))
                            .small()
                            .on_click(cx.listener(move |this, _, window, cx| this.object_action(&clear, Action::Clear, window, cx))),
                    )
                },
            ),
        ))
    }
}
