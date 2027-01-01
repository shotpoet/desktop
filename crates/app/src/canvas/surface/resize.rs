//! 文本与脚本节点的宽高。拖动右下角调整，双击恢复为按内容计算的尺寸

use super::*;

const MIN: f32 = 200.;
const MAX: f32 = 1600.;

pub(in crate::canvas) struct Resize {
    node: String,
    start: XY,
    from: Rect,
    size: Option<XY>,
}

impl Resize {
    pub(super) fn update(&mut self, pos: XY, scale: f32, boxes: &mut HashMap<String, Rect>) {
        let (x, y) = (pos.0 - self.start.0, pos.1 - self.start.1);
        if self.size.is_none() && x.hypot(y) <= 2. {
            return;
        }
        let fit = |side: f32, moved: f32| layout::snap(side + moved / scale).clamp(MIN, MAX);
        self.size = Some((fit(self.from.w, x), fit(self.from.h, y)));
        self.apply(boxes);
    }

    pub(super) fn apply(&self, boxes: &mut HashMap<String, Rect>) {
        if let Some((w, h)) = self.size
            && let Some(rect) = boxes.get_mut(&self.node)
        {
            (rect.w, rect.h) = (w, h);
        }
    }
}

impl Canvas {
    fn can_resize(&self, node: &Value) -> bool {
        matches!(node["kind"].as_str(), Some("text" | "script"))
            && !self.read_only
            && self.realtime()
            && self.scale > 0.12
            && !self.hand
            && !self.space
            && !self.commenting()
            && matches!(self.drag, None | Some(Drag::Size(_)))
    }

    pub(super) fn resize_handle(&self, node: &Value, selected: bool, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.can_resize(node) {
            return None;
        }
        let id = key(node).to_owned();
        let factor = self.node_ui_scale();
        let handle = div()
            .id("node-resize")
            .absolute()
            .right_0()
            .bottom_0()
            .size(px(24. * factor))
            .cursor(CursorStyle::ResizeUpLeftDownRight)
            .when(!selected, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.)))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let corner = bounds.bottom_right() - point(px(8. * factor), px(8. * factor));
                        for reach in [8., 4.] {
                            let mut path = PathBuilder::stroke(px((1.25 * factor).max(1.)));
                            path.move_to(corner - point(px(reach * factor), px(0.)));
                            path.line_to(corner - point(px(0.), px(reach * factor)));
                            if let Ok(line) = path.build() {
                                window.paint_path(line, p.tertiary);
                            }
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count >= 2 {
                        return this.save_size(&id, None, cx);
                    }
                    let Some(&from) = this.boxes.get(&id) else { return };
                    if !this.selected.contains(&id) {
                        this.select(vec![id.clone()], cx);
                    }
                    this.drag = Some(Drag::Size(Resize { node: id.clone(), start: this.local(event.position), from, size: None }));
                    cx.notify();
                }),
            );
        Some(handle.into_any_element())
    }

    pub(super) fn finish_resize(&mut self, drag: Resize, cx: &mut Context<Self>) {
        if let Some(size) = drag.size.filter(|size| *size != (drag.from.w, drag.from.h)) {
            self.save_size(&drag.node, Some(size), cx);
        }
    }

    fn save_size(&mut self, id: &str, size: Option<XY>, cx: &mut Context<Self>) {
        let Some(node) = self.node(id) else { return };
        if size.is_none() && !node["width"].is_number() {
            return;
        }
        let expect = json!({"width":node["width"],"height":node["height"]});
        let mut patch = json!({"key":id,"expectSize":expect});
        if let Some((w, h)) = size {
            patch["width"] = json!(w);
            patch["height"] = json!(h);
        } else {
            patch["unsized"] = json!(true);
        }
        self.change(json!({"nodes":[patch]}), cx);
    }
}
