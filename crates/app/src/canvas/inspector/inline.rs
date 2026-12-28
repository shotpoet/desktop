//! 节点正文与侧栏共用输入状态。就地编辑在失焦或按下 `Esc` 时保存

use super::*;
use crate::canvas::layout;
use gpui_kit::component::input::RopeExt as _;

#[derive(IntoElement)]
struct SelectedText(Div);

impl RenderOnce for SelectedText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window.use_keyed_state("text-scroll", cx, |_, _| ScrollHandle::new()).read(cx).clone();
        let before = std::cell::Cell::new(scroll.offset());
        self.0.id("node-text").overflow_y_scroll().track_scroll(&scroll).on_scroll(move |event, _, cx| {
            let now = scroll.offset();
            let old = before.replace(now);
            if event.modifiers.control || event.modifiers.platform {
                scroll.set_offset(old);
                before.set(old);
            } else if old != now {
                cx.stop_propagation();
            }
        })
    }
}

impl Edit {
    pub(super) fn too_long(&self) -> bool {
        const MAX_TEXT: usize = 32_000;
        let text = string(&self.value["text"]);
        (text.len() > MAX_TEXT && text.chars().nth(MAX_TEXT).is_some()) || fixed::oversized(&self.value["draft"]["audio"])
    }
}

impl Canvas {
    pub(in crate::canvas) fn can_duplicate_from_inspector(&self, window: &Window, cx: &App) -> bool {
        let Some(edit) = &self.inspector.active else { return false };
        self.inspector.inline.is_none()
            && self.inspector.menu.is_none()
            && self.inspector.voices.is_none()
            && !self.prompt_picker_active(cx)
            && self.selected == [edit.key.as_str()]
            && self.node(&edit.key).is_some_and(|node| edit.matches(node) && node["generation"]["sending"] != true)
            && !edit.composing(cx)
            && edit.save_error.is_none()
            && [&edit.editor, &edit.audio_input].iter().any(|e| e.read(cx).focus_handle(cx).is_focused(window))
    }

    // 双击期间，单击引起的居中或侧栏展开不能改变指针下的节点
    pub(in crate::canvas) fn defer_node_reveal(&mut self, x: f32, cx: &mut Context<Self>) {
        let [key] = self.selected.as_slice() else { return };
        let covered = x >= self.size.0 - self.inspector_width();
        if !covered && self.selection_camera().is_none_or(|camera| camera == self.camera) {
            return;
        }
        let key = key.clone();
        let from = (self.camera, self.scale);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| {
                this.inspector.pending_reveal = None;
                if this.selected.len() == 1
                    && this.selected[0] == key
                    && !this.denied
                    && !this.closing
                    && this.viewer.is_none()
                    && this.director.is_none()
                    && this.drag.is_none()
                    && this.panel.is_none()
                    && (this.camera, this.scale) == from
                {
                    this.bring_into_view();
                }
                cx.notify();
            });
        });
        self.inspector.pending_reveal = Some((covered, task));
    }

    pub(super) fn begin_inline(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.denied || self.closing || self.commenting() || !self.boxes.contains_key(layout::key(node)) {
            return;
        }
        self.stop_following(cx);
        self.inspector.pending_reveal = None;
        self.finish_node_name(false, window, cx);
        let Some(edit) = self.inspector.active.as_ref().filter(|e| e.matches(node)) else { return };
        self.inspector.inline = Some(edit.editor.entity_id());
        self.inspector.timer = None;
        edit.editor.update(cx, |state, cx| {
            let end = state.text().offset_to_position(state.text().len());
            state.set_cursor_position(end, window, cx);
        });
        let before = (self.camera, self.scale);
        let rect = self.boxes[layout::key(node)];
        let (w, h) = self.visible_size();
        if self.scale < 0.7 || rect.w * self.scale > w - 94. || rect.h * self.scale > h - 98. {
            self.fit(true);
        } else {
            self.bring_into_view();
        }
        if before != (self.camera, self.scale) {
            self.viewport_changed(cx);
        }
        cx.notify();
    }

    pub(super) fn finish_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.inspector.inline.take() else { return };
        cx.notify();
        let Some(edit) = self.inspector.active.as_mut().filter(|edit| edit.editor.entity_id() == id) else { return };
        if self.read_only || self.denied {
            return;
        }
        if edit.saving == 0
            && !edit.composing(cx)
            && let Some(node) = self.nodes.iter().find(|n| edit.matches(n))
        {
            edit.reconcile(&fields(node), false, None, window, cx);
        }
        self.flush_inspector(cx);
    }

    pub(in crate::canvas) fn check_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.inspector.inline else { return };
        let active = self.inspector.active.as_ref().filter(|edit| edit.editor.entity_id() == id);
        if active.is_none_or(|edit| {
            self.selected.len() != 1
                || self.selected[0] != edit.key
                || self.read_only
                || self.denied
                || self.in_run(&edit.key)
                || self.inspector.sheet.is_some()
                || self.inspector.motion.is_some()
                || self.director.is_some()
                || !self.boxes.contains_key(&edit.key)
                || !self.node(&edit.key).is_some_and(|n| edit.matches(n))
        }) {
            if active.is_some_and(|edit| edit.editor.read(cx).focus_handle(cx).is_focused(window)) {
                self.focus.focus(window, cx);
            }
            self.finish_inline(window, cx);
        }
    }

    pub(in crate::canvas) fn text_face(&self, node: &Value, h: f32, selected: bool, p: Palette, cx: &Context<Self>) -> AnyElement {
        let active = self.inspector.active.as_ref().filter(|edit| edit.matches(node));
        let pad = 24. * self.scale;
        let font = px((16. * self.scale).max(5.));
        let line = px((24. * self.scale).max(7.));
        if let Some(edit) = active.filter(|edit| self.inspector.inline == Some(edit.editor.entity_id())) {
            let label = if self.script_video(node) {
                "canvas.script.notes"
            } else if edit.kind == "script" {
                "canvas.script.edit"
            } else {
                "canvas.text.edit"
            };
            let (x, y) = ((pad - 10.).max(0.), (pad - 8.).max(0.));
            let input = Textarea::new(&edit.editor)
                .appearance(false)
                .bordered(false)
                .aria_label(t(label))
                .h(px((h - 2. * y - 4.).max(1.)))
                .text_size(font)
                .line_height(line);
            let editor = edit.editor.clone();
            let before = std::cell::Cell::new(editor.read(cx).scroll_offset());
            return div()
                .size_full()
                .cursor_text()
                .px(px(x))
                .py(px(y))
                .on_scroll(move |event, _, cx| {
                    let now = editor.read(cx).scroll_offset();
                    if before.replace(now) != now && !event.modifiers.control && !event.modifiers.platform {
                        cx.stop_propagation();
                    }
                })
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if !this.inspector.active.as_ref().is_some_and(|e| e.composing(cx)) {
                            this.finish_inline(window, cx);
                            this.focus.focus(window, cx);
                        }
                    }
                }))
                .child(input)
                .into_any_element();
        }

        let text = if let Some(edit) = active.filter(|e| !node["script"].is_object() && e.keep()) {
            string(&edit.value["text"]).to_owned()
        } else {
            layout::prompt(node)
        };
        if text.trim().is_empty() {
            let script = node["kind"] == "script";
            let label = if self.script_video(node) {
                "canvas.script.notesEmpty"
            } else if script {
                "canvas.script.empty"
            } else {
                "canvas.text.empty"
            };
            return div()
                .size_full()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(10. * self.scale))
                .text_size(font)
                .line_height(line)
                .text_color(p.tertiary)
                .child(icon(if script { "agent-script" } else { "text" }, 28, p.tertiary))
                .when(!self.read_only, |d| d.child(t(label)))
                .into_any_element();
        }
        let body = div().size_full().p(px(pad)).text_size(font).line_height(line).text_color(p.primary).child(text);
        if selected { SelectedText(body).into_any_element() } else { body.into_any_element() }
    }
}
