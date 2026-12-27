//! 问答卡按题目保存选择与自填文字。未改动的偏好和默认项随回答标明

use super::*;

#[derive(Default, Clone)]
struct Choice {
    options: Vec<String>,
    other: Option<Entity<InputState>>,
    other_selected: bool,
    preset: bool,
}

impl Choice {
    fn initial(question: &Value) -> Self {
        let items = array(&question["options"]);
        let preferred = items.iter().find(|option| option["preferred"].is_object());
        let initial = preferred.or_else(|| items.iter().find(|option| option["default"] == true));
        let options = initial.and_then(|item| item["label"].as_str()).map(str::to_owned).into_iter().collect();
        Self { options, preset: true, ..Default::default() }
    }

    fn other_input(&self) -> Option<&Entity<InputState>> {
        self.other.as_ref().filter(|_| self.other_selected)
    }

    fn pick_other(&mut self, multiple: bool, key: &str, window: &mut Window, cx: &mut Context<Canvas>) {
        self.other_selected = !multiple || !self.other_selected;
        if self.other_selected {
            let editor = self.other.get_or_insert_with(|| {
                let editor = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(t("agent.cards.otherPlaceholder"))
                        .validate(|text, _| text.encode_utf16().count() <= 200)
                });
                let card = key.to_owned();
                cx.subscribe_in(&editor, window, move |this, input, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, secondary: false } => this.other_answer(&card, input, window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                })
                .detach();
                editor
            });
            editor.update(cx, |e, cx| e.focus(window, cx));
        }
    }

    fn values(&self, cx: &App) -> Vec<String> {
        let mut values = self.options.clone();
        if let Some(input) = self.other_input() {
            let text = input.read(cx).value().trim().to_owned();
            if !text.is_empty() {
                values.push(text);
            }
        }
        values
    }
}

#[derive(Default)]
pub(super) struct Questions {
    index: usize,
    choices: BTreeMap<String, Choice>,
}

impl Questions {
    pub(super) fn replies(&self, cx: &App) -> Vec<String> {
        self.choices.values().filter(|choice| !choice.preset).flat_map(|choice| choice.values(cx)).collect()
    }

    pub(super) fn changed(&self, cx: &App) -> bool {
        self.choices.values().any(|choice| !choice.preset && !choice.values(cx).is_empty())
    }
}

impl Canvas {
    fn other_answer(&mut self, card: &str, editor: &Entity<InputState>, window: &Window, cx: &mut Context<Self>) {
        if !self.queue_visible(cx)
            || !self.agent_enabled(cx)
            || self.assistant.saving
            || editor.read(cx).is_composing()
            || !editor.read(cx).focus_handle(cx).is_focused(window)
        {
            return;
        }
        let Some(message) = self.assistant.messages.iter().find(|m| m.kind == "question" && pending(m) && m.content["key"] == card) else {
            return;
        };
        let questions = array(&message.content["questions"]);
        let Some(state) = self.assistant.composer.answers.get_mut(card) else { return };
        let Some(choice) = questions.get(state.index).and_then(|q| q["key"].as_str()).and_then(|id| state.choices.get(id)) else { return };
        if choice.other_input() != Some(editor) || choice.values(cx).is_empty() {
            return;
        }
        if state.index + 1 < questions.len() {
            state.index += 1;
            cx.notify();
        } else {
            let mut values = MessageInput::default();
            self.collect_answers(&mut values, Some(card), cx);
            if values.answers.len() == questions.len() {
                self.assistant_action(ChatAction::Answer(card.to_owned(), values.answers, values.defaulted), window, cx);
            }
        }
    }

    // 提交卡片时包含预选项，直接发送消息时只带已经答过的题
    pub(super) fn collect_answers(&self, input: &mut MessageInput, card: Option<&str>, cx: &App) {
        for message in self.assistant.messages.iter().filter(|m| m.kind == "question" && m.content["status"] == "open") {
            let Some(key) = message.content["key"].as_str() else { continue };
            if card.is_some_and(|id| id != key) {
                continue;
            }
            let state = self.assistant.composer.answers.get(key);
            for item in array(&message.content["questions"]) {
                let Some(id) = item["key"].as_str() else { continue };
                let selection = state.and_then(|s| s.choices.get(id));
                if selection.is_none() && card.is_none() {
                    continue;
                }
                let default;
                let choice = if let Some(choice) = selection {
                    choice
                } else {
                    default = Choice::initial(item);
                    &default
                };
                let values = choice.values(cx);
                if !values.is_empty() {
                    input.answers.insert(id.to_owned(), values);
                    if choice.preset {
                        input.defaulted.push(id.to_owned());
                    }
                }
            }
        }
    }

    pub(super) fn question_card(
        &self,
        mut body: Div,
        m: &Message,
        key: String,
        open: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let questions = array(&m.content["questions"]);
        let state = self.assistant.composer.answers.get(&key);
        if !open {
            for question in questions {
                let Some(id) = question["key"].as_str() else { continue };
                let value = &m.content["answers"][id];
                let answer = value.as_str().map(str::to_owned).unwrap_or_else(|| {
                    array(value).iter().filter_map(Value::as_str).collect::<Vec<_>>().join(&t("canvasAgent.cards.answerSeparator"))
                });
                body = body
                    .child(div().t_body_strong().child(question["question"].as_str().unwrap_or_default().to_owned()))
                    .child(div().text_color(p.secondary).child(if answer.is_empty() { t("agent.cards.skipped") } else { answer }));
            }
            return body.into_any_element();
        }
        let index = state.map_or(0, |s| s.index).min(questions.len().saturating_sub(1));
        let Some(question) = questions.get(index) else { return body.into_any_element() };
        let Some(id) = question["key"].as_str().map(str::to_owned) else { return body.into_any_element() };
        let answer = state.and_then(|s| s.choices.get(&id)).cloned().unwrap_or_else(|| Choice::initial(question));
        let multiple = question["multiple"] == true;
        let mut options = array(&question["options"]).iter().collect::<Vec<_>>();
        options.sort_by_key(|item| !item["preferred"].is_object());
        let mut summary = format!("{} / {}", index + 1, questions.len());
        if multiple {
            summary.push_str(&format!(" · {}", t("canvasAgent.cards.multiple")));
        }
        body = body
            .child(div().t_caption().text_color(p.secondary).child(summary))
            .child(div().t_body_strong().child(question["question"].as_str().unwrap_or_default().to_owned()));
        if let Some(pref) = options.first().and_then(|item| item["preferred"].as_object()) {
            let label = pref.get("project").and_then(Value::as_str).filter(|s| !s.is_empty()).map_or_else(
                || t("agent.cards.fromPreferences"),
                |name| t_with("agent.cards.fromPreferencesProject", &[("project", name.to_owned())]),
            );
            body = body.child(div().t_caption().text_color(p.secondary).child(label));
        }
        let busy = self.assistant.saving;
        for (i, item) in options.into_iter().map(Some).chain(std::iter::once(None)).enumerate() {
            let key = key.clone();
            let id = id.clone();
            let other = item.is_none();
            let label = item.and_then(|v| v["label"].as_str()).map(str::to_owned).unwrap_or_else(|| t("agent.cards.other"));
            let selected = if other { answer.other_selected } else { answer.options.contains(&label) };
            let initial = answer.clone();
            let mark = if multiple { if selected { "checkbox-checked" } else { "checkbox" } } else { "check" };
            body = body.child(
                div()
                    .id(SharedString::from(format!("chat-choice-{}-{index}-{i}", m.seq)))
                    .h_flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .bg(if selected { p.surface_hover } else { p.surface })
                    .child(div().flex_1().min_w_0().child(label.clone()))
                    .when(selected || multiple, |d| d.child(icon(mark, 16, if selected { p.accent } else { p.secondary })))
                    .when(!busy, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                            if !this.agent_enabled(cx) || this.assistant.saving || !this.chat_open {
                                return;
                            }
                            let choice = this
                                .assistant
                                .composer
                                .answers
                                .entry(key.clone())
                                .or_default()
                                .choices
                                .entry(id.clone())
                                .or_insert_with(|| initial.clone());
                            choice.preset = false;
                            if !multiple {
                                choice.options.clear();
                            }
                            if other {
                                choice.pick_other(multiple, &key, window, cx);
                            } else {
                                if !multiple {
                                    choice.other = None;
                                    choice.other_selected = false;
                                }
                                if choice.options.contains(&label) {
                                    choice.options.retain(|v| v != &label);
                                } else {
                                    choice.options.push(label.clone());
                                }
                            }
                            cx.notify();
                        }))
                    }),
            );
        }
        if let Some(input) = answer.other_input() {
            body = body.child(Input::new(input).disabled(busy));
        }
        let last = index + 1 == questions.len();
        let mut values = MessageInput::default();
        self.collect_answers(&mut values, Some(&key), cx);
        let answered = !answer.values(cx).is_empty();
        let back = key.clone();
        let next = key.clone();
        let mut actions = div().h_flex().gap(px(6.)).flex_wrap();
        if index > 0 {
            actions = actions.child(button::outline(("chat-back", m.seq as usize), t("agent.cards.back")).small().disabled(busy).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.assistant.composer.answers.entry(back.clone()).or_default().index = index - 1;
                    cx.notify();
                }),
            ));
        }
        if !last {
            actions = actions.child(
                button::primary(("chat-next", m.seq as usize), t("agent.cards.next")).small().disabled(busy || !answered).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let card = this.assistant.composer.answers.entry(next.clone()).or_default();
                        card.choices.entry(id.clone()).or_insert_with(|| answer.clone());
                        card.index = index + 1;
                        cx.notify();
                    }),
                ),
            );
        }
        let preset = questions.iter().any(|item| !Choice::initial(item).options.is_empty());
        if last || preset {
            let complete = last && values.answers.len() == questions.len();
            let title = if complete || !preset { "agent.cards.submit" } else { "canvasAgent.cards.defaults" };
            actions = actions.child(
                button::primary(("chat-answered", m.seq as usize), t(title))
                    .small()
                    .disabled(busy || values.answers.is_empty() || (!complete && !preset))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.assistant_action(
                            ChatAction::Answer(key.clone(), values.answers.clone(), values.defaulted.clone()),
                            window,
                            cx,
                        );
                    })),
            );
        }
        body.child(actions).into_any_element()
    }
}
