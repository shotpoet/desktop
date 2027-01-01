//! 图片、视频和音频的工具排列。工具顺序和收进「更多」的项目分别保存

use super::*;
use crate::ui::{dialog, switch::switch, tooltip};

const ROW: f32 = 40.;

#[derive(serde::Serialize)]
pub(in crate::canvas) struct Order {
    pub(in crate::canvas) order: Vec<&'static str>,
    pub(in crate::canvas) hidden: Vec<&'static str>,
}

impl Order {
    fn defaults(kind: &str) -> Self {
        let (order, visible) = match kind {
            "image" => (
                vec![
                    "inpaint",
                    "upscale",
                    "angle",
                    "split",
                    "download",
                    "fullscreen",
                    "animate",
                    "cutout",
                    "layers",
                    "marks",
                    "source",
                    "replace",
                    "history",
                    "info",
                ],
                6,
            ),
            "video" => (
                vec![
                    "finalize",
                    "upscale",
                    "edit",
                    "extract",
                    "download",
                    "fullscreen",
                    "timeline",
                    "breakdown",
                    "marks",
                    "describe",
                    "dub",
                    "subtitles",
                    "precise",
                    "source",
                    "replace",
                    "history",
                    "info",
                ],
                6,
            ),
            _ => (vec!["separate", "timeline", "replace", "download", "history", "info"], 4),
        };
        Self { hidden: order[visible..].to_vec(), order }
    }

    fn read(kind: &str, saved: &Value) -> Self {
        let defaults = Self::defaults(kind);
        let known = |field: &str| {
            let mut result = Vec::new();
            for key in array(&saved[field]) {
                if let Some(&key) = defaults.order.iter().find(|&&name| key == name)
                    && !result.contains(&key)
                {
                    result.push(key);
                }
            }
            result
        };
        let mut order = known("order");
        if order.is_empty() {
            return defaults;
        }
        let mut hidden = known("hidden");
        // 保存的顺序里没有的工具，排在默认顺序中它前一项的后面
        let mut at = 0;
        for key in defaults.order {
            if let Some(index) = order.iter().position(|item| *item == key) {
                at = index + 1;
                continue;
            }
            order.insert(at, key);
            at += 1;
            if defaults.hidden.contains(&key) && !hidden.contains(&key) {
                hidden.push(key);
            }
        }
        Self { order, hidden }
    }
}

pub(super) fn load(value: &Value) -> HashMap<&'static str, Order> {
    ["image", "video", "audio"].into_iter().map(|kind| (kind, Order::read(kind, &value[kind]))).collect()
}

pub(in crate::canvas) fn face(key: &str, kind: &str) -> (&'static str, &'static str) {
    match key {
        "animate" => ("type-video", "canvas.menu.animate"),
        "finalize" => ("finalize", "common.finalize"),
        "cutout" => ("cutout", "common.refine.cutout"),
        "inpaint" => ("paint-brush", "desktop.canvas.tool.inpaint"),
        "angle" => ("camera", "desktop.canvas.tool.angle"),
        "split" => ("grid-lines", "canvas.picture.split"),
        "upscale" if kind == "video" => ("hd", "canvas.tools.upscaleVideo"),
        "upscale" => ("hd", "desktop.canvas.tool.upscale"),
        "layers" => ("layers", "common.refine.layers"),
        "marks" => ("editing", "canvas.tools.marks"),
        "edit" => ("edit", "canvas.tools.editVideo"),
        "timeline" => ("agent-editing", "canvas.menu.toCut"),
        "breakdown" => ("agent-storyboard", "canvas.script.fromVideo"),
        "subtitles" => ("erase-subtitles", "common.eraseSubtitles"),
        "precise" => ("eraser", "common.erasePrecise"),
        "extract" => ("range", "canvas.extract.title"),
        "describe" => ("text-node", "canvas.text.describe"),
        "dub" => ("music", "canvas.wire.menu.dub"),
        "separate" => ("voice", "canvas.wire.menu.separate"),
        "source" => ("edit-return", "canvas.node.replaceSource"),
        "replace" => ("replace", "canvas.node.replace"),
        "history" => ("history", "canvas.history.title"),
        "download" => ("download", "common.download"),
        "fullscreen" => ("fullscreen", "canvas.tools.fullscreen"),
        "info" => ("info", "common.info"),
        _ => ("more-dots", "canvas.tools.more"),
    }
}

pub(super) struct Dialog {
    kind: &'static str,
    focus: FocusHandle,
    active: &'static str,
    dragging: bool,
    list: BoundsCell,
}

impl Canvas {
    pub(in crate::canvas) fn arrange_node_tools(&mut self, kind: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(&active) = self.tools.node_tools.get(kind).and_then(|group| group.order.first()) else { return };
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        self.tools.arranging = Some(Dialog { kind, focus, active, dragging: false, list: BoundsCell::default() });
        cx.notify();
    }

    fn close_node_tools(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.tools.arranging = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn reorder_tool(&mut self, to: usize, cx: &mut Context<Self>) {
        let Some(state) = &self.tools.arranging else { return };
        let Some(group) = self.tools.node_tools.get_mut(state.kind) else { return };
        let Some(from) = group.order.iter().position(|key| *key == state.active) else { return };
        let to = to.min(group.order.len() - 1);
        if from != to {
            group.order.remove(from);
            group.order.insert(to, state.active);
            self.tools.save();
            cx.notify();
        }
    }

    fn toggle_node_tool(&mut self, key: &'static str, cx: &mut Context<Self>) {
        let Some(state) = self.tools.arranging.as_mut() else { return };
        let Some(group) = self.tools.node_tools.get_mut(state.kind) else { return };
        state.active = key;
        if group.hidden.contains(&key) {
            group.hidden.retain(|item| key != *item);
        } else {
            group.hidden.push(key);
        }
        self.tools.save();
        cx.notify();
    }

    fn drop_node_tool(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.tools.arranging
            && std::mem::take(&mut state.dragging)
        {
            cx.notify();
        }
    }

    pub(in crate::canvas) fn node_tools_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.tools.arranging.as_ref()?;
        if !self.owner() || self.denied {
            self.tools.arranging = None;
            return None;
        }
        if !state.focus.is_focused(window) {
            state.focus.focus(window, cx);
        }
        let kind = state.kind;
        let group = &self.tools.node_tools[kind];
        let p = cx.theme();
        let mut list = div().relative().flex_none().v_flex().child(state.list.track());
        for &key in &group.order {
            let shown = !group.hidden.contains(&key);
            let (glyph, label) = face(key, kind);
            let label = crate::canvas::cut::tool_label(label, cx);
            let text = if shown { p.primary } else { p.tertiary };
            let active = key == state.active;
            let handle = div()
                .id(SharedString::from(format!("move-tool-{key}")))
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .cursor(if active && state.dragging { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
                .wash(p.surface_pressed)
                .tooltip(tooltip::text(t_with("canvas.tools.move", &[("name", label.clone())])))
                .child(icon("grip", 16, if active { p.accent } else { p.tertiary }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if let Some(state) = &mut this.tools.arranging {
                            state.active = key;
                            state.dragging = true;
                            cx.notify();
                        }
                    }),
                );
            let target = cx.weak_entity();
            let toggle = switch(SharedString::from(format!("show-tool-{key}")), shown, window, cx, move |_, _, cx| {
                let _ = target.update(cx, |this, cx| this.toggle_node_tool(key, cx));
            });
            list = list.child(
                div()
                    .h_flex()
                    .h(px(ROW))
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .pr(px(8.))
                    .rounded(px(12.))
                    .when(active, |d| d.bg(p.surface_hover))
                    .child(handle)
                    .child(icon(glyph, 18, text))
                    .child(
                        div()
                            .id(key)
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .t_body()
                            .text_color(text)
                            .child(label)
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_node_tool(key, cx))),
                    )
                    .child(toggle),
            );
        }
        let size = window.viewport_size();
        let panel = div()
            .id("arrange-node-tools")
            .track_focus(&state.focus)
            .w(px((f32::from(size.width) - 32.).clamp(220., 420.)))
            .max_h(size.height - px(32.))
            .rounded(px(20.))
            .p(px(26.))
            .v_flex()
            .gap(px(12.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(div().t_title().child(t(&format!("canvas.tools.arrangeTitle.{kind}"))))
            .child(div().t_body().text_color(p.secondary).child(t("canvas.tools.arrangeNote")))
            .child(div().id("node-tool-order").min_h_0().overflow_y_scroll().child(list))
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .flex_none()
                    .child(button::outline("reset-node-tools", t("canvas.tools.arrangeReset")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.tools.node_tools.insert(kind, Order::defaults(kind));
                            this.tools.save();
                            cx.notify();
                        },
                    )))
                    .child(button::dark("close-node-tools", t("canvas.tools.arrangeDone")).on_click(cx.listener(|this, _, window, cx| {
                        this.close_node_tools(window, cx);
                    }))),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(state) = this.tools.arranging.as_ref().filter(|s| s.dragging) {
                    if event.pressed_button == Some(MouseButton::Left) {
                        let y = f32::from(event.position.y - state.list.get().origin.y);
                        this.reorder_tool((y / ROW).floor() as usize, cx);
                    } else {
                        this.drop_node_tool(cx);
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_node_tool(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.drop_node_tool(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                cx.stop_propagation();
                let Some(state) = this.tools.arranging.as_ref() else { return };
                let Some(index) = this.tools.node_tools[state.kind].order.iter().position(|&key| key == state.active) else { return };
                match event.keystroke.key.as_str() {
                    "escape" | "enter" => crate::ui::dialog::leave_in(window, cx, Self::close_node_tools),
                    "up" => this.reorder_tool(index.saturating_sub(1), cx),
                    "down" => this.reorder_tool(index + 1, cx),
                    "space" => this.toggle_node_tool(state.active, cx),
                    _ => {}
                }
            }));
        let target = cx.weak_entity();
        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |_, cx| crate::ui::dialog::leave_in(window, cx, Self::close_node_tools));
        }))
    }
}
