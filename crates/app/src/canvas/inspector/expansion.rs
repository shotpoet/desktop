//! 将角色、场景和分镜展开为草稿，展开设置只用于新草稿

use super::controls::{label, section};
use super::*;
use crate::canvas::layout::key;
use crate::ui::tooltip;

const GROUPS: [&str; 3] = ["characters", "scenes", "shots"];
const LIMIT: usize = 100;

struct Plan {
    body: Value,
    count: usize,
    images: bool,
    videos: bool,
    media: &'static str,
    available: Vec<&'static str>,
}

impl Plan {
    fn missing(&self) -> Option<&'static str> {
        if self.images && string(&self.body["image"]["model"]).is_empty() {
            Some("common.image")
        } else if self.videos && string(&self.body["video"]["model"]).is_empty() {
            Some("common.video")
        } else {
            None
        }
    }

    fn video_inputs(&self) -> Value {
        if self.media == "both" { json!([{"role":"start"}]) } else { Value::Null }
    }
}

impl Edit {
    fn included(&self, id: &str) -> bool {
        self.selected_parts.as_ref().is_none_or(|selected| selected.contains(id))
    }

    // 手动选择以后只展开勾选过的行，队友在协作期间新增的行不自动加入
    fn choose_parts(&mut self, ids: &[String], include: bool) {
        let parts = self.selected_parts.get_or_insert_with(|| {
            GROUPS.iter().flat_map(|&field| array(&self.value["script"][field])).map(|item| string(&item["id"]).to_owned()).collect()
        });
        for id in ids {
            if include {
                parts.insert(id.clone());
            } else {
                parts.remove(id);
            }
        }
    }
}

fn detail(item: &Value, index: usize) -> (String, String) {
    let name = string(&item["name"]);
    let note = [&item["action"], &item["prompt"], &item["image"], &item["video"], &item["dialogue"]]
        .into_iter()
        .map(string)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    let title = if name.is_empty() { format!("{}. {}", index + 1, note.first().copied().unwrap_or_default()) } else { name.to_owned() };
    (title, note.join("\n"))
}

impl Canvas {
    fn expansion_plan(&self, edit: &Edit, cx: &App) -> Plan {
        let models = &self.store.read(cx).acct.models;
        let draft = |kind: &str| {
            let mut value = edit.expansion_models.get(kind).cloned().unwrap_or_else(|| self.default_draft(kind, cx));
            if params::model(&value, models).is_none() {
                value["model"] = json!("");
            }
            value
        };
        let image = draft("image");
        let video = draft("video");
        let available = match (string(&image["model"]).is_empty(), string(&video["model"]).is_empty()) {
            (false, false) => vec!["both", "stills", "clips"],
            (true, false) => vec!["clips"],
            _ => vec!["stills"],
        };
        let media = if available.contains(&edit.media) { edit.media } else { available[0] };
        let mut body = json!({
            "stills":media != "clips","clips":media != "stills","image":image,"video":video,
            "titles":GROUPS.map(|field|t(&format!("canvas.script.{field}")))
        });
        for field in GROUPS {
            let ids: Vec<_> =
                array(&edit.value["script"][field]).iter().map(|item| string(&item["id"])).filter(|id| edit.included(id)).collect();
            body[field] = json!(ids);
        }
        let elements = array(&body["characters"]).len() + array(&body["scenes"]).len();
        let shots = array(&body["shots"]).len();
        let images = elements > 0 || (shots > 0 && media != "clips");
        let videos = shots > 0 && media != "stills";
        let count = elements + shots * if media == "both" { 2 } else { 1 };
        let mut plan = Plan { body, count, images, videos, media, available };
        let inputs = plan.video_inputs();
        params::normalize(&mut plan.body["image"], &Value::Null, models);
        params::normalize(&mut plan.body["video"], &inputs, models);
        plan
    }

    pub(super) fn expansion_option(&mut self, id: &str, value: Value, cx: &mut Context<Self>) {
        let Some((kind, field)) = id.split_once('.') else { return };
        let Some(edit) = self.inspector.active.as_ref().filter(|e| e.kind == "script") else { return };
        if !self.owner()
            || !matches!(
                (kind, field),
                ("image" | "video", "model" | "resolution" | "ratio" | "quality" | "outputs")
                    | ("image", "transparent")
                    | ("video", "sound")
            )
        {
            return;
        }
        let mut spec = self.expansion_plan(edit, cx).body[kind].clone();
        spec[field] = value;
        self.inspector.active.as_mut().unwrap().expansion_models.insert(kind.to_owned(), spec);
        cx.notify();
    }

    fn expansion_rows(&self, script: &Value, edit: &Edit, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let editor = edit.editor.entity_id();
        let mut rows = div().id("script-expansion-list").v_flex().flex_none().max_h(px(208.)).overflow_y_scroll();
        for field in GROUPS {
            let items = array(&script[field]);
            if items.is_empty() {
                continue;
            }
            let ids: Vec<_> = items.iter().map(|item| string(&item["id"]).to_owned()).collect();
            let chosen = ids.iter().filter(|id| edit.included(id)).count();
            let all = chosen == items.len();
            let check = if all {
                "checkbox-checked"
            } else if chosen == 0 {
                "checkbox"
            } else {
                "minus"
            };
            rows = rows.child(
                div()
                    .id(field)
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .gap(px(6.))
                    .h(px(28.))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(|s| s.bg(p.surface_hover))
                    .child(icon(check, 16, if chosen > 0 { p.accent } else { p.secondary }))
                    .child(div().t_body_strong().child(t(&format!("canvas.script.{field}"))))
                    .child(label(format!("{chosen} / {}", items.len()), p))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(edit) = this.inspector.active.as_mut().filter(|e| e.editor.entity_id() == editor) {
                            edit.choose_parts(&ids, !all);
                            cx.notify();
                        }
                    })),
            );
            for (i, item) in items.iter().enumerate() {
                let id = string(&item["id"]).to_owned();
                let checked = edit.included(&id);
                let (title, note) = detail(item, i);
                rows = rows.child(
                    div()
                        .id((field, i))
                        .h_flex()
                        .items_center()
                        .flex_none()
                        .pl(px(12.))
                        .gap(px(6.))
                        .h(px(26.))
                        .cursor_pointer()
                        .rounded(px(6.))
                        .hover(|s| s.bg(p.surface_hover))
                        .child(icon(
                            if checked { "checkbox-checked" } else { "checkbox" },
                            16,
                            if checked { p.accent } else { p.secondary },
                        ))
                        .child(div().min_w_0().truncate().t_small().child(title.clone()))
                        .when(field != "shots", |d| {
                            d.child(div().flex_1().min_w_0().truncate().t_caption().text_color(p.tertiary).child(note.clone()))
                        })
                        .tooltip(tooltip::text(if note.is_empty() { title } else { note }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(edit) = this.inspector.active.as_mut().filter(|e| e.editor.entity_id() == editor) {
                                edit.choose_parts(std::slice::from_ref(&id), !checked);
                                cx.notify();
                            }
                        })),
                );
            }
        }
        rows
    }

    pub(super) fn script_expansion(&self, script: &Value, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let plan = self.expansion_plan(edit, cx);
        let choices = plan.available.iter().map(|k| (t(&format!("canvas.script.{k}")), json!(k))).collect();
        let mut block =
            section().child(div().t_body_strong().child(t("canvas.script.expand"))).child(self.expansion_rows(script, edit, cx));
        if !array(&script["shots"]).is_empty() {
            block = block.child(self.pick("media", t("canvas.script.media"), &json!(plan.media), choices, cx));
        }
        for (kind, show, inputs) in [("image", plan.images, Value::Null), ("video", plan.videos, plan.video_inputs())] {
            if show && !string(&plan.body[kind]["model"]).is_empty() {
                block = block.child(div().t_body_strong().child(t(&format!("common.{kind}")))).child(self.spec_controls(
                    &plan.body[kind],
                    &inputs,
                    true,
                    None,
                    cx,
                ));
            }
        }
        let warning = if plan.count > LIMIT {
            Some(t_with("canvas.script.tooMany", &[("max", LIMIT.to_string())]))
        } else {
            plan.missing().map(|kind| t_with("canvasExpand.missing", &[("kind", t(kind))]))
        };
        let disabled = warning.is_some()
            || plan.count == 0
            || self.busy
            || self.loading
            || self.failed
            || self.in_run(&edit.key)
            || edit.save_error.is_some()
            || edit.too_long();
        let editor = edit.editor.entity_id();
        let before = script.clone();
        block
            .child(
                div()
                    .t_caption()
                    .text_color(if warning.is_some() { p.warning } else { p.secondary })
                    .child(warning.unwrap_or_else(|| t("canvas.script.note"))),
            )
            .child(
                button::dark("canvas-expand-script", t_with("canvas.script.add", &[("count", plan.count.to_string())]))
                    .busy(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(current) = this.inspector.active.as_ref().filter(|e| e.editor.entity_id() == editor) else { return };
                        if !this.owner()
                            || disabled
                            || this.busy
                            || this.loading
                            || this.failed
                            || this.in_run(&current.key)
                            || current.composing(cx)
                            || this.inspector.sheet.as_ref().is_some_and(|sheet| sheet.composing(cx))
                            || current.save_error.is_some()
                            || current.too_long()
                            || this.selected.len() != 1
                            || this.selected[0] != current.key
                            || !this.node(&current.key).is_some_and(|node| current.matches(node))
                            || current.value["script"] != before
                            || this.expansion_plan(current, cx).body != plan.body
                        {
                            return toast::error(cx, t("canvasExpand.changed"));
                        }
                        this.focus.focus(window, cx);
                        this.save_and_send(Method::POST, "expand", plan.body.clone(), cx);
                    })),
            )
    }

    pub(in crate::canvas) fn expansion_created(&mut self, source: &str, reply: &Value, cx: &mut Context<Self>) {
        let added = array(&reply["nodes"]);
        if added.is_empty() || added.iter().any(|n| key(n).is_empty()) {
            return toast::error(cx, t("canvas.batch.failed"));
        }
        let focused = self.selected.len() == 1
            && self.selected[0] == source
            && !self.inspector.sheet.as_ref().is_some_and(|sheet| sheet.composing(cx))
            && self.inspector.active.as_ref().is_none_or(|edit| edit.key == source && !edit.keep() && !edit.composing(cx));
        for frame in array(&reply["frames"]) {
            if !self.frames.iter().any(|existing| key(existing) == key(frame)) {
                self.frames.push(frame.clone());
            }
        }
        for node in added {
            if self.node(key(node)).is_none() {
                self.merge_node(node.clone());
            }
        }
        self.relayout();
        if focused {
            self.inspector.sheet = None;
            self.inspector.menu = None;
            self.select(added.iter().map(|n| key(n).to_owned()).collect(), cx);
            self.fit(true);
            self.viewport_changed(cx);
        }
    }
}
