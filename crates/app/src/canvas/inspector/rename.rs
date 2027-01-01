//! 节点标题与侧栏共用编辑记录。标题在回车或失焦时提交，取消时还原进入编辑时的名称

use super::*;
use crate::canvas::{Drag, edit, layout};

pub(super) struct Rename {
    before: String,
    displayed: String,
}

pub(super) fn normalized(text: &str) -> &str {
    text.trim().trim_start_matches(['@', '＠']).trim()
}

impl Rename {
    pub(super) fn value(&self, text: &str) -> String {
        let text = normalized(text);
        if text == self.displayed { self.before.clone() } else { text.to_owned() }
    }
}

impl Canvas {
    pub(in crate::canvas) fn renaming_node(&self, node: &Value) -> bool {
        self.inspector.active.as_ref().is_some_and(|edit| edit.rename.is_some() && edit.matches(node))
    }

    pub(in crate::canvas) fn node_name_input(&self) -> Option<&Entity<InputState>> {
        self.inspector.active.as_ref().filter(|e| e.rename.is_some()).map(|e| &e.name)
    }

    /// 节点标题已改动但尚未提交，或文字停在输入法组合中
    #[cfg(target_os = "macos")]
    pub(in crate::canvas) fn typing_node(&self, cx: &App) -> bool {
        self.inspector.sheet.as_ref().is_some_and(|sheet| sheet.composing(cx))
            || self.inspector.active.as_ref().is_some_and(|edit| {
                let changed = |rename: &Rename| rename.value(&edit.name.read(cx).value()) != rename.before;
                edit.composing(cx) || edit.rename.as_ref().is_some_and(changed)
            })
    }

    fn edit_node_name(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.closing || self.denied || self.in_run(id) || self.commenting() {
            return;
        }
        let Some(node) = self.node(id).filter(|n| n["upload"]["output"]["pending"] != true).cloned() else { return };
        if node["cut"].is_object() && !self.owner() {
            return;
        }
        self.finish_node_name(false, window, cx);
        self.stop_following(cx);
        self.select(vec![id.to_owned()], cx);
        self.bind_editor(&node, window, cx);
        let Some(editor) = self.inspector.active.as_mut().filter(|e| e.matches(&node) && e.save_error.is_none()) else { return };
        let before = string(&editor.value["name"]).to_owned();
        let displayed = if before.is_empty() && node["name"].as_str().is_none_or(str::is_empty) {
            edit::custom_title(&node).unwrap_or_default().chars().take(40).collect()
        } else {
            before.clone()
        };
        editor.rename = Some(Rename { before, displayed: displayed.clone() });
        self.inspector.timer = None;
        editor.name.update(cx, |input, cx| {
            input.set_value(displayed, window, cx);
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    pub(super) fn leave_node_name(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_node_name(cancel, window, cx);
        self.focus.focus(window, cx);
        if let Some(camera) = self.selection_camera() {
            self.glide_to((camera, self.scale), cx);
        }
    }

    pub(super) fn finish_node_name(&mut self, cancel: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.inspector.active.as_mut() else { return };
        let Some(rename) = editor.rename.take() else { return };
        let name = rename.value(&editor.name.read(cx).value());
        let cut = editor.kind == "tool" && self.nodes.iter().any(|n| editor.matches(n) && n["cut"].is_object());
        let name = if cancel || (cut && name.is_empty()) { rename.before } else { name };
        editor.value["name"] = json!(name);
        if editor.name.read(cx).value().as_ref() != name {
            editor.name.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        if editor.saving == 0
            && let Some(latest) = self.nodes.iter().find(|node| editor.matches(node))
        {
            editor.reconcile(&fields(latest), false, None, &self.store, window, cx);
        }
        if !self.read_only && !self.denied {
            self.flush_inspector(cx);
        }
        cx.notify();
    }

    pub(in crate::canvas) fn check_node_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.inspector.active.as_ref().filter(|e| e.rename.is_some())
            && (self.selected.len() != 1
                || self.selected[0] != edit.key
                || !self.boxes.contains_key(&edit.key)
                || !self.node(&edit.key).is_some_and(|n| edit.matches(n)))
        {
            self.finish_node_name(false, window, cx);
        }
    }

    pub(in crate::canvas) fn node_name(&self, node: &Value, width: f32, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = layout::key(node);
        if let Some(active) = &self.inspector.active
            && active.rename.is_some()
            && active.key == id
        {
            return field::inline(&active.name, (width - 24.).clamp(80., 340.), cx)
                .flex_shrink(1.)
                .min_w_0()
                .border_color(p.accent)
                .cursor_text()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" && !this.node_name_input().is_some_and(|i| i.read(cx).is_composing()) {
                        cx.stop_propagation();
                        this.leave_node_name(true, window, cx);
                    }
                }))
                .into_any_element();
        }
        let cut = node["cut"].is_object();
        let enabled = !self.read_only
            && (!cut || self.owner())
            && !self.hand
            && !self.space
            && !self.commenting()
            && matches!(self.drag, None | Some(Drag::Move { offset: None, .. }))
            && !self.editing_body(node)
            && node["upload"]["output"]["pending"] != true
            && !self.in_run(id);
        let show_edit = enabled && self.scale >= 0.3 && width >= 110.;
        let primary = !self.frame_picked() && self.selected.last().is_some_and(|key| key == id);
        let id = id.to_owned();
        div()
            .id("node-name")
            .h_flex()
            .items_center()
            .gap(px(4.))
            .min_w_0()
            .child(div().min_w_0().truncate().child(edit::title(node)))
            .when(show_edit, |d| {
                d.child(div().flex_none().when(!primary, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.))).child(icon(
                    "edit",
                    12,
                    p.secondary,
                )))
            })
            .when(enabled, |el| {
                el.cursor_pointer()
                    .when(!cut, |el| el.tooltip(crate::ui::tooltip::text(t("canvas.node.renameHint"))))
                    .hover(|s| s.text_color(p.accent))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        let mods = event.modifiers();
                        if mods.shift || mods.platform || mods.control || mods.alt || !this.card_tapped(&id, event.position()) {
                            return;
                        }
                        this.card_press = None;
                        this.inspector.pending_reveal = None;
                        this.edit_node_name(&id, window, cx);
                    }))
            })
            .into_any_element()
    }
}
