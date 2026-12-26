//! 生成参数、来源角色与引用

use super::super::layout::media;
use super::*;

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
                            cx.listener(move |this, _, _, cx| {
                                let entries = choices
                                    .iter()
                                    .map(|(title, value)| {
                                        let selected = *value == current;
                                        let target = cx.entity().downgrade();
                                        let id = id.clone();
                                        let value = value.clone();
                                        menu::Entry::Item(
                                            menu::Item::new(title.clone(), move |window, cx| {
                                                let _ = target.update(cx, |this, cx| this.choose_parameter(&id, value.clone(), window, cx));
                                            })
                                            .checked(selected),
                                        )
                                    })
                                    .collect();
                                let menu = cx.new(|_| MenuView::new(entries, 248.).max_height(320.));
                                let sub = cx.subscribe(&menu, |this, _, _, cx| {
                                    this.inspector.menu = None;
                                    cx.notify();
                                });
                                this.inspector.menu = Some((bounds.get(), menu, sub));
                                cx.notify();
                            }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn choose_parameter(&mut self, id: &str, choice: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if self.read_only {
            return;
        }
        match id {
            "version" => return self.save_and_send(Method::PUT, "version", json!({"generation":choice}), cx),
            "chosen" => {
                let path = format!("/api/canvas/nodes/{}", edit.key);
                self.flush_inspector(cx);
                self.send(Method::PATCH, path, json!({"chosen":choice,"layoutVersion":2}), cx);
                return;
            }
            "media" => {
                self.inspector.active.as_mut().unwrap().media = match string(&choice) {
                    "stills" => "stills",
                    "clips" => "clips",
                    _ => "both",
                };
                cx.notify();
                return;
            }
            "dialogue" => {
                self.inspector.active.as_mut().unwrap().dialogue = choice == true;
                cx.notify();
                return;
            }
            _ => {}
        }
        let mut value = edit.value.clone();
        let mut reset_text = false;
        let mut reset_extra = false;
        if let Some(index) = id.strip_prefix("input-").and_then(|s| s.parse::<usize>().ok()) {
            let before = array(&value["inputs"]).to_vec();
            if edit.kind != "draft" || index >= before.len() {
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
                value["inputs"][index]["role"] = choice;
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
            if operation == "normal" {
                let prompt = draft["prompt"].clone();
                *draft = self.default_draft("video", cx);
                draft["prompt"] = prompt;
            } else {
                let prompt = draft["prompt"].clone();
                *draft = json!({"kind":draft["kind"],"model":"","prompt":prompt,"outputs":1,(key):{"operation":operation}});
            }
            reset_extra = true;
        } else if let Some((root, key)) = id.split_once('.') {
            value["draft"][root][key] = choice;
        } else {
            value["draft"][id] = choice;
        }
        self.normalize_draft(&mut value, cx);
        let edit = self.inspector.active.as_mut().unwrap();
        edit.value = value;
        if reset_text {
            edit.editor.update(cx, |state, cx| state.set_value(display_prompt(&edit.value), window, cx));
        }
        if reset_extra {
            edit.audio_input.update(cx, |state, cx| state.set_value(String::new(), window, cx));
        }
        self.schedule_save(cx);
    }

    pub(super) fn visual_controls(&self, edit: &Edit, cx: &Context<Self>) -> Div {
        let value = &edit.value;
        let draft = &value["draft"];
        let models = &self.store.read(cx).acct.models;
        let names = models.iter().filter(|m| m.kind == params::kind(draft)).map(|m| (m.name.clone(), json!(m.id))).collect();
        let mut box_ = section().child(self.pick("model", t("common.model"), &draft["model"], names, cx));
        let Some(model) = params::model(draft, models) else { return box_ };
        let caps = model.capabilities_of(Some(params::mode(draft, &value["inputs"])));
        let resolution = string(&draft["resolution"]);
        let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
        let qualities = model.qualities_of(resolution, caps);
        let durations = caps.duration_by_resolution.get(resolution).unwrap_or(&caps.durations);
        if !ratios.is_empty() {
            let ratios = ratios.iter().map(|r| (if r == "auto" { t("common.ratioAuto") } else { r.to_owned() }, json!(r))).collect();
            box_ = box_.child(self.pick("ratio", t("common.ratio"), &draft["ratio"], ratios, cx));
        }
        box_ = box_.child(self.pick("resolution", t("common.resolution"), &draft["resolution"], options(&caps.resolutions), cx));
        if !qualities.is_empty() {
            let choices = qualities
                .iter()
                .map(|q| {
                    let label = match q.as_str() {
                        "max" | "xhigh" | "high" | "medium" | "low" => t(&format!("composer.quality.{q}")),
                        _ => q.clone(),
                    };
                    (label, json!(q))
                })
                .collect();
            box_ = box_.child(self.pick("quality", t("common.quality"), &draft["quality"], choices, cx));
        }
        if draft["kind"] == "video" {
            box_ = box_.child(self.pick("duration", t("common.duration"), &draft["duration"], seconds(durations.iter().copied()), cx));
            if caps.sound == "optional" {
                box_ = box_.child(self.pick("sound", t("common.sound"), &json!(draft["sound"] == true), toggle(), cx));
            }
        } else if caps.transparent {
            let choices = vec![(t("composer.background.opaque"), json!(false)), (t("composer.background.transparent"), json!(true))];
            box_ = box_.child(self.pick("transparent", t("composer.background.title"), &json!(draft["transparent"] == true), choices, cx));
        }
        let counts = (1..=4).map(|n| (n.to_string(), json!(n))).collect();
        box_.child(self.pick("outputs", t("common.output"), &json!(draft["outputs"].as_u64().unwrap_or(1).max(1)), counts, cx))
    }

    pub(super) fn inputs_panel(&self, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let inputs = array(&edit.value["inputs"]);
        let kind = string(&edit.value["draft"]["kind"]);
        let mut block = section().child(label(t("canvas.audio.sources"), p));
        for (i, input) in inputs.iter().enumerate() {
            let Some(source) = self.node(string(&input["node"])) else { continue };
            let name = [&source["name"], &source["upload"]["title"], &source["generation"]["title"], &source["text"]]
                .into_iter()
                .map(string)
                .find(|s| !s.trim().is_empty())
                .map(|s| s.chars().take(26).collect::<String>())
                .unwrap_or_else(|| {
                    format!(
                        "{} {}",
                        match media(source) {
                            "text" => t("canvas.labels.text"),
                            "script" => t("canvas.labels.script"),
                            other => t(&format!("common.{other}")),
                        },
                        i + 1
                    )
                });
            if edit.kind != "draft" || self.read_only {
                block = block.child(
                    div()
                        .h_flex()
                        .gap(px(8.))
                        .child(div().flex_1().min_w_0().truncate().t_small().child(name))
                        .child(label(t(&format!("canvas.edges.menu.{}", string(&input["role"]))), p)),
                );
                continue;
            }
            let choices: &[&str] = match media(source) {
                "text" | "script" => &["prompt", "remove"],
                "audio" => &["audio", "remove"],
                "video" if kind == "video" => &["video", "start", "end", "ref", "remove"],
                "video" => &["video", "remove"],
                _ if kind == "video" => &["ref", "start", "end", "remove"],
                _ => &["ref", "remove"],
            };
            let roles = choices.iter().map(|role| (t(&format!("canvas.edges.menu.{role}")), json!(role))).collect();
            let mut row = div().h_flex().items_center().gap(px(6.));
            if kind != "audio"
                && edit.value["draft"]["videoEdit"].is_null()
                && let Some(part) = prompt::mention(inputs, i, &name)
            {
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
            block =
                block.child(row.child(div().min_w_0().flex_1().child(self.pick(&format!("input-{i}"), name, &input["role"], roles, cx))));
        }
        block
    }
}
