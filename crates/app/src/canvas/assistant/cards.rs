use super::super::inspector;
use super::*;
use timeline::Target;

fn refine_label(data: &Value) -> String {
    let tool = data["tool"].as_str().unwrap_or_default();
    let label = match tool {
        "upscale" => t("canvas.chat.refine.upscale"),
        "layers" => t("canvasAgent.layers"),
        "cutout" | "erase" | "inpaint" | "outpaint" => t(&format!("common.refine.{tool}")),
        _ => tool.to_owned(),
    };
    let status = match data["status"].as_str() {
        Some("open") => "open",
        Some("opened") => "opened",
        Some("declined") => "declined",
        _ => "superseded",
    };
    t_with(&format!("canvas.chat.refine.{status}"), &[("tool", label)])
}

impl Canvas {
    pub(in crate::canvas) fn accept_agent_run(&mut self, expected: &Value, card: &Value, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx)
            || self.assistant.session().is_none()
            || key(expected).is_empty()
            || key(card) != key(expected)
            || card["target"] != "run"
            || !matches!(card["status"].as_str(), Some("running" | "done"))
        {
            return;
        }
        let chat = &mut self.assistant;
        if let Some(message) = chat
            .messages
            .iter_mut()
            .find(|m| m.kind == "confirmation" && m.content["target"] == "run" && pending(m) && m.content == *expected)
        {
            message.content = card.clone();
            chat.composer.keep_closed_replies(&chat.messages, cx);
            cx.notify();
        }
    }

    pub(in crate::canvas) fn current_run_card(&self, expected: &Value) -> bool {
        let chat = &self.assistant;
        chat.session().is_some()
            && !chat.failed
            && !chat.saving
            && chat
                .messages
                .iter()
                .any(|m| m.kind == "confirmation" && m.content["target"] == "run" && pending(m) && m.content == *expected)
    }

    fn decline_card(&mut self, key: String, run: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.saving || !self.agent_enabled(cx) {
            return;
        }
        self.assistant.composer.keep_decline(cx);
        let hint = if run { "canvas.chat.run.notNowPlaceholder" } else { "canvas.chat.refine.notNowPlaceholder" };
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t(hint)));
        cx.subscribe_in(&input, window, |this, source, event: &InputEvent, window, cx| {
            if let Some((key, input)) = &this.assistant.composer.decline
                && input == source
                && matches!(event, InputEvent::PressEnter { .. })
            {
                this.assistant_action(ChatAction::Decline(key.clone(), input.read(cx).value().trim().to_owned()), window, cx);
            }
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        self.assistant.composer.decline = Some((key, input));
        cx.notify();
    }

    pub(super) fn card_summary(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = &m.content;
        let (label, targets) = if m.kind == "question" {
            (t("agent.timeline.ask"), Vec::new())
        } else if data["target"] == "run" {
            let ids = array(&data["nodes"]);
            let label = match data["status"].as_str() {
                Some("open") => "canvas.chat.run.pending",
                Some("done") if data["stopped"] == true => "canvas.chat.run.stopped",
                Some("running" | "confirmed") => "canvas.chat.run.started",
                Some("superseded") => "canvas.chat.run.superseded",
                Some("stopped") => "canvas.chat.run.stopped",
                Some("declined") => "canvas.chat.run.notNow",
                _ => "canvas.chat.run.finished",
            };
            let count = data["started"].as_u64().unwrap_or(ids.len() as u64);
            let targets = ids.iter().filter_map(Value::as_str).filter(|id| !id.is_empty()).map(|id| Target::Node(id.to_owned())).collect();
            (t_with(label, &[("count", count.to_string())]), targets)
        } else {
            let node = data["node"].as_str().filter(|id| !id.is_empty()).map(|id| Target::Node(id.to_owned()));
            (refine_label(data), node.into_iter().collect())
        };
        let session = self.assistant.current.clone();
        div()
            .id(("chat-card-summary", m.seq as usize))
            .h_flex()
            .items_center()
            .gap(px(6.))
            .text_color(p.secondary)
            .when(pending(m), |d| d.py(px(6.)).t_caption())
            .child(div().min_w_0().flex_1().child(label))
            .when(!targets.is_empty(), |d| {
                d.child(icon("arrow-right", 14, p.secondary)).cursor_pointer().hover(move |style| style.text_color(p.accent)).on_click(
                    cx.listener(move |this, _, _, cx| {
                        if this.assistant.current == session {
                            this.locate_targets(targets.clone(), cx);
                        }
                    }),
                )
            })
            .into_any_element()
    }

    fn run_outputs(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let mut outputs = div().h_flex().flex_wrap().gap(px(6.));
        let mut shown = false;
        for (index, id) in array(&m.content["outputs"]).iter().filter_map(Value::as_str).enumerate() {
            let Some(node) = self.node(id).filter(|node| node["upload"]["output"]["pending"] != true) else { continue };
            let target = Target::Output(id.to_owned());
            let session = self.assistant.current.clone();
            outputs = outputs.child(
                div()
                    .id(SharedString::from(format!("chat-output-{}-{index}", m.seq)))
                    .size(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.surface_hover)
                    .cursor_pointer()
                    .hover(|s| s.opacity(0.9))
                    .tooltip(tooltip::text(self.assistant_node_name(id)))
                    .child(self.chat_thumbnail(node, true, p, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.assistant.current == session {
                            this.locate_targets(vec![target.clone()], cx);
                        }
                    })),
            );
            shown = true;
        }
        shown.then_some(outputs)
    }

    pub(super) fn assistant_card(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = &m.content;
        let key = data["key"].as_str().unwrap_or_default().to_owned();
        let open = data["status"] == "open" && !key.is_empty();
        let mut card = div().v_flex().gap(px(8.)).my(px(10.)).p(px(12.)).rounded(px(14.)).bg(p.background).t_body();
        if let Some(note) = data["note"].as_str().filter(|s| !s.is_empty()) {
            card = card.child(note.to_owned());
        }
        if m.kind == "question" {
            return self.question_card(card, m, key, open, p, cx);
        }
        let run = data["target"] == "run";
        let key2 = key.clone();
        let decline = if run { "canvas.chat.run.notNow" } else { "canvas.chat.refine.notNow" };
        let mut actions = div().h_flex().gap(px(6.)).flex_wrap().child(
            button::outline(("chat-decline", m.seq as usize), t(decline))
                .small()
                .disabled(self.assistant.saving)
                .on_click(cx.listener(move |this, _, window, cx| this.decline_card(key2.clone(), run, window, cx))),
        );
        if run {
            let ids = array(&data["nodes"]);
            if !open {
                card = card.child(self.card_summary(m, p, cx));
                if let Some(reason) = data["reason"].as_str().filter(|s| !s.is_empty()) {
                    card = card.child(div().t_caption().text_color(p.secondary).child(reason.to_owned()));
                }
                if data["status"] == "done" || data["results"].is_object() {
                    let counts =
                        ["succeeded", "failed", "skipped"].map(|k| (k, data["results"][k].as_u64().unwrap_or_default().to_string()));
                    let credits = &data["credits"];
                    let summary = credits["charged"]
                        .as_i64()
                        .filter(|n| *n >= 0)
                        .map(|charged| Self::credit_summary(charged, credits["refunded"].as_i64().unwrap_or_default()));
                    card = card.children(self.run_outputs(m, p, cx)).child(
                        div()
                            .v_flex()
                            .gap(px(4.))
                            .text_color(p.secondary)
                            .child(t_with("agent.cards.summaryCounts", &counts))
                            .children(summary.map(|line| div().t_caption().child(line))),
                    );
                }
                return card.into_any_element();
            }
            let members: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    let key = id.as_str()?;
                    let node = self.node(key)?;
                    let eligible = node["kind"] == "draft"
                        || (node["kind"] == "generation" && !inspector::tool(node) && array(&data["versions"]).contains(id));
                    (eligible && node["bypass"] != true).then(|| key.to_owned())
                })
                .collect();
            if members.is_empty() {
                card = card.child(div().text_color(p.warning).child(t("canvas.chat.run.unavailable")));
            } else {
                card = card.child(div().t_body_strong().child(t_with("canvas.chat.run.pending", &[("count", members.len().to_string())])));
                for (i, id) in members.iter().enumerate() {
                    let id = id.clone();
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("chat-quote-{}-{i}", m.seq)))
                            .t_caption()
                            .text_color(p.accent)
                            .cursor_pointer()
                            .child(self.assistant_node_name(&id))
                            .on_click(cx.listener(move |this, _, window, cx| this.reveal(id.clone(), window, cx))),
                    );
                }
                let expected = data.clone();
                actions = actions.child(
                    button::primary(("chat-run", m.seq as usize), t("canvas.chat.run.review"))
                        .small()
                        .disabled(self.assistant.saving || self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.request_agent_run(members.clone(), expected.clone(), cx))),
                );
            }
        } else if data["target"] == "refine" {
            let id = data["node"].as_str().unwrap_or_default().to_owned();
            let tool = data["tool"].as_str().unwrap_or_default().to_owned();
            let index = data["index"].as_u64();
            if open {
                card = card.child(div().t_body_strong().child(refine_label(data)));
            } else {
                card = card.child(self.card_summary(m, p, cx));
            }
            if self.boxes.contains_key(&id) {
                let target = id.clone();
                card = card.child(
                    button::outline(("chat-target", m.seq as usize), self.assistant_node_name(&id))
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| this.reveal(target.clone(), window, cx))),
                );
            }
            if open && self.boxes.contains_key(&id) && self.missing_agent_quote() {
                actions = actions.child(
                    button::outline(("chat-refine-retry", m.seq as usize), t("canvasRefine.retry"))
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.fetch_refinement(cx))),
                );
            } else if open
                && (data["index"].is_null() || index.is_some())
                && let Some(source) = self.agent_photo_source(&id, &tool, index)
            {
                let seq = m.seq;
                let expected = data.clone();
                actions = actions.child(
                    button::primary(("chat-refine", m.seq as usize), t("canvas.chat.refine.action"))
                        .small()
                        .disabled(self.assistant.saving || self.busy || self.fetching)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.agent_enabled(cx) || this.assistant.saving || this.busy || this.fetching {
                                return;
                            }
                            if !this.assistant.messages.iter().any(|m| m.seq == seq && m.content == expected)
                                || this.agent_photo_source(&id, &tool, index).as_ref() != Some(&source)
                            {
                                toast::error(cx, t("canvas.history.changed"));
                                return;
                            }
                            this.reveal(id.clone(), window, cx);
                            if this.open_agent_photo(&tool, index, window, cx) {
                                this.assistant_action(ChatAction::Open(key.clone()), window, cx);
                            } else {
                                toast::error(cx, t("canvas.chat.refine.unavailable"));
                            }
                        })),
                );
            } else if open {
                card = card.child(div().text_color(p.warning).child(t("canvas.chat.refine.unavailable")));
            }
        } else {
            return card.into_any_element();
        }
        if let Some(reason) = data["reason"].as_str().filter(|s| !s.is_empty()) {
            card = card.child(div().t_caption().text_color(p.secondary).child(reason.to_owned()));
        }
        if open
            && let Some((key, input)) = &self.assistant.composer.decline
            && data["key"] == *key
        {
            let key = key.clone();
            let source = input.clone();
            return card
                .child(Input::new(input).disabled(self.assistant.saving))
                .child(
                    div()
                        .h_flex()
                        .gap(px(6.))
                        .justify_end()
                        .child(button::outline("chat-decline-cancel", t("common.cancel")).small().disabled(self.assistant.saving).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.assistant.composer.decline = None;
                                cx.notify();
                            }),
                        ))
                        .child(
                            button::primary("chat-decline-send", t("agent.cards.send")).small().disabled(self.assistant.saving).on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.assistant_action(
                                        ChatAction::Decline(key.clone(), source.read(cx).value().trim().to_owned()),
                                        window,
                                        cx,
                                    );
                                }),
                            ),
                        ),
                )
                .into_any_element();
        }
        card.when(open, |el| el.child(actions)).into_any_element()
    }
}
