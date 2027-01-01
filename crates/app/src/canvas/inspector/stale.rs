//! 刷新生成版本时，以服务端将采用的输入核算费用

use super::super::{
    edit::title,
    layout::{key, media, output, output_index, output_ready},
};
use super::*;
use crate::ui::tooltip;
use crate::ui::wash::Wash as _;
use std::borrow::Cow;

fn story_edited(node: &Value) -> bool {
    node["kind"] == "script" && node["script"].is_object() && node["broken"].as_str().is_some_and(|text| text != string(&node["text"]))
}

impl Canvas {
    pub(super) fn launch_fields<'a>(&self, edit: &'a Edit) -> Cow<'a, Value> {
        let draft = &edit.value["draft"];
        let fixed = draft["videoEdit"].is_object() || draft["audio"].is_object();
        if edit.kind != "generation" || (!fixed && (edit.modified() || !self.realtime())) {
            return Cow::Borrowed(&edit.value);
        }
        let Some(node) = self.node(&edit.key).filter(|node| edit.matches(node)) else { return Cow::Borrowed(&edit.value) };
        let stale = self.stale_sources(node);
        if stale.is_empty() {
            return Cow::Borrowed(&edit.value);
        }
        let mut value = self.refresh_fields(node, &stale);
        if fixed {
            value["draft"] = draft.clone();
        }
        Cow::Owned(value)
    }

    pub(super) fn portrait_source(&self, edit: &Edit) -> Option<String> {
        self.node(&edit.key).filter(|node| edit.matches(node))?;
        let value = self.launch_fields(edit);
        let input = array(&value["inputs"]).iter().find(|i| i["role"] == "ref")?;
        let (_, result) = self.input_source(input)?;
        output_ready(result).then(|| string(&result["id"]).to_owned())
    }

    pub(super) fn check_portrait(&mut self) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if edit.portrait.is_some() && edit.portrait != self.portrait_source(edit) {
            let edit = self.inspector.active.as_mut().unwrap();
            edit.portrait = None;
            if edit.value["draft"]["videoEdit"]["authorized"] == true {
                fixed::remove(&mut edit.value["draft"]["videoEdit"], "authorized");
            }
        }
    }

    pub(super) fn run_fields(&self, node: &Value) -> Value {
        if node["kind"] == "draft" {
            return self.copy_fields(node);
        }
        self.refresh_fields(node, &self.stale_sources(node))
    }

    fn refresh_fields(&self, node: &Value, stale: &[String]) -> Value {
        let mut value = fields(node);
        if stale.is_empty() {
            return value;
        }
        let mut pointed = array(&value["inputs"]).to_vec();
        let mut inputs = Vec::new();
        for link in &mut pointed {
            let id = string(&link["node"]);
            if stale.iter().any(|k| k == id)
                && let Some(source) = self.node(id)
                && output_ready(output(source))
            {
                link["index"] = json!(output_index(source));
                if !sources::matches_role(source, string(&link["role"]), output(source)) {
                    continue;
                }
            }
            if !inputs.contains(link) {
                inputs.push(link.clone());
            }
        }
        prompt::remap(&mut value["draft"]["prompt"], &pointed, &inputs);
        value["inputs"] = Value::Array(inputs);
        value
    }

    pub(super) fn run_blocked(&self, node: &Value, value: &Value, members: &[String], cx: &App) -> Option<String> {
        if self.in_run(key(node)) || running(node) {
            return Some(t("canvas.run.blocked.running"));
        }
        for edit in self.inspector.active.iter().chain(&self.inspector.held).filter(|e| e.matches(node)) {
            if edit.save_error.is_some() {
                return Some(t("canvas.history.conflict"));
            }
            if edit.modified() {
                return Some(t("canvas.run.unsentVersion"));
            }
        }
        if array(&value["draft"]["prompt"]).iter().any(|part| part["mark"].is_number()) {
            return Some(t("canvas.run.blocked.marks"));
        }
        self.blocked_draft(value, members, cx)
    }

    pub(super) fn stale_label(&self, stale: &[String]) -> String {
        let names = stale.iter().filter_map(|k| self.node(k)).map(title).collect::<Vec<_>>().join(" · ");
        t_with("canvas.stale.from", &[("names", names), ("count", stale.len().to_string())])
    }

    pub(in crate::canvas) fn stale_badge(
        &self,
        node: &Value,
        (w, h): (f32, f32),
        selected: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        if !self.owner() || w < 70. || h < 44. || self.hand || self.space || self.commenting() {
            return None;
        }
        let story = story_edited(node);
        let stale = self.stale_sources(node);
        if !story && stale.is_empty() {
            return None;
        }
        if story
            && (self.working(key(node))
                || self
                    .inspector
                    .active
                    .as_ref()
                    .is_some_and(|edit| edit.matches(node) && self.inspector.inline == Some(edit.editor.entity_id())))
        {
            return None;
        }
        let raised = media(node) == "audio" || (selected && media(node) == "video");
        let bottom = if raised { 53. } else { 7. };
        let pager = array(&node["generation"]["outputs"]).iter().filter(|o| o["deletedAt"].is_null()).take(2).count() == 2;
        if h < bottom + if pager && w >= 106. { 68. } else { 35. } {
            return None;
        }
        let id = key(node).to_owned();
        let (label_key, label_tip, tip, blocked) = if story {
            let action = if self.script_video(node) { "canvas.script.fromVideoAgain" } else { "canvas.script.breakdownAgain" };
            ("canvas.script.edited", t("canvas.script.edited"), t(action), false)
        } else {
            let value = self.refresh_fields(node, &stale);
            let fixed = (value["draft"]["videoEdit"].is_object() && self.inspector.video.is_none())
                || (value["draft"]["audio"].is_object() && self.inspector.audio.is_none());
            let issue = if self.in_run(&id) {
                Some(t("canvas.run.locked"))
            } else if fixed {
                None
            } else {
                self.run_blocked(node, &value, &[], cx).or_else(|| self.credit_issue(std::iter::once(&value), cx))
            };
            let blocked = issue.is_some();
            let tip = issue.unwrap_or_else(|| {
                let action = t("canvas.stale.refresh");
                self.quote_label(&value, cx).map(|price| format!("{action} · {price}")).unwrap_or(action)
            });
            ("canvas.stale.label", self.stale_label(&stale), tip, blocked)
        };
        let pending = self
            .inspector
            .active
            .iter()
            .chain(&self.inspector.held)
            .any(|edit| edit.matches(node) && (edit.modified() || edit.save_error.is_some()));
        let enabled = !self.busy && !self.loading && !self.in_run(&id) && !self.working(&id) && (!blocked || pending);
        let button = div()
            .id("stale-refresh")
            .size(px(28.))
            .rounded(px(9.))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(tooltip::text(tip))
            .when(enabled, |el| el.wash(p.on_image.opacity(0.16)))
            .child(icon("sync", 16, p.on_image))
            .when(!enabled, |s| s.opacity(0.48))
            .when(enabled, |s| {
                s.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                    if story {
                        if let Some(node) = this.node(&id).filter(|node| story_edited(node)).cloned() {
                            this.select(vec![id.clone()], cx);
                            this.bind_editor(&node, window, cx);
                            this.generate_selected(cx);
                        }
                    } else if pending {
                        this.reveal(id.clone(), window, cx);
                    } else {
                        this.plan_nodes(vec![id.clone()], cx);
                    }
                }))
            });
        let label = div()
            .id("stale-source")
            .pl(px(10.))
            .pr(px(4.))
            .h_full()
            .h_flex()
            .gap(px(6.))
            .items_center()
            .tooltip(tooltip::text(label_tip))
            .child(div().size(px(7.)).rounded_full().flex_none().bg(rgb(0xf8be4a)))
            .when(w >= 200., |s| s.child(div().max_w(px(w - 82.)).truncate().t_caption().child(t(label_key))));
        Some(
            div()
                .absolute()
                .left(px(7.))
                .bottom(px(bottom))
                .h(px(28.))
                .h_flex()
                .items_center()
                .rounded(px(9.))
                .bg(p.overlay_image)
                .text_color(p.on_image)
                .occlude()
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(label)
                .child(button)
                .into_any_element(),
        )
    }
}
