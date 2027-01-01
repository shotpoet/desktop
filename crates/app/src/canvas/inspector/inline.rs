//! 节点正文与侧栏共用输入状态。就地编辑在失焦或按下 `Esc` 时保存

use super::*;
use crate::canvas::surface::prose::prose;
use crate::{canvas::layout, ui::tooltip};
use gpui_kit::component::input::RopeExt as _;

const MAX_TEXT: usize = 32_000;

#[derive(IntoElement)]
struct SelectedText(Div, Option<ScrollHandle>);

impl RenderOnce for SelectedText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = self.1.unwrap_or_else(|| window.use_keyed_state("text-scroll", cx, |_, _| ScrollHandle::new()).read(cx).clone());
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
    pub(super) fn showing_prefill(&self, cx: &App) -> bool {
        self.story_prefill.as_ref().is_some_and(|text| self.editor.read(cx).value().as_ref() == text)
    }

    // 分镜整理出的初稿只在改动后或明确要求拆解时写入故事
    pub(super) fn capture_text(&mut self, cx: &App) {
        if !matches!(self.kind.as_str(), "text" | "script") {
            return;
        }
        let input = self.editor.read(cx).value();
        let text = if self.story_prefill.as_deref() == Some(input.as_ref()) { "" } else { input.as_ref() };
        if self.value["text"] != text {
            self.value["text"] = json!(text);
        }
    }

    pub(super) fn too_long(&self) -> bool {
        let text = string(&self.value["text"]);
        (text.len() > MAX_TEXT && text.chars().nth(MAX_TEXT).is_some()) || fixed::oversized(&self.value["draft"]["audio"])
    }
}

impl Canvas {
    pub(super) fn prefill_story(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if node["kind"] != "script"
            || !node["script"].is_object()
            || !string(&node["text"]).is_empty()
            || array(&node["inputs"]).iter().any(|link| self.node(string(&link["node"])).is_some())
        {
            return;
        }
        let Some(edit) = self.inspector.active.as_mut().filter(|edit| edit.matches(node)) else { return };
        if edit.keep() || edit.composing(cx) || !edit.editor.read(cx).value().is_empty() {
            return;
        }
        if let Some(text) = sources::source_text(node) {
            let initial = text.chars().take(MAX_TEXT).collect::<String>();
            edit.editor.update(cx, |state, cx| state.set_value(initial.clone(), window, cx));
            edit.story_prefill = Some(initial);
        }
    }

    pub(in crate::canvas) fn composer_shortcuts(&self, window: &Window, cx: &App) -> bool {
        let Some(edit) = &self.inspector.active else { return false };
        self.inspector.inline.is_none()
            && self.panel.is_none()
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
        if !covered && self.selection_camera().is_none() {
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
                    && let Some(camera) = this.selection_camera()
                {
                    this.glide_to((camera, this.scale), cx);
                }
                cx.notify();
            });
        });
        self.inspector.pending_reveal = Some((covered, task));
    }

    pub(super) fn begin_inline(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.denied
            || self.closing
            || self.commenting()
            || self.working(layout::key(node))
            || !self.boxes.contains_key(layout::key(node))
        {
            return;
        }
        self.stop_following(cx);
        self.inspector.pending_reveal = None;
        self.finish_node_name(false, window, cx);
        self.prefill_story(node, window, cx);
        let Some(edit) = self.inspector.active.as_ref().filter(|e| e.matches(node)) else { return };
        self.inspector.inline = Some(edit.editor.entity_id());
        self.inspector.timer = None;
        if edit.kind == "text" {
            self.begin_writing(window, cx);
        } else {
            edit.editor.update(cx, |state, cx| {
                let end = state.text().offset_to_position(state.text().len());
                state.set_cursor_position(end, window, cx);
            });
        }
        let rect = self.boxes[layout::key(node)];
        let (w, h) = self.visible_size();
        if self.scale < 0.7 || rect.w * self.scale > w - 94. || rect.h * self.scale > h - 98. {
            self.show(true, cx);
        } else if let Some(camera) = self.selection_camera() {
            self.glide_to((camera, self.scale), cx);
        }
        cx.notify();
    }

    pub(super) fn finish_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.inspector.inline.take() else { return };
        cx.notify();
        let Some(edit) = self.inspector.active.as_mut().filter(|edit| edit.editor.entity_id() == id) else { return };
        edit.writing = None;
        if self.read_only || self.denied {
            return;
        }
        edit.capture_text(cx);
        if edit.saving == 0
            && !edit.composing(cx)
            && let Some(node) = self.nodes.iter().find(|n| edit.matches(n))
        {
            edit.reconcile(&fields(node), false, None, &self.store, window, cx);
        }
        self.flush_inspector(cx);
    }

    pub(in crate::canvas) fn check_inline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 失去节点时先取出尚未收到变更事件的正文，保留在原编辑记录里供另存
        if let Some(edit) = &self.inspector.active
            && matches!(edit.kind.as_str(), "text" | "script" | "draft" | "generation")
            && self.node(&edit.key).is_none()
        {
            let mut edit = self.inspector.active.take().unwrap();
            edit.capture_text(cx);
            let focused = edit.editor.read(cx).focus_handle(cx).is_focused(window)
                || edit.writing.take().is_some_and(|writing| writing.focused(window, cx));
            let audio = edit.audio_input.read(cx).focus_handle(cx).is_focused(window);
            if focused && edit.value["draft"]["prompt"].is_array() {
                let content = edit.editor.read(cx).content();
                if content != display_prompt(&edit.value) {
                    edit.value["draft"]["prompt"] = prompt::parts(&content);
                }
            }
            if audio && edit.value["draft"]["audio"].is_object() {
                let key = audio_key(&edit.value);
                edit.value["draft"]["audio"][key] = json!(edit.audio_input.read(cx).value().to_string());
            }
            let inline = self.inspector.inline.take().is_some();
            let sheet = self.inspector.sheet.take().is_some();
            self.inspector.timer = None;
            self.inspector.menu = None;
            self.inspector.voices = None;
            if inline || sheet || focused || audio {
                self.focus.focus(window, cx);
            }
            if inline || sheet || focused || audio || edit.dirty() || edit.modified() {
                toast::error(cx, t("canvas.draft.taken"));
            }
            if edit.keep() {
                self.inspector.held.push(edit);
            }
            cx.notify();
            return;
        }
        let Some(id) = self.inspector.inline else { return };
        let active = self.inspector.active.as_ref().filter(|edit| edit.editor.entity_id() == id);
        if active.is_none_or(|edit| {
            self.selected.len() != 1
                || self.selected[0] != edit.key
                || self.read_only
                || self.denied
                || self.in_run(&edit.key)
                || self.working(&edit.key)
                || self.inspector.sheet.is_some()
                || self.inspector.motion.is_some()
                || self.director.is_some()
                || !self.boxes.contains_key(&edit.key)
                || !self.node(&edit.key).is_some_and(|n| edit.matches(n))
        }) {
            if active.is_some_and(|edit| {
                edit.editor.read(cx).focus_handle(cx).is_focused(window)
                    || edit.writing.as_ref().is_some_and(|writing| writing.focused(window, cx))
            }) {
                self.focus.focus(window, cx);
            }
            self.finish_inline(window, cx);
        }
    }

    fn story_sources(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let mut seen = HashSet::new();
        let mut row = div()
            .id("story-sources")
            .h_flex()
            .flex_none()
            .h(px(42. * self.scale))
            .items_center()
            .gap(px(6. * self.scale))
            .px(px(8. * self.scale))
            .text_size(px(13. * self.scale))
            .text_color(p.tertiary)
            .overflow_x_scroll()
            .child(div().flex_none().child(t("canvas.script.storyFrom")));
        for (i, input) in array(&node["inputs"]).iter().enumerate() {
            let id = string(&input["node"]);
            let Some(source) = self.node(id).filter(|_| input["role"] == "prompt" && seen.insert(id)) else { continue };
            let name = [&source["name"], &source["script"]["title"], &source["text"]]
                .into_iter()
                .map(|value| string(value).trim())
                .find(|value| !value.is_empty())
                .and_then(|value| value.lines().next())
                .map(|value| {
                    if !string(&source["name"]).trim().is_empty() || value.chars().nth(16).is_none() {
                        value.to_owned()
                    } else {
                        format!("{}…", value.chars().take(16).collect::<String>())
                    }
                })
                .unwrap_or_else(|| t(if source["kind"] == "script" { "canvas.labels.script" } else { "canvas.labels.text" }));
            let id = id.to_owned();
            row = row.child(
                div()
                    .id(("story-source", i))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(6. * self.scale))
                    .max_w(px(208. * self.scale))
                    .py(px(6. * self.scale))
                    .px(px(10. * self.scale))
                    .rounded(px(9. * self.scale))
                    .text_color(p.secondary)
                    .bg(p.surface_hover)
                    .tooltip(tooltip::text(name.clone()))
                    .child(icon("text-node", (16. * self.scale).round() as u32, p.secondary))
                    .child(div().min_w_0().truncate().child(name))
                    .when(self.boxes.contains_key(&id), |d| {
                        d.cursor_pointer().hover(|d| d.text_color(p.primary)).on_click(cx.listener(move |this, _, window, cx| {
                            if this.boxes.contains_key(&id) && this.node(&id).is_some() {
                                this.finish_inline(window, cx);
                                this.reveal(id.clone(), window, cx);
                            }
                        }))
                    }),
            );
        }
        (!seen.is_empty()).then(|| row.into_any_element())
    }

    pub(super) fn story_action(&self, node: &Value) -> &'static str {
        match (self.script_video(node), node["script"].is_object()) {
            (true, true) => "canvas.script.fromVideoAgain",
            (true, false) => "canvas.script.fromVideo",
            (false, true) => "canvas.script.saveAgain",
            (false, false) => "canvas.script.saveBreakdown",
        }
    }

    pub(super) fn story_blocked(&self, node: &Value, edit: &Edit, cx: &App) -> bool {
        self.busy
            || self.failed
            || self.closing
            || self.working(&edit.key)
            || edit.too_long()
            || edit.save_error.is_some()
            || edit.composing(cx)
            || edit.rename.is_some()
            || (edit.editor.read(cx).value().trim().is_empty() && array(&node["inputs"]).is_empty())
    }

    fn story_controls(&self, node: &Value, edit: &Edit, p: Palette, cx: &Context<Self>) -> Div {
        let mut row = div()
            .h_flex()
            .flex_none()
            .h(px(48. * self.scale))
            .items_center()
            .justify_end()
            .px(px(8. * self.scale))
            .gap(px(8. * self.scale))
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            });
        let id = edit.editor.entity_id();
        for breakdown in [false, true] {
            if breakdown && !self.owner() {
                break;
            }
            let label = t(if breakdown { self.story_action(node) } else { "canvas.script.save" });
            let disabled = if breakdown { self.story_blocked(node, edit, cx) } else { edit.too_long() || edit.save_error.is_some() };
            row = row.child(
                div()
                    .id(if breakdown { "story-breakdown" } else { "story-save" })
                    .rounded(px(10. * self.scale))
                    .px(px(13. * self.scale))
                    .py(px(8. * self.scale))
                    .t_body_strong()
                    .text_size(px(13. * self.scale))
                    .line_height(px(18. * self.scale))
                    .bg(if breakdown { p.primary } else { p.surface_hover })
                    .text_color(if breakdown { p.inverse } else { p.primary })
                    .truncate()
                    .tooltip(tooltip::text(label.clone()))
                    .child(label)
                    .when(disabled, |d| d.opacity(0.48))
                    .when(!disabled, |d| {
                        d.cursor_pointer().hover(|d| d.opacity(0.88)).on_click(cx.listener(move |this, _, window, cx| {
                            if this.inspector.inline != Some(id) || this.inspector.active.as_ref().is_none_or(|e| e.composing(cx)) {
                                return;
                            }
                            if breakdown {
                                this.generate_selected(cx);
                            }
                            this.finish_inline(window, cx);
                            this.focus.focus(window, cx);
                        }))
                    }),
            );
        }
        row
    }

    pub(in crate::canvas) fn text_face(
        &self,
        node: &Value,
        (w, h): (f32, f32),
        selected: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> AnyElement {
        let active = self.inspector.active.as_ref().filter(|edit| edit.matches(node));
        let factor = self.text_scale();
        let pad = 20. * factor;
        let font = px((14. * factor).max(4.));
        let line = px((20. * factor).max(6.));
        if let Some(label) = self.work_label(node).filter(|_| node["kind"] == "text") {
            return self.writing_pending(t(label), (w, h), p, cx);
        }
        if let Some(label) = self.work_label(node) {
            return div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_size(font)
                .text_color(p.tertiary)
                .child(t(label))
                .into_any_element();
        }
        if let Some((body, scroll)) = active.and_then(|edit| edit.writing.as_ref()).and_then(|writing| writing.face(pad, cx)) {
            return div().size_full().child(SelectedText(div().size_full().child(body), Some(scroll.clone()))).into_any_element();
        }
        if let Some(edit) = active.filter(|edit| edit.writing.is_none() && self.inspector.inline == Some(edit.editor.entity_id())) {
            let label = if self.script_video(node) {
                "canvas.script.notes"
            } else if edit.kind == "script" {
                "canvas.script.edit"
            } else {
                "canvas.text.edit"
            };
            let (x, y) = ((pad - 10.).max(0.), (pad - 8.).max(0.));
            let script = edit.kind == "script";
            let sources = if script { self.story_sources(node, p, cx) } else { None };
            let controls = if script { (48. + if sources.is_some() { 42. } else { 0. }) * self.scale } else { 0. };
            let input = Textarea::new(&edit.editor)
                .appearance(false)
                .bordered(false)
                .aria_label(t(label))
                .h(px((h - 2. * y - controls).max(1.)))
                .text_size(font)
                .line_height(line);
            let editor = edit.editor.clone();
            let before = std::cell::Cell::new(editor.read(cx).scroll_offset());
            return div()
                .size_full()
                .v_flex()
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
                .children(sources)
                .child(input)
                .when(script, |d| d.child(self.story_controls(node, edit, p, cx)))
                .into_any_element();
        }

        let text = if let Some(edit) = active.filter(|e| !node["script"].is_object() && e.keep()) {
            string(&edit.value["text"]).to_owned()
        } else {
            layout::prompt(node)
        };
        if text.trim().is_empty() && node["kind"] == "text" && self.inspector.handwritten.contains(layout::key(node)) {
            let placeholder = t("desktop.canvas.writing.placeholder");
            return div()
                .size_full()
                .p(px(pad))
                .text_size(font)
                .line_height(line)
                .text_color(p.tertiary)
                .child(placeholder)
                .into_any_element();
        }
        if text.trim().is_empty() {
            let note = self.script_video(node).then(|| t("canvas.script.notesEmpty"));
            return self.blank_face(node, String::new(), note, (w, h), p, cx);
        }
        let body = div().size_full().p(px(pad));
        if selected {
            SelectedText(body.child(prose(&text, factor, None, p)), None).into_any_element()
        } else {
            let rows = ((h - 2. * pad) / f32::from(line)).floor().max(1.) as usize;
            body.overflow_hidden().child(prose(&text, factor, Some(rows), p)).into_any_element()
        }
    }
}
