//! 对话菜单和会话写入

use super::*;

impl Canvas {
    pub(super) fn assistant_action(&mut self, mut action: ChatAction, window: &Window, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || self.closing || self.board.is_empty() || self.assistant.saving {
            return;
        }
        if self.assistant.models.pending && matches!(action, ChatAction::Send(..) | ChatAction::Continue) {
            return;
        }
        let restore = if let ChatAction::Restore(key) = &action {
            if self.assistant.loading || self.assistant.failed || !self.assistant.saved.contains_key(key) {
                return;
            }
            Some(key.clone())
        } else {
            None
        };
        if let ChatAction::Send(input, _, None) = &mut action {
            self.collect_answers(input, None, cx);
        }
        let check = context::Check::prepare(self, &action, cx);
        if check.is_none() && matches!(action, ChatAction::Send(..)) {
            return;
        }
        if check.is_some() {
            self.flush_inspector(cx);
        }
        let path = self.endpoint("sessions");
        let client = self.client(cx);
        let chat = &mut self.assistant;
        if chat.current.is_empty()
            && (chat.loading || !matches!(action, ChatAction::Create | ChatAction::Restore(_) | ChatAction::Send(..)))
        {
            return;
        }
        let verify = matches!(action, ChatAction::Rename(..) | ChatAction::Delete(_));
        if let ChatAction::Stop(turn) = &action
            && !turn.current(chat)
        {
            toast::error(cx, t("canvasAgent.activity.changed"));
            return;
        }
        if verify && (!action.applies_to(chat.session()) || chat.activity.limited()) {
            toast::error(cx, t(if chat.activity.limited() { "errors.http.tooManyRequests" } else { "canvasAgent.activity.changed" }));
            return;
        }
        let session = chat.current.clone();
        let fallback = match &action {
            ChatAction::Create | ChatAction::Restore(_) => "agent.chat.createFailed",
            ChatAction::Send(..) | ChatAction::Continue => "agent.composer.sendFailed",
            ChatAction::Stop(_) => "agent.chat.stopFailed",
            ChatAction::Rename(..) => "agent.chat.renameFailed",
            ChatAction::Delete(_) => "agent.chat.deleteFailed",
            ChatAction::Answer(..) => "agent.cards.answerFailed",
            ChatAction::Decline(..) | ChatAction::Open(..) => "agent.cards.respondFailed",
        };
        let session_request = verify || matches!(action, ChatAction::Stop(_));
        let submitted = if let ChatAction::Send(_, files, None) = &action {
            chat.composer.input.as_ref().map(|input| {
                (input.read(cx).value().to_string(), files.iter().map(|f| f.id).collect::<Vec<_>>(), chat.composer.skill.clone())
            })
        } else {
            None
        };
        let answered = matches!(&action,ChatAction::Send(input,..) if !input.answers.is_empty());
        let queued = if let ChatAction::Send(_, _, id) = &action { *id } else { None };
        let resume = t("canvasAgent.end.continue");
        if matches!(action, ChatAction::Stop(_)) {
            chat.composer.pause_queue();
        }
        chat.queue_ready = false;
        chat.saving = true;
        chat.loading = false;
        chat.older = false;
        chat.epoch += 1;
        let request = chat.request_id();
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            if let Some(check) = check {
                let since = loop {
                    let ready = this.update(cx, |this, cx| {
                        if !this.owner() || this.assistant.request_id() != request {
                            return None;
                        }
                        if this.busy || !this.writes.is_empty() {
                            return Some(None);
                        }
                        if let Some(issue) = check.issue(this, &action, cx) {
                            this.cancel_prompt(issue, cx);
                            return None;
                        }
                        Some(Some(this.at))
                    });
                    match ready {
                        Ok(Some(Some(at))) => break at,
                        Ok(Some(None)) => cx.background_executor().timer(Duration::from_millis(60)).await,
                        _ => return,
                    }
                };
                let read_client = client.clone();
                let result = shotpoet_core::spawn(async move {
                    let result = check.read(&read_client, since).await;
                    (check, result)
                })
                .await;
                let ready = this.update(cx, |this, cx| {
                    if !this.owner() || this.assistant.request_id() != request {
                        return false;
                    }
                    let Ok((check, Ok(checked))) = result else {
                        let error = result.ok().and_then(|(_, r)| r.err());
                        this.assistant.activity.failed(error.as_ref());
                        this.cancel_prompt("canvasAgent.composer.verifyFailed", cx);
                        this.assistant_error(error.as_ref(), true, cx);
                        return false;
                    };
                    if let Some(issue) = check.issue(this, &action, cx).or_else(|| check.accept(this, &checked, cx)) {
                        this.cancel_prompt(issue, cx);
                        this.poll_assistant(false, cx);
                        this.refresh(cx);
                        return false;
                    }
                    true
                });
                if !matches!(ready, Ok(true)) {
                    return;
                }
            }
            let response = shotpoet_core::spawn(async move {
                if verify {
                    let sessions = client.get::<Vec<Session>>(&path).await?;
                    if !action.applies_to(sessions.iter().find(|s| s.key == session)) {
                        return Ok(ChatReply::Changed(Some(sessions)));
                    }
                }
                let create = || async { client.post::<_, Session>(&path, &json!({"title":""})).await };
                Ok::<_, Error>(match action {
                    ChatAction::Create | ChatAction::Restore(_) => ChatReply::Session(create().await?),
                    ChatAction::Rename(_, title) => ChatReply::Session(client.rename_session(&session, &title).await?),
                    ChatAction::Send(input, files, _) => {
                        let attachments = files
                            .into_iter()
                            .map(|f| shotpoet_core::agent::Attachment {
                                mime: crate::store::chat::FileKind::mime(&f.name),
                                name: f.name,
                                data: std::sync::Arc::unwrap_or_clone(f.data),
                            })
                            .collect();
                        let created = if session.is_empty() { Some(create().await?) } else { None };
                        let key = created.as_ref().map_or(&session, |s| &s.key);
                        let message = client.post_message(key, &input, attachments).await;
                        ChatReply::Sent(created, message)
                    }
                    ChatAction::Continue => ChatReply::Sent(None, client.send_message(&session, &resume).await),
                    ChatAction::Stop(turn) => {
                        if !turn.verify(&client).await? {
                            return Ok(ChatReply::Changed(None));
                        }
                        ChatReply::Session(client.stop_session(&session).await?)
                    }
                    ChatAction::Delete(_) => {
                        client.delete_session(&session).await?;
                        ChatReply::Deleted
                    }
                    ChatAction::Answer(card, answers, defaulted) => {
                        let data = client.answer_question(&card, &answers, &defaulted).await?;
                        ChatReply::Card(card, serde_json::to_value(data)?)
                    }
                    ChatAction::Decline(card, reason) => {
                        let data = client.post(&format!("/api/agent/runs/{card}/decline"), &json!({"reason": reason})).await?;
                        ChatReply::Card(card, data)
                    }
                    ChatAction::Open(card) => {
                        let data = client.post(&format!("/api/agent/refinements/{card}/open"), &json!({})).await?;
                        ChatReply::Card(card, data)
                    }
                })
            })
            .await;
            let _ = this.update_in(cx, |this, window, cx| {
                if !this.owner() || this.assistant.request_id() != request {
                    this.cancel_close();
                    return;
                }
                let chat = &mut this.assistant;
                chat.saving = false;
                match response {
                    Ok(Ok(ChatReply::Session(session))) => {
                        let id = session.key.clone();
                        let rewound = chat.session().is_some_and(|s| s.key == id && s.rewinds != session.rewinds);
                        if let Some(key) = restore {
                            if id.is_empty() || chat.sessions.iter().any(|s| s.key == id) {
                                this.cancel_close();
                                toast::error(cx, t("agent.chat.createFailed"));
                                cx.notify();
                                return;
                            }
                            chat.restore_draft(&key, id.clone(), window, cx);
                        }
                        chat.sessions.retain(|s| s.key != id);
                        chat.sessions.insert(0, session);
                        if id != chat.current {
                            this.choose_conversation(id, cx);
                        } else {
                            if rewound {
                                chat.activity.rewind(&chat.current);
                                chat.composer.pause_queue();
                                chat.reset_history();
                                this.refresh(cx);
                            }
                            this.poll_assistant(false, cx);
                        }
                    }
                    Ok(Ok(ChatReply::Sent(created, message))) => {
                        if let Some(session) = created {
                            chat.current = session.key.clone();
                            chat.sessions.insert(0, session);
                        }
                        match message {
                            Ok(message) => {
                                if let Some(id) = queued {
                                    chat.composer.remove_queued(id);
                                }
                                if let Some((text, files, skill)) = submitted {
                                    chat.composer.skill.take_if(|current| Some(&*current) == skill.as_ref());
                                    chat.composer.files.retain(|file| !files.contains(&file.id));
                                    chat.composer.file_issues.clear();
                                    if let Some(input) = chat.composer.input.as_ref()
                                        && input.read(cx).value().as_ref() == text
                                    {
                                        input.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
                                    }
                                }
                                if answered {
                                    chat.composer.answers.clear();
                                }
                                if chat.session().is_some_and(|s| s.status == "running") {
                                    chat.read_next.push(message.seq);
                                }
                                merge_messages(&mut chat.messages, vec![message]);
                                chat.reading = false;
                                if let Some(session) = chat.sessions.iter_mut().find(|s| s.key == chat.current) {
                                    session.pending = true;
                                }
                                this.ensure_chat_files(cx);
                            }
                            Err(err) => {
                                if matches!(err, Error::Status { status: 408 | 500.., .. } | Error::Decode(_) | Error::Network(_)) {
                                    chat.composer.mark_unconfirmed(queued);
                                }
                                this.cancel_close();
                                toast::error(cx, failure_text(&err, &t(fallback)));
                                this.assistant_error(Some(&err), true, cx);
                            }
                        }
                        this.poll_assistant(false, cx);
                    }
                    Ok(Ok(ChatReply::Deleted)) => {
                        if let Some(session) = chat.session() {
                            chat.keep_draft(&session.key.clone(), session_title(session), cx);
                        }
                        chat.sessions.retain(|s| s.key != chat.current);
                        chat.activity.unread.remove(&chat.current);
                        chat.activity.rewind(&chat.current);
                        let id = chat.sessions.first().map(|s| s.key.clone()).unwrap_or_default();
                        this.choose_conversation(id, cx);
                    }
                    Ok(Ok(ChatReply::Changed(sessions))) => {
                        this.cancel_close();
                        toast::error(cx, t("canvasAgent.activity.changed"));
                        if let Some(sessions) = sessions {
                            this.update_conversations(sessions, true, cx);
                        } else {
                            this.poll_assistant(false, cx);
                        }
                    }
                    Ok(Ok(ChatReply::Card(key, data))) => {
                        if let Some(card) = chat.messages.iter_mut().find(|m| m.content["key"] == key)
                            && data["key"] == key
                            && data["status"].is_string()
                        {
                            card.content = data;
                        }
                        chat.composer.answers.remove(&key);
                        if chat.composer.decline.as_ref().is_some_and(|(id, _)| *id == key) {
                            chat.composer.decline = None;
                        }
                        this.poll_assistant(false, cx);
                    }
                    Ok(Err(err)) => {
                        if session_request {
                            chat.activity.failed(Some(&err));
                        }
                        this.cancel_close();
                        toast::error(cx, failure_text(&err, &t(fallback)));
                        this.assistant_error(Some(&err), session_request, cx);
                        this.poll_assistant(false, cx);
                    }
                    Err(_) => {
                        chat.composer.mark_unconfirmed(queued);
                        chat.pause_queues();
                        this.cancel_close();
                        toast::error(cx, t(fallback));
                    }
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rename_conversation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.assistant.saving {
            return;
        }
        let Some(initial) = self.assistant.session().cloned() else { return };
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.title.clone()).validate(|s, _| s.chars().count() <= 120));
        cx.subscribe_in(&input, window, move |this, source, event: &InputEvent, window, cx| {
            if this.assistant.rename.as_ref() != Some(source) || !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                return;
            }
            this.assistant.rename = None;
            let title = source.read(cx).value().trim().to_owned();
            if !title.is_empty() && title != initial.title {
                this.assistant_action(ChatAction::Rename(initial.clone(), title), window, cx);
            }
            cx.notify();
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.assistant.rename = Some(input);
        cx.notify();
    }

    pub(super) fn conversations(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut list = div().id("canvas-sessions").flex_1().min_h_0().overflow_y_scroll().px(px(10.)).children(self.saved_drafts(cx));
        for (i, session) in self.assistant.sessions.iter().enumerate() {
            let id = session.key.clone();
            let selected = id == self.assistant.current;
            let mut item =
                div().h_flex().h(px(38.)).gap(px(4.)).items_center().rounded(px(10.)).when(selected, |el| el.bg(p.surface_hover));
            if selected && let Some(input) = &self.assistant.rename {
                list = list.child(item.child(Input::new(input).aria_label(t("agent.chat.renameSession"))).on_key_down(cx.listener(
                    |this, event: &KeyDownEvent, window, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.assistant.rename = None;
                            this.focus.focus(window, cx);
                            cx.notify();
                        }
                    },
                )));
                continue;
            }
            item = item.child(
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
            item = item.child(if session.busy() {
                div().flex_none().t_caption().text_color(p.accent).child(step(session))
            } else if session.status == "idle" {
                div().flex_none().t_caption().text_color(p.tertiary).child(crate::chat::time::ago(&session.updated_at))
            } else {
                div().flex_none().size(px(6.)).rounded_full().bg(p.accent)
            });
            if self.assistant.activity.unread.contains(&session.key) {
                item = item.child(div().t_caption().text_color(p.accent).child(t("canvasAgent.activity.badge")));
            }
            let draft = if selected { Some(&self.assistant.composer) } else { self.assistant.drafts.get(&session.key) };
            if let Some(draft) = draft.filter(|d| !d.queue.is_empty()) {
                let count = draft.queue.len().to_string();
                let color = if draft.paused.is_some() { p.warning } else { p.secondary };
                item = item.child(div().t_caption().text_color(color).child(t_with("canvasAgent.activity.queued", &[("count", count)])));
            }
            if selected {
                item = item.child(
                    live::action("board-session-rename", "edit", "agent.chat.renameSession", p)
                        .on_click(cx.listener(|this, _, window, cx| this.rename_conversation(window, cx))),
                );
            }
            if selected {
                let title = session_title(session);
                let initial = session.clone();
                item = item.child(live::action("board-session-delete", "delete", "agent.chat.delete", p).on_click(cx.listener(
                    move |_, _, _, cx| {
                        let this = cx.weak_entity();
                        let initial = initial.clone();
                        dialog::confirm(
                            cx,
                            dialog::Confirm {
                                title: t("agent.chat.delete").into(),
                                text: t_with("canvas.chat.deleteText", &[("name", title.clone())]).into(),
                                ok: t("common.delete").into(),
                                danger: true,
                                on_ok: Rc::new(move |window, cx| {
                                    let _ = this.update(cx, |this, cx| {
                                        if this.assistant.current == initial.key {
                                            this.assistant_action(ChatAction::Delete(initial.clone()), window, cx);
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
}
