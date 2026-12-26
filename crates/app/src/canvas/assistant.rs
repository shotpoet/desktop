//! 画布对话按画布切换会话，消息、草稿与 Agent 项目的对话分开保存

use std::{collections::BTreeMap, rc::Rc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    input::{InputEvent, Textarea, TextareaState},
    text::TextView,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use shotpoet_core::agent::{Mention, Message, MessageInput, Session};

use super::{
    Canvas,
    layout::{array, key, prompt},
};
use crate::chat::text::{event_text, operation_text};
use crate::i18n::{t, t_with};
use crate::store::chat::{failure_text, merge_messages};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{button, dialog, icon, toast, tooltip};

#[derive(Default)]
pub(super) struct Assistant {
    sessions: Vec<Session>,
    current: String,
    messages: Vec<Message>,
    input: Option<Entity<TextareaState>>,
    scroll: ScrollHandle,
    watch: Option<Task<()>>,
    menu: bool,
    loading: bool,
    saving: bool,
    failed: bool,
    older: bool,
    more: bool,
    epoch: u64,
    answers: BTreeMap<String, Vec<String>>,
}

impl Assistant {
    fn session(&self) -> Option<&Session> {
        self.sessions.iter().find(|item| item.key == self.current)
    }
}

impl Canvas {
    fn init_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.input.is_some() || self.board.is_empty() || !self.owner() {
            return;
        }
        let input =
            cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 6).submit_on_enter(true).placeholder(t("canvas.chat.placeholder")));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.ask_assistant(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        self.assistant.input = Some(input);
        self.assistant.watch = Some(cx.spawn(async move |this, cx| {
            let mut delay = Duration::from_secs(1);
            loop {
                cx.background_executor().timer(delay).await;
                let Ok(active) = this.update(cx, |this, cx| {
                    if !this.chat_open || !this.owner() {
                        return false;
                    }
                    if !this.assistant.current.is_empty() {
                        this.poll_assistant(false, cx);
                    }
                    this.assistant.session().is_some_and(Session::busy)
                }) else {
                    return;
                };
                delay = Duration::from_secs(if active { 1 } else { 5 });
            }
        }));
        self.read_conversations(cx);
    }

    fn choose_conversation(&mut self, id: String, cx: &mut Context<Self>) {
        let chat = &mut self.assistant;
        if chat.saving {
            return;
        }
        chat.menu = false;
        chat.loading = false;
        chat.failed = false;
        chat.older = false;
        chat.epoch += 1;
        chat.current = id;
        chat.answers.clear();
        chat.messages.clear();
        chat.more = false;
        chat.scroll = ScrollHandle::new();
        self.poll_assistant(false, cx);
        cx.notify();
    }

    fn read_conversations(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.assistant.saving {
            return;
        }
        let client = self.store.read(cx).client.clone();
        let path = self.endpoint("sessions");
        let epoch = self.assistant.epoch;
        self.assistant.loading = true;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.get::<Vec<Session>>(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                let chat = &mut this.assistant;
                if chat.epoch != epoch {
                    return;
                }
                chat.loading = false;
                if let Ok(Ok(sessions)) = result {
                    chat.sessions = sessions;
                    chat.failed = false;
                    if chat.session().is_none() {
                        let key = chat.sessions.first().map(|s| s.key.clone()).unwrap_or_default();
                        this.choose_conversation(key, cx);
                    }
                } else {
                    chat.failed = true;
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn poll_assistant(&mut self, older: bool, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let state = &mut self.assistant;
        if state.current.is_empty() || state.saving || state.loading || state.older {
            return;
        }
        let session = state.current.clone();
        let after = state.messages.last().map_or(0, |m| m.seq);
        let before = state.messages.first().map_or(0, |m| m.seq);
        let watched: Vec<_> =
            state.messages.iter().filter(|m| matches!(m.content["status"].as_str(), Some("open" | "running"))).map(|m| m.seq).collect();
        let client = self.store.read(cx).client.clone();
        let epoch = state.epoch;
        state.loading = true;
        state.older = older;
        cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move {
                if older {
                    client.messages_before(&session, before, 40).await
                } else {
                    client.messages(&session, after, if after == 0 { 40 } else { 0 }, &watched).await
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                let chat = &mut this.assistant;
                if epoch != chat.epoch {
                    return;
                }
                chat.loading = false;
                chat.older = false;
                let Ok(Ok(page)) = reply else {
                    chat.failed = true;
                    cx.notify();
                    return;
                };
                chat.failed = false;
                let rewound = chat.session().is_some_and(|s| s.rewinds != page.session.rewinds);
                if let Some(record) = chat.sessions.iter_mut().find(|item| item.key == page.session.key) {
                    *record = page.session;
                }
                if rewound && after > 0 {
                    let key = chat.current.clone();
                    this.choose_conversation(key, cx);
                    this.refresh(cx);
                    return;
                }
                if older || after == 0 {
                    chat.more = page.has_more;
                }
                let changed = page.messages.iter().any(|message| message.kind == "operation");
                let follow = f32::from(chat.scroll.max_offset().y + chat.scroll.offset().y) < 32.;
                let added = merge_messages(&mut chat.messages, page.messages);
                if !older && added && follow {
                    chat.scroll.scroll_to_bottom();
                }
                if changed && !older {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_assistant(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(editor) = self.assistant.input.as_ref() else {
            return;
        };
        let input = editor.read(cx);
        let text = input.value().trim().to_owned();
        if text.is_empty() || input.is_composing() {
            return;
        }
        let mentions = self.selected.iter().take(20).map(|id| Mention { node: Some(id.clone()), ..Default::default() }).collect();
        self.assistant_action(ChatAction::Send(MessageInput { text, mentions, ..Default::default() }), window, cx);
    }

    pub(super) fn assistant_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.init_assistant(window, cx);
        let p = cx.theme();
        let state = &self.assistant;
        let title = state.session().map(session_title).unwrap_or_else(|| t("agent.chat.sessionTitle"));
        let mut panel = div()
            .id("canvas-assistant")
            .w(px(350.))
            .h_full()
            .flex_none()
            .v_flex()
            .bg(p.surface)
            .text_color(p.primary)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .h(px(52.))
                    .pl(px(16.))
                    .pr(px(8.))
                    .gap(px(4.))
                    .child(div().flex_1().min_w_0().truncate().t_body_strong().child(title))
                    .child(
                        super::live::action("canvas-chat-add", "chat-plus", "agent.chat.newSession", p)
                            .on_click(cx.listener(|this, _, window, cx| this.assistant_action(ChatAction::Create, window, cx))),
                    )
                    .child(super::live::action("canvas-chat-menu", "history", "agent.chat.sessions", p).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.assistant.menu = !this.assistant.menu;
                            if this.assistant.menu {
                                this.read_conversations(cx);
                            }
                            cx.notify();
                        },
                    )))
                    .child(super::live::action("canvas-chat-hide", "panel-collapse", "agent.chat.collapse", p).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.chat_open = false;
                            this.focus.focus(window, cx);
                            cx.notify();
                        },
                    ))),
            );
        if state.menu {
            return panel.child(self.conversations(cx)).into_any_element();
        }
        if state.failed {
            panel = panel.child(
                div()
                    .h_flex()
                    .items_center()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(div().flex_1().t_caption().text_color(p.warning).child(t("canvas.chat.loadFailed")))
                    .child(button::outline("canvas-chat-retry", t("common.retry")).small().on_click(cx.listener(|this, _, _, cx| {
                        if this.assistant.current.is_empty() {
                            this.read_conversations(cx);
                        } else {
                            this.poll_assistant(false, cx);
                        }
                    }))),
            );
        }
        let running = state.session().is_some_and(Session::busy);
        let mut list = div().id("canvas-chat-log").flex_1().min_h_0().overflow_y_scroll().track_scroll(&state.scroll).px(px(14.));
        if state.more {
            list = list.child(
                button::outline("canvas-chat-older", t("common.more"))
                    .small()
                    .busy(state.older)
                    .on_click(cx.listener(|this, _, _, cx| this.poll_assistant(true, cx))),
            );
        }
        if state.messages.is_empty() && !state.loading && !state.failed {
            list = list.child(
                div()
                    .size_full()
                    .v_flex()
                    .justify_center()
                    .px(px(10.))
                    .gap(px(10.))
                    .child(div().t_title().child(t("canvas.chat.emptyTitle")))
                    .child(div().t_body().text_color(p.secondary).child(t("canvas.chat.emptyText"))),
            );
        }
        for message in &state.messages {
            if message.content["edit"] != true {
                list = list.child(self.chat_message(message, p, cx));
            }
        }
        if running {
            list = list.child(div().py(px(10.)).t_caption().text_color(p.secondary).child(t("agent.steps.thinking")));
        }
        panel = panel.child(list);
        if let Some(editor) = &state.input {
            panel = panel.child(self.assistant_composer(editor, running, p, cx));
        }
        panel.into_any_element()
    }
}

fn session_title(session: &Session) -> String {
    if session.title.is_empty() { t("agent.chat.sessionTitle") } else { session.title.clone() }
}

enum ChatAction {
    Create,
    Send(MessageInput),
    Stop,
    Delete,
    Answer(String, BTreeMap<String, Vec<String>>),
    Decline(String),
}

enum ChatReply {
    Session(Session),
    Sent(Option<Session>, Message),
    Deleted,
    Card,
}

impl Canvas {
    fn assistant_action(&mut self, action: ChatAction, window: &Window, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let path = self.endpoint("sessions");
        let chat = &mut self.assistant;
        if chat.saving || (chat.current.is_empty() && chat.loading) {
            return;
        }
        let session = chat.current.clone();
        let client = self.store.read(cx).client.clone();
        let fallback = match &action {
            ChatAction::Create => "agent.chat.createFailed",
            ChatAction::Send(_) => "agent.composer.sendFailed",
            ChatAction::Stop => "agent.chat.stopFailed",
            ChatAction::Delete => "agent.chat.deleteFailed",
            ChatAction::Answer(..) => "agent.cards.answerFailed",
            ChatAction::Decline(..) => "agent.cards.respondFailed",
        };
        chat.saving = true;
        chat.loading = false;
        chat.older = false;
        chat.epoch += 1;
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let response = shotpoet_core::spawn(async move {
                let create = || async { client.post::<_, Session>(&path, &json!({"title":""})).await };
                Ok::<_, shotpoet_core::api::Error>(match action {
                    ChatAction::Create => ChatReply::Session(create().await?),
                    ChatAction::Send(input) => {
                        let created = if session.is_empty() { Some(create().await?) } else { None };
                        let key = created.as_ref().map_or(&session, |s| &s.key);
                        let m = client.post_message(key, &input, vec![]).await?;
                        ChatReply::Sent(created, m)
                    }
                    ChatAction::Stop => ChatReply::Session(client.stop_session(&session).await?),
                    ChatAction::Delete => {
                        client.delete_session(&session).await?;
                        ChatReply::Deleted
                    }
                    ChatAction::Answer(card, answers) => {
                        client.answer_question(&card, &answers, &[]).await?;
                        ChatReply::Card
                    }
                    ChatAction::Decline(card) => {
                        client.decline_run(&card, "").await?;
                        ChatReply::Card
                    }
                })
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let chat = &mut this.assistant;
                chat.saving = false;
                match response {
                    Ok(Ok(ChatReply::Session(session))) => {
                        let id = session.key.clone();
                        chat.sessions.retain(|s| s.key != id);
                        chat.sessions.insert(0, session);
                        if id != chat.current {
                            this.choose_conversation(id, cx);
                        } else {
                            this.poll_assistant(false, cx);
                        }
                    }
                    Ok(Ok(ChatReply::Sent(created, message))) => {
                        if let Some(session) = created {
                            chat.current = session.key.clone();
                            chat.sessions.insert(0, session);
                        }
                        if let Some(input) = chat.input.as_ref() {
                            input.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                        }
                        merge_messages(&mut chat.messages, vec![message]);
                        chat.scroll.scroll_to_bottom();
                        this.poll_assistant(false, cx);
                    }
                    Ok(Ok(ChatReply::Deleted)) => {
                        chat.sessions.retain(|s| s.key != chat.current);
                        let id = chat.sessions.first().map(|s| s.key.clone()).unwrap_or_default();
                        this.choose_conversation(id, cx);
                    }
                    Ok(Ok(ChatReply::Card)) => {
                        chat.answers.clear();
                        this.poll_assistant(false, cx);
                        this.refresh(cx);
                    }
                    Ok(Err(err)) => toast::error(cx, failure_text(&err, &t(fallback))),
                    Err(_) => toast::error(cx, t(fallback)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn conversations(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut list = div().id("canvas-sessions").flex_1().min_h_0().overflow_y_scroll().px(px(10.));
        for (i, session) in self.assistant.sessions.iter().enumerate() {
            let id = session.key.clone();
            let selected = id == self.assistant.current;
            let mut item =
                div().h_flex().h(px(38.)).gap(px(4.)).items_center().rounded(px(10.)).when(selected, |el| el.bg(p.surface_hover)).child(
                    div()
                        .id(("board-session", i))
                        .t_body()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .px(px(8.))
                        .cursor_pointer()
                        .child(session_title(session))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose_conversation(id.clone(), cx))),
                );
            if selected && !session.busy() {
                let title = session_title(session);
                let key = session.key.clone();
                item = item.child(super::live::action("board-session-delete", "delete", "agent.chat.delete", p).on_click(cx.listener(
                    move |_, _, _, cx| {
                        let this = cx.weak_entity();
                        let key = key.clone();
                        dialog::confirm(
                            cx,
                            dialog::Confirm {
                                title: t("agent.chat.delete").into(),
                                text: t_with("canvas.chat.deleteText", &[("name", title.clone())]).into(),
                                ok: t("common.delete").into(),
                                danger: true,
                                on_ok: Rc::new(move |window, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        if this.assistant.current == key {
                                            this.assistant_action(ChatAction::Delete, window, cx);
                                        }
                                    });
                                }),
                            },
                        );
                    },
                )));
            }
            list = list.child(item);
        }
        list.into_any_element()
    }

    fn assistant_node_name(&self, id: &str) -> String {
        let Some(node) = self.node(id) else { return t("agent.chat.missing") };
        let name = node["name"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| prompt(node));
        if name.trim().is_empty() { t("canvas.labels.draft") } else { name.chars().take(24).collect() }
    }

    fn chat_message(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let text = m.text().unwrap_or_default();
        if m.role == "user" {
            let mut bubble = div().v_flex().ml(px(20.)).bg(p.background).px(px(12.)).py(px(8.)).rounded(px(16.)).t_body();
            for (i, mention) in array(&m.content["mentions"]).iter().enumerate() {
                let Some(id) = mention["node"].as_str() else {
                    continue;
                };
                let id = id.to_owned();
                bubble = bubble.child(
                    div()
                        .id(SharedString::from(format!("ref-{}-{i}", m.seq)))
                        .text_color(p.accent)
                        .t_caption()
                        .cursor_pointer()
                        .child(format!("@{}", self.assistant_node_name(&id)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.boxes.contains_key(&id) {
                                this.reveal(id.clone(), window, cx);
                            }
                        })),
                );
            }
            return div().my(px(10.)).flex().justify_end().child(bubble.child(text.to_owned())).into_any_element();
        }
        if m.kind == "text" && m.role != "event" {
            return div()
                .my(px(12.))
                .min_w_0()
                .t_body()
                .child(TextView::markdown(
                    SharedString::from(format!("board-answer-{}-{}", self.assistant.current, m.seq)),
                    text.to_owned(),
                ))
                .into_any_element();
        }
        if matches!(m.kind.as_str(), "question" | "confirmation") {
            return self.assistant_card(m, p, cx);
        }
        let label = match m.kind.as_str() {
            "event" => event_text(text),
            "operation" => operation_text(text),
            "todo" => array(&m.content["items"]).iter().filter_map(|item| item["title"].as_str()).collect::<Vec<_>>().join("\n"),
            _ => text.to_owned(),
        };
        let ids: Vec<_> = array(&m.content["targets"]).iter().filter_map(|item| item["key"].as_str().map(str::to_owned)).collect();
        div()
            .id(("board-log", m.seq as usize))
            .py(px(6.))
            .t_caption()
            .text_color(p.secondary)
            .when(!ids.is_empty(), |el| {
                el.cursor_pointer().hover(move |style| style.text_color(p.accent)).on_click(cx.listener(move |this, _, _, cx| {
                    let selected: Vec<_> = ids.iter().filter(|id| this.boxes.contains_key(*id)).cloned().collect();
                    if selected.is_empty() {
                        toast::error(cx, t("canvas.chat.nodesGone"));
                    } else {
                        this.select(selected, cx);
                        this.fit(true);
                        this.viewport_changed(cx);
                    }
                }))
            })
            .child(label)
            .into_any_element()
    }

    fn assistant_composer(&self, editor: &Entity<TextareaState>, running: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut wrapper = div().m(px(12.)).v_flex().gap(px(6.)).flex_none().bg(p.background).rounded(px(18.)).p(px(8.));
        let value = editor.read(cx).value();
        if let Some((start, query)) = value.rsplit_once('@').filter(|(_, q)| q.chars().count() <= 24 && !q.contains(char::is_whitespace)) {
            let suggestions: Vec<_> = self
                .nodes
                .iter()
                .rev()
                .map(key)
                .filter(|id| {
                    !self.selected.iter().any(|s| s == id) && self.assistant_node_name(id).to_lowercase().contains(&query.to_lowercase())
                })
                .take(4)
                .collect();
            for (idx, id) in suggestions.iter().enumerate() {
                let name = self.assistant_node_name(id);
                let id = id.to_string();
                let next = start.to_owned();
                wrapper = wrapper.child(
                    div()
                        .id(("chat-suggest", idx))
                        .px(px(6.))
                        .py(px(4.))
                        .t_caption()
                        .truncate()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(move |style| style.bg(p.surface_hover))
                        .child(name)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let mut selected = this.selected.clone();
                            selected.push(id.clone());
                            this.select(selected, cx);
                            if let Some(input) = &this.assistant.input {
                                input.update(cx, |editor, cx| {
                                    editor.set_value(next.clone(), window, cx);
                                    editor.focus(window, cx);
                                });
                            }
                        })),
                );
            }
        }
        if !self.selected.is_empty() {
            let refs = self.selected.iter().take(20).enumerate().map(|(i, id)| {
                let id = id.clone();
                div()
                    .id(("chat-selection", i))
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .max_w(px(130.))
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .px(px(6.))
                    .py(px(4.))
                    .cursor_pointer()
                    .t_caption()
                    .child(div().min_w_0().truncate().child(self.assistant_node_name(&id)))
                    .child(icon("close", 12, p.secondary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(this.selected.iter().filter(|key| *key != &id).cloned().collect(), cx);
                    }))
            });
            wrapper = wrapper.child(
                div().id("canvas-refs").max_h(px(75.)).overflow_y_scroll().child(div().h_flex().flex_wrap().gap(px(4.)).children(refs)),
            );
            if self.selected.len() > 20 {
                wrapper = wrapper
                    .child(div().t_caption().text_color(p.warning).child(t_with("canvas.chat.referenceLimit", &[("count", "20".into())])));
            }
        }
        let send = !value.trim().is_empty() && !self.assistant.saving;
        let mut bar = div().h_flex().justify_end().items_center().gap(px(6.));
        if running {
            bar = bar.child(
                button::outline("canvas-chat-stop", t("agent.chat.stop"))
                    .small()
                    .disabled(self.assistant.saving)
                    .on_click(cx.listener(|this, _, window, cx| this.assistant_action(ChatAction::Stop, window, cx))),
            );
        }
        wrapper.child(Textarea::new(editor).disabled(self.assistant.saving).appearance(false).bordered(false)).child(
            bar.child(
                div()
                    .id("canvas-chat-send")
                    .size(px(32.))
                    .rounded_full()
                    .bg(p.primary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("arrow-up", 16, p.inverse))
                    .tooltip(tooltip::text(t("agent.composer.send")))
                    .when(!send, |el| el.opacity(0.35))
                    .when(send, |el| el.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.ask_assistant(window, cx)))),
            ),
        )
    }
}

impl Canvas {
    fn assistant_card(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = &m.content;
        let key = data["key"].as_str().unwrap_or_default().to_owned();
        let open = data["status"] == "open" && !key.is_empty();
        let mut card = div().v_flex().gap(px(8.)).my(px(10.)).p(px(12.)).rounded(px(14.)).bg(p.background).t_body();
        if let Some(note) = data["note"].as_str().filter(|s| !s.is_empty()) {
            card = card.child(note.to_owned());
        }
        if m.kind == "question" {
            let questions = array(&data["questions"]);
            let mut answers = BTreeMap::new();
            for (i, question) in questions.iter().enumerate() {
                let Some(q) = question["key"].as_str() else {
                    continue;
                };
                card = card.child(div().t_body_strong().child(question["question"].as_str().unwrap_or_default().to_owned()));
                if !open {
                    let value = &data["answers"][q];
                    let answer = value
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| array(value).iter().filter_map(Value::as_str).collect::<Vec<_>>().join("、"));
                    card =
                        card.child(div().text_color(p.secondary).child(if answer.is_empty() { t("agent.cards.skipped") } else { answer }));
                    continue;
                }
                let answer_key = format!("{key}.{q}");
                let selected = self.assistant.answers.get(&answer_key);
                if let Some(choice) = selected.filter(|v| !v.is_empty()) {
                    answers.insert(q.to_owned(), choice.clone());
                }
                let multiple = question["multiple"] == true;
                for (j, item) in array(&question["options"]).iter().enumerate() {
                    let Some(label) = item["label"].as_str().map(str::to_owned) else {
                        continue;
                    };
                    let checked = selected.is_some_and(|values| values.contains(&label));
                    let answer_key = answer_key.clone();
                    card = card.child(
                        div()
                            .id(SharedString::from(format!("board-answer-{}-{i}-{j}", m.seq)))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .bg(if checked { p.surface_hover } else { p.surface })
                            .when(checked, |el| el.text_color(p.accent))
                            .child(label.clone())
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let values = this.assistant.answers.entry(answer_key.clone()).or_default();
                                if !multiple {
                                    values.clear();
                                }
                                if values.contains(&label) {
                                    values.retain(|item| item != &label);
                                } else {
                                    values.push(label.clone());
                                }
                                cx.notify();
                            })),
                    );
                }
            }
            if open {
                card = card.child(
                    button::primary(("chat-answered", m.seq as usize), t("agent.cards.submit"))
                        .small()
                        .disabled(answers.is_empty() || answers.len() != questions.len() || self.assistant.saving)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.assistant_action(ChatAction::Answer(key.clone(), answers.clone()), window, cx);
                        })),
                );
            }
            return card.into_any_element();
        }
        let run = data["target"] == "run";
        let key2 = key.clone();
        let decline = if run { "canvas.chat.run.notNow" } else { "canvas.chat.refine.notNow" };
        let mut actions = div().h_flex().gap(px(6.)).flex_wrap().child(
            button::outline(("chat-decline", m.seq as usize), t(decline))
                .small()
                .disabled(self.assistant.saving)
                .on_click(cx.listener(move |this, _, window, cx| this.assistant_action(ChatAction::Decline(key2.clone()), window, cx))),
        );
        if run {
            let ids = array(&data["nodes"]);
            if !open {
                let label = match data["status"].as_str() {
                    Some("running" | "confirmed") => "canvas.chat.run.started",
                    Some("superseded") => "canvas.chat.run.superseded",
                    Some("stopped") => "canvas.chat.run.stopped",
                    Some("declined") => "canvas.chat.run.notNow",
                    _ => "canvas.chat.run.finished",
                };
                let count = data["started"].as_u64().unwrap_or(ids.len() as u64);
                return card.child(div().text_color(p.secondary).child(t_with(label, &[("count", count.to_string())]))).into_any_element();
            }
            let members: Vec<_> = ids
                .iter()
                .filter_map(|id| {
                    let key = id.as_str()?;
                    let node = self.node(key)?;
                    let eligible = node["kind"] == "draft" || (node["kind"] == "generation" && array(&data["versions"]).contains(id));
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
                actions = actions.child(
                    button::primary(("chat-run", m.seq as usize), t("canvas.chat.run.review"))
                        .small()
                        .disabled(self.assistant.saving || self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.request_agent_run(members.clone(), key.clone(), cx))),
                );
            }
        } else if data["target"] == "refine" {
            if let Some(id) = data["node"].as_str().filter(|id| self.boxes.contains_key(*id)).map(str::to_owned) {
                card = card.child(
                    button::outline(("chat-target", m.seq as usize), self.assistant_node_name(&id))
                        .small()
                        .on_click(cx.listener(move |this, _, window, cx| this.reveal(id.clone(), window, cx))),
                );
            } else {
                card = card.child(div().text_color(p.warning).child(t("canvas.chat.refine.unavailable")));
            }
        } else {
            return card.into_any_element();
        }
        card.when(open, |el| el.child(actions)).into_any_element()
    }
}
