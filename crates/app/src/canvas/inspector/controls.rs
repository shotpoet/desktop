//! 生成参数、来源角色与引用

use super::super::edges::Wire;
use super::super::layout::{Rect, media};
use super::super::results::Source;
use super::*;
use shotpoet_core::api::models::InputMode;

pub(super) fn label(text: String, p: Palette) -> Div {
    div().flex_none().t_caption().text_color(p.secondary).child(text)
}

pub(super) fn section() -> Div {
    div().w_full().flex_none().v_flex().gap(px(8.))
}

pub(super) fn options(values: &[String]) -> Vec<(String, Value)> {
    values.iter().map(|v| (v.clone(), json!(v))).collect()
}

pub(super) fn seconds(values: impl IntoIterator<Item = i64>) -> Vec<(String, Value)> {
    values.into_iter().map(|n| (t_with("composer.seconds", &[("seconds", n.to_string())]), json!(n))).collect()
}

pub(super) fn toggle() -> Vec<(String, Value)> {
    vec![(t("composer.on"), json!(true)), (t("composer.off"), json!(false))]
}

pub(in crate::canvas) fn quality_label(value: &str) -> String {
    match value {
        "max" | "xhigh" | "high" | "medium" | "low" => t(&format!("composer.quality.{value}")),
        _ => value.to_owned(),
    }
}

pub(super) fn source_name(source: &Value, output: Option<&Value>, index: usize) -> String {
    source["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| output.and_then(crate::canvas::edit::display_name))
        .or_else(|| crate::canvas::edit::custom_title(source))
        .or_else(|| source["text"].as_str().filter(|s| !s.trim().is_empty()))
        .map(|s| s.chars().take(26).collect::<String>())
        .unwrap_or_else(|| {
            let kind = match media(source) {
                "text" => t("canvas.labels.text"),
                "script" => t("canvas.labels.script"),
                other => t(&format!("common.{other}")),
            };
            format!("{} {}", kind, index + 1)
        })
}

// 选择模型、用途或输入时会重算其他规格，分辨率也会限制比例、质量和时长
fn parameter_state(id: &str, value: &Value) -> Vec<Value> {
    let draft = &value["draft"];
    let rewires = id.starts_with("input-") || id.starts_with("result-") || id == "operation";
    let mut fields = vec![value["inputs"].clone()];
    fields.extend(["kind", "model", "subjects", "videoEdit", "audio", id].map(|k| draft[k].clone()));
    if rewires || id == "model" {
        fields.extend(["resolution", "ratio", "quality", "duration", "sound", "transparent", "outputs"].map(|k| draft[k].clone()));
    } else if matches!(id, "resolution" | "preview") {
        fields.push(draft["resolution"].clone());
        fields.extend(["ratio", "quality", "duration"].map(|k| draft[k].clone()));
    } else if matches!(id, "ratio" | "quality" | "duration") {
        fields.push(draft["resolution"].clone());
    }
    if rewires {
        fields.push(draft["prompt"].clone());
    }
    fields
}

impl Canvas {
    pub(super) fn pick(&self, id: &str, title: String, value: &Value, choices: Vec<(String, Value)>, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let text = choices.iter().find(|(_, v)| v == value).map(|(label, _)| label.clone()).unwrap_or_else(|| {
            if value.is_boolean() {
                t(if value == true { "composer.on" } else { "composer.off" })
            } else if let Some(v) = value.as_str().filter(|v| !v.is_empty()) {
                v.to_owned()
            } else {
                "—".to_owned()
            }
        });
        let enabled = !self.read_only && !choices.is_empty();
        let bounds = BoundsCell::default();
        let id = id.to_owned();
        let current = value.clone();
        div()
            .w_full()
            .h_flex()
            .gap(px(8.))
            .items_center()
            .flex_none()
            .child(div().flex_1().min_w_0().truncate().t_small().text_color(p.secondary).child(title))
            .child(
                div()
                    .id(SharedString::from(format!("canvas-spec-{id}")))
                    .relative()
                    .child(bounds.track())
                    .w(px(158.))
                    .h(px(30.))
                    .px(px(10.))
                    .rounded(px(9.))
                    .bg(p.background)
                    .t_small()
                    .text_color(p.primary)
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().truncate().child(text))
                    .when(enabled, |row| {
                        row.child(icon("chevron-down", 14, p.secondary)).cursor_pointer().hover(|s| s.bg(p.surface_hover)).on_click(
                            cx.listener(move |this, _, window, cx| {
                                if id == "audio.voice" {
                                    return this.open_voices(bounds.get(), window, cx);
                                }
                                this.parameter_menu(&id, &current, &choices, bounds.get(), window, cx);
                            }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn result_source(&self, id: &str, edit: &Edit) -> Option<Source> {
        let index = id.strip_prefix("result-")?.parse::<usize>().ok()?;
        Source::for_input(self.node(string(&edit.value["inputs"][index]["node"]))?)
    }

    pub(super) fn parameter_menu(
        &mut self,
        id: &str,
        current: &Value,
        choices: &[(String, Value)],
        at: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(edit) = &self.inspector.active else { return };
        let editor = edit.editor.entity_id();
        let before = std::rc::Rc::new((parameter_state(id, &edit.value), self.result_source(id, edit)));
        let portrait = (id == "videoEdit.authorized").then(|| self.portrait_source(edit)).flatten();
        let entries = choices
            .iter()
            .map(|(title, value)| {
                let selected = value == current;
                let target = cx.weak_entity();
                let id = id.to_owned();
                let choice = value.clone();
                let before = before.clone();
                let portrait = portrait.clone();
                menu::Entry::Item(
                    menu::Item::new(title.clone(), move |window, cx| {
                        let _ = target.update(cx, |this, cx| {
                            let Some(edit) = this.inspector.active.as_ref().filter(|e| e.editor.entity_id() == editor) else { return };
                            if parameter_state(&id, &edit.value) != before.0
                                || this.result_source(&id, edit) != before.1
                                || (id == "videoEdit.authorized"
                                    && choice == true
                                    && (portrait.is_none() || portrait != this.portrait_source(edit)))
                            {
                                toast::error(cx, t("canvas.history.changed"));
                                return;
                            }
                            this.choose_parameter(&id, choice.clone(), window, cx);
                            if id == "videoEdit.authorized"
                                && let Some(edit) = this.inspector.active.as_mut()
                            {
                                edit.portrait = if choice == true { portrait.clone() } else { None };
                            }
                        });
                    })
                    .checked(selected),
                )
            })
            .collect();
        let menu = cx.new(|_| MenuView::new(entries, 248.).max_height(320.));
        self.show_inspector_menu(at, menu, window, cx);
    }

    pub(in crate::canvas) fn show_inspector_menu(
        &mut self,
        at: Bounds<Pixels>,
        menu: Entity<MenuView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let sub = cx.subscribe_in(&menu, window, |this, source, _, window, cx| {
            if !this.inspector.menu.as_ref().is_some_and(|(_, open, _)| open == source) {
                return;
            }
            this.inspector.menu = None;
            this.refocus(window, cx);
            cx.notify();
        });
        self.inspector.menu_place = None;
        self.inspector.menu = Some((at, menu, sub));
        cx.notify();
    }

    pub(in crate::canvas) fn edge_inputs<'a>(&'a self, node: &'a Value) -> &'a [Value] {
        if let Some(edit) = self.inspector.active.iter().chain(&self.inspector.held).find(|e| {
            matches!(e.kind.as_str(), "draft" | "generation")
                && e.matches(node)
                && e.save_error.is_none()
                && (e.saving > 0 || e.value["inputs"] != e.base["inputs"])
        }) {
            return array(&edit.value["inputs"]);
        }
        array(&node["inputs"])
    }

    pub(in crate::canvas) fn can_edit_edges(&self) -> bool {
        !self.read_only
            && !self.closing
            && !self.hand
            && !self.space
            && !self.commenting()
            && self.drag.is_none()
            && self.inspector.inline.is_none()
            && self.inspector.menu.is_none()
    }

    // 按来源、角色和结果序号重新定位，队友调整输入顺序后仍然剪断选中的那一项
    pub(in crate::canvas) fn cut_edge_input(&mut self, wire: &Wire, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_edit_edges() {
            return;
        }
        if self.in_run(&wire.target) {
            return toast::error(cx, t("canvas.run.locked"));
        }
        let Some(node) =
            self.node(&wire.target).filter(|n| n["kind"] == "draft" && self.edge_inputs(n).iter().any(|i| wire.matches(i))).cloned()
        else {
            return toast::error(cx, t("canvas.draft.conflict"));
        };
        self.flush_inspector(cx);
        self.focus.focus(window, cx);
        self.bind_editor(&node, window, cx);
        let Some(edit) = self.inspector.active.as_ref().filter(|e| e.matches(&node) && e.save_error.is_none() && !e.composing(cx)) else {
            return toast::error(cx, t("canvas.draft.conflict"));
        };
        let Some(index) = array(&edit.value["inputs"]).iter().position(|item| wire.matches(item)) else {
            return toast::error(cx, t("canvas.draft.conflict"));
        };
        self.choose_parameter(&format!("input-{index}"), json!("remove"), window, cx);
        self.flush_inspector(cx);
    }

    pub(in crate::canvas) fn edit_edge(
        &mut self,
        target: &str,
        index: usize,
        expected: &Value,
        at: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.can_edit_edges() || self.in_run(target) {
            return;
        }
        let Some(node) = self.node(target).filter(|n| n["kind"] == "draft").cloned() else { return };
        self.select(vec![target.to_owned()], cx);
        self.focus.focus(window, cx);
        self.bind_editor(&node, window, cx);
        let Some(edit) = self.inspector.active.as_ref().filter(|edit| edit.matches(&node)) else { return };
        if edit.save_error.is_some() || edit.value["inputs"][index] != *expected {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        let Some(source) = self.node(string(&expected["node"])) else { return };
        let roles = self.input_roles(edit, expected, source, cx);
        self.parameter_menu(&format!("input-{index}"), &expected["role"], &roles, at, window, cx);
    }

    pub(in crate::canvas) fn drop_input(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.choose_parameter(&format!("input-{index}"), json!("remove"), window, cx);
        self.flush_inspector(cx);
    }

    /// 调换视频草稿的首帧与尾帧
    pub(in crate::canvas) fn swap_frames(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node(id).cloned() else { return };
        self.focus.focus(window, cx);
        self.select(vec![id.to_owned()], cx);
        self.bind_selected(&node, window, cx);
        let Some(edit) = self.inspector.active.as_ref().filter(|edit| edit.matches(&node) && edit.save_error.is_none()) else { return };
        let mut value = edit.value.clone();
        for input in value["inputs"].as_array_mut().into_iter().flatten() {
            let role = match input["role"].as_str() {
                Some("start") => "end",
                Some("end") => "start",
                _ => continue,
            };
            input["role"] = json!(role);
        }
        self.normalize_draft(&mut value, cx);
        self.set_parameters(value, false, false, window, cx);
        self.flush_inspector(cx);
    }

    pub(super) fn choose_parameter(&mut self, id: &str, choice: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if self.read_only || self.in_run(&edit.key) || edit.save_error.is_some() {
            return;
        }
        if let Some(field) = id.strip_prefix("expand.") {
            return self.expansion_option(field, choice, cx);
        }
        if id == "media" {
            self.inspector.active.as_mut().unwrap().media = match string(&choice) {
                "stills" => "stills",
                "clips" => "clips",
                _ => "both",
            };
            cx.notify();
            return;
        }
        if (id.starts_with("input-") || id.starts_with("result-"))
            && !self.node(&edit.key).is_some_and(|n| edit.matches(n) && self.accepts_inputs(n))
        {
            return;
        }
        let mut value = edit.value.clone();
        let mut reset_text = false;
        let mut reset_extra = false;
        let preview = (id == "preview").then_some(choice == true);
        if let Some(index) = id.strip_prefix("result-").and_then(|s| s.parse::<usize>().ok()) {
            if value["inputs"][index].is_null() || value["inputs"][index]["index"] == choice {
                return;
            }
            value["inputs"][index]["index"] = choice;
            if value["draft"]["videoEdit"].is_object() {
                value["draft"]["videoEdit"]["authorized"] = json!(false);
            }
        } else if let Some(index) = id.strip_prefix("input-").and_then(|s| s.parse::<usize>().ok()) {
            let before = array(&value["inputs"]).to_vec();
            if index >= before.len() || before[index]["role"] == choice {
                return;
            }
            if choice == "remove" {
                value["inputs"].as_array_mut().unwrap().remove(index);
            } else {
                if choice == "start" || choice == "end" {
                    for item in value["inputs"].as_array_mut().unwrap() {
                        if item["role"] == choice {
                            item["role"] = json!("ref");
                        }
                    }
                }
                if matches!(choice.as_str(), Some("start" | "end" | "video")) && value["draft"]["kind"] == "image" {
                    let prompt = value["draft"]["prompt"].clone();
                    value["draft"] = self.default_draft("video", cx);
                    value["draft"]["prompt"] = prompt;
                }
                value["inputs"][index]["role"] = choice;
            }
            if before[index]["role"] == "start"
                && value["draft"]["kind"] == "video"
                && let Some(next) = value["inputs"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|i| i["role"] == "ref" && (i["node"] != before[index]["node"] || i["index"] != before[index]["index"]))
            {
                next["role"] = json!("start");
            }
            let next = array(&value["inputs"]).to_vec();
            prompt::remap(&mut value["draft"]["prompt"], &before, &next);
            if value["draft"]["videoEdit"].is_object() {
                value["draft"]["videoEdit"]["authorized"] = json!(false);
            }
            reset_text = true;
        } else if id == "operation" {
            let draft = &mut value["draft"];
            let operation = string(&choice);
            let key = if draft["kind"] == "audio" { "audio" } else { "videoEdit" };
            if draft[key]["operation"] == choice || (operation == "normal" && draft[key].is_null()) {
                return;
            }
            if operation == "normal" {
                let prompt = draft["prompt"].clone();
                *draft = self.default_draft("video", cx);
                draft["prompt"] = prompt;
            } else {
                let prompt = draft["prompt"].clone();
                *draft = json!({"kind":draft["kind"],"model":"","prompt":prompt,"outputs":1,(key):{"operation":operation}});
            }
            wiring::filter_inputs(&mut value);
            reset_text = true;
            reset_extra = true;
        } else if let Some((root, key)) = id.split_once('.') {
            if id == "videoEdit.direction" && value["draft"][root][key] != choice {
                fixed::remove(&mut value["draft"][root], "at");
            }
            value["draft"][root][key] = choice;
        } else if id == "preview" {
            if preview == Some(true) {
                value["draft"]["resolution"] = json!(direct::PREVIEW);
            }
        } else {
            value["draft"][id] = choice;
        }
        if id == "model" && edit.value["draft"]["model"] != value["draft"]["model"] {
            if value["draft"]["videoEdit"].is_object() {
                self.fit_video_model(&mut value);
            }
            self.remember_fixed_model(&value["draft"]);
        }
        reset_extra |= id == "model" && value["draft"]["audio"].is_object();
        if id != "outputs" {
            self.normalize_draft(&mut value, cx);
        }
        let picked =
            matches!(id, "model" | "ratio" | "resolution" | "quality" | "duration" | "sound" | "transparent" | "outputs" | "preview")
                && value["draft"]["audio"].is_null()
                && value["draft"]["videoEdit"].is_null();
        if picked {
            self.store.update(cx, |store, _| store.remember_choice(&value["draft"]));
        }
        self.set_parameters(value, reset_text, reset_extra, window, cx);
        if let Some(on) = preview {
            self.set_preview(on);
        }
    }

    pub(super) fn set_parameters(
        &mut self,
        mut value: Value,
        reset_text: bool,
        reset_extra: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let before = self.inspector.active.as_ref().and_then(|edit| self.offers_sound(&edit.value["draft"]));
        if before == Some(false) && self.offers_sound(&value["draft"]) == Some(true) {
            value["draft"]["videoEdit"]["keepAudio"] = json!(true);
        }
        let edit = self.inspector.active.as_mut().unwrap();
        wiring::clear_replaced_points(array(&edit.value["inputs"]), &mut value);
        edit.value = value;
        if reset_text {
            edit.editor.update(cx, |state, cx| state.set_value(display_prompt(&edit.value), window, cx));
        }
        if reset_extra {
            let audio = string(&edit.value["draft"]["audio"][audio_key(&edit.value)]).to_owned();
            edit.audio_input.update(cx, |state, cx| state.set_value(audio, window, cx));
        }
        self.schedule_save(cx);
    }

    // `preview` 为样片预览的开关状态，型号不支持时为空
    pub(super) fn spec_controls(&self, draft: &Value, inputs: &Value, expansion: bool, preview: Option<bool>, cx: &Context<Self>) -> Div {
        let pick = |field: &str, title: String, value: &Value, choices| {
            if expansion {
                self.pick(&format!("expand.{}.{field}", string(&draft["kind"])), title, value, choices, cx)
            } else {
                self.pick(field, title, value, choices, cx)
            }
        };
        let models = &self.store.read(cx).acct.models;
        let names = models.iter().filter(|m| m.kind == params::kind(draft)).map(|m| (m.name.clone(), json!(m.id))).collect();
        let mut box_ = section().child(pick("model", t("common.model"), &draft["model"], names));
        let Some(model) = params::model(draft, models) else { return box_ };
        let caps = model.capabilities_of(Some(params::mode(draft, inputs)));
        let resolution = string(&draft["resolution"]);
        let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
        let qualities = model.qualities_of(resolution, caps);
        let durations = caps.duration_by_resolution.get(resolution).unwrap_or(&caps.durations);
        if !ratios.is_empty() {
            let ratios = ratios.iter().map(|r| (if r == "auto" { t("common.ratioAuto") } else { r.to_owned() }, json!(r))).collect();
            box_ = box_.child(pick("ratio", t("common.ratio"), &draft["ratio"], ratios));
        }
        let mut resolutions = options(&caps.resolutions);
        if preview == Some(true) {
            resolutions.retain(|(_, value)| value == direct::PREVIEW);
        }
        box_ = box_.child(pick("resolution", t("common.resolution"), &draft["resolution"], resolutions));
        if let Some(on) = preview {
            box_ = box_
                .child(pick("preview", t("composer.draft.title"), &json!(on), toggle()))
                .child(label(t("composer.draft.hint"), cx.theme()));
        }
        if !qualities.is_empty() {
            let choices = qualities.iter().map(|q| (quality_label(q), json!(q))).collect();
            box_ = box_.child(pick("quality", t("common.quality"), &draft["quality"], choices));
        }
        if draft["kind"] == "video" {
            if !expansion {
                box_ = box_.child(pick("duration", t("common.duration"), &draft["duration"], seconds(durations.iter().copied())));
            }
            if caps.sound == "optional" {
                box_ = box_.child(pick("sound", t("common.sound"), &json!(draft["sound"] == true), toggle()));
            }
        } else if caps.transparent {
            let choices = vec![(t("composer.background.opaque"), json!(false)), (t("composer.background.transparent"), json!(true))];
            box_ = box_.child(pick("transparent", t("composer.background.title"), &json!(draft["transparent"] == true), choices));
        }
        let counts = (1..=4).map(|n| (n.to_string(), json!(n))).collect();
        box_.child(pick("outputs", t("common.output"), &json!(draft["outputs"].as_u64().unwrap_or(1).max(1)), counts))
    }

    fn input_roles(&self, edit: &Edit, input: &Value, source: &Value, cx: &App) -> Vec<(String, Value)> {
        let value = &edit.value;
        let draft = &value["draft"];
        let inputs = array(&value["inputs"]);
        let video = draft["kind"] == "video";
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let default_video = self.default_draft("video", cx);
        let model = self.store.read(cx).model(string(if video { &draft["model"] } else { &default_video["model"] }));
        let resolved = self.input_source(input).map(|(s, _)| s).unwrap_or(source);
        let mut choices = vec![string(&input["role"])];
        if !fixed && matches!(media(resolved), "image" | "video") {
            let still = super::sources::matches_role(resolved, "ref", super::super::layout::output(resolved));
            choices.clear();
            if still && (!video || input["role"] != "start" || inputs.iter().any(|i| i["role"] == "ref")) {
                choices.push("ref");
            }
            if let Some(m) = model.filter(|_| video || edit.kind == "draft") {
                if still {
                    choices.push("start");
                    if m.capabilities_by_input.contains_key(&InputMode::Frames) || m.capabilities.end_frame {
                        choices.push("end");
                    }
                }
                if media(resolved) == "video" && m.capabilities_of(Some(InputMode::Video)).max_videos > 0 {
                    choices.push("video");
                }
            }
            if !choices.contains(&string(&input["role"])) {
                choices.push(string(&input["role"]));
            }
        }
        choices.push("remove");
        choices.iter().map(|role| (t(&format!("canvas.edges.menu.{role}")), json!(role))).collect()
    }

    pub(super) fn inputs_panel(&self, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let inputs = array(&edit.value["inputs"]);
        let draft = &edit.value["draft"];
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let mut block = section().child(label(t("canvas.audio.sources"), p));
        for (i, input) in inputs.iter().enumerate() {
            let Some(source) = self.node(string(&input["node"])) else { continue };
            let name = source_name(source, self.input_source(input).map(|(_, out)| out), i);
            if self.boxes.contains_key(string(&input["node"])) {
                let id = string(&input["node"]).to_owned();
                block = block.child(
                    div()
                        .id(("source-link", i))
                        .h_flex()
                        .gap(px(6.))
                        .items_center()
                        .cursor_pointer()
                        .text_color(p.accent)
                        .child(icon("zoom-focus", 14, p.accent))
                        .child(div().flex_1().min_w_0().truncate().t_small().child(name.clone()))
                        .on_click(cx.listener(move |this, _, window, cx| this.reveal(id.clone(), window, cx))),
                );
            }
            if !self.node(&edit.key).is_some_and(|n| self.accepts_inputs(n)) || (edit.kind == "generation" && input["role"] == "prompt") {
                block =
                    block.child(div().h_flex().gap(px(8.)).child(label(t(&format!("canvas.edges.menu.{}", string(&input["role"]))), p)));
                continue;
            }
            let roles = self.input_roles(edit, input, source, cx);
            let mut row = div().h_flex().items_center().gap(px(6.));
            if !fixed && let Some(part) = prompt::mention(inputs, i, &name) {
                let editor = edit.editor.clone();
                row = row.child(
                    div()
                        .id(("insert-reference", i))
                        .flex_none()
                        .cursor_pointer()
                        .rounded(px(7.))
                        .p(px(4.))
                        .t_body_strong()
                        .text_color(p.accent)
                        .hover(|s| s.bg(p.surface_hover))
                        .child("@")
                        .on_click(move |_, window, cx| {
                            editor.update(cx, |state, cx| {
                                let at = state.cursor();
                                state.focus(window, cx);
                                let _ = state.replace_range_with_token(at..at, prompt::as_token(&part), window, cx);
                            })
                        }),
                );
            }
            block = block.child(row.child(div().min_w_0().flex_1().child(self.pick(
                &format!("input-{i}"),
                if self.boxes.contains_key(string(&input["node"])) { t("canvas.menu.useAs") } else { name },
                &input["role"],
                roles,
                cx,
            ))));
            if let Some(results) = Source::for_input(source) {
                let choices = results.input_choices(source, inputs, i);
                block = block.child(self.pick(&format!("result-{i}"), t("canvas.results.title"), &input["index"], choices, cx));
            }
        }
        if let Some(ratio) = self.frame_ratio(&edit.value, cx) {
            block = block.child(
                button::outline("match-first-frame", t("canvas.menu.matchFrame"))
                    .small()
                    .on_click(cx.listener(move |this, _, window, cx| this.choose_parameter("ratio", json!(ratio), window, cx))),
            );
        }
        block
    }

    pub(in crate::canvas) fn frame_ratio(&self, value: &Value, cx: &App) -> Option<String> {
        let draft = &value["draft"];
        if draft["kind"] != "video" || draft["videoEdit"].is_object() {
            return None;
        }
        let first = array(&value["inputs"]).iter().find(|i| i["role"] == "start")?;
        let (source, result) = self.input_source(first)?;
        let aspect = if let (Some(w), Some(h)) = (result["width"].as_f64(), result["height"].as_f64()) {
            w / h
        } else {
            let rect = Rect::from_node(source);
            (rect.w / rect.h) as f64
        };
        if aspect <= 0. || !aspect.is_finite() {
            return None;
        }
        let caps = self.store.read(cx).model(string(&draft["model"]))?.capabilities_of(Some(params::mode(draft, &value["inputs"])));
        let ratios = caps.ratios_by_resolution.get(string(&draft["resolution"])).unwrap_or(&caps.ratios);
        let best = ratios
            .iter()
            .filter_map(|ratio| {
                let (w, h) = ratio.split_once(':')?;
                Some((ratio, (w.parse::<f64>().ok()? / h.parse::<f64>().ok()? / aspect).ln().abs()))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))?
            .0;
        (*best != draft["ratio"]).then(|| best.clone())
    }

    pub(in crate::canvas) fn match_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = self.inspector.active.as_ref().filter(|e| e.kind == "draft" && self.selected.contains(&e.key))
            && let Some(ratio) = self.frame_ratio(&edit.value, cx)
        {
            self.panel = None;
            self.choose_parameter("ratio", json!(ratio), window, cx);
        }
    }
}
