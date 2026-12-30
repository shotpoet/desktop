//! 已关闭对话中的本机草稿只保留到离开当前画布。恢复到新对话时不发送消息

use super::*;
use composer::Composer;

pub(super) struct Saved {
    title: String,
    pub(super) composer: Composer,
}

impl Composer {
    pub(super) fn pause_queue(&mut self) {
        if !self.queue.is_empty() {
            self.paused.get_or_insert("canvasAgent.recovery.paused");
        }
    }

    pub(super) fn keep_decline(&mut self, cx: &App) {
        if let Some((_, input)) = self.decline.take() {
            let note = input.read(cx).value().trim().to_owned();
            if !note.is_empty() {
                self.unsent_replies.push(note);
            }
        }
    }

    pub(super) fn keep_closed_replies(&mut self, messages: &[Message], cx: &App) {
        let open = |id: &str| messages.iter().any(|m| m.content["key"] == id && pending(m));
        self.answers.retain(|id, card| {
            if open(id) {
                return true;
            }
            self.unsent_replies.extend(card.replies(cx));
            false
        });
        if self.decline.as_ref().is_some_and(|(id, _)| !open(id)) {
            self.keep_decline(cx);
        }
    }

    fn append_replies(&mut self, window: &mut Window, cx: &mut Context<Canvas>) {
        if !self.unsent_replies.is_empty()
            && let Some(input) = &self.input
            && !input.read(cx).is_composing()
        {
            let notes = std::mem::take(&mut self.unsent_replies);
            input.update(cx, |editor, cx| {
                let value = editor.value();
                let end = gpui_kit::component::input::Position {
                    line: value.matches('\n').count() as u32,
                    character: value.rsplit('\n').next().unwrap_or_default().encode_utf16().count() as u32,
                };
                let prefix = if value.is_empty() { "" } else { "\n" };
                editor.set_cursor_position(end, window, cx);
                editor.insert(format!("{prefix}{}", notes.join("\n")), window, cx);
            });
        }
    }
}

impl Assistant {
    pub(super) fn pause_queues(&mut self) {
        self.pause_current_queue();
        for draft in self.drafts.values_mut() {
            draft.pause_queue();
        }
    }

    pub(super) fn keep_draft(&mut self, id: &str, title: String, cx: &App) {
        let mut composer = if id == self.current {
            std::mem::take(&mut self.composer)
        } else if let Some(draft) = self.drafts.remove(id) {
            draft
        } else {
            return;
        };
        composer.reading = false;
        if !composer.unsent(cx) {
            return;
        }
        composer.pause_queue();
        composer.picker = Default::default();
        self.saved.insert(super::super::new_key(), Saved { title, composer });
    }

    pub(super) fn reconcile(&mut self, sessions: Vec<Session>, cx: &App) {
        let mut removed = Vec::new();
        for old in &self.sessions {
            if let Some(new) = sessions.iter().find(|s| s.key == old.key) {
                if new.rewinds != old.rewinds
                    && let Some(draft) = self.drafts.get_mut(&old.key)
                {
                    draft.pause_queue();
                }
            } else {
                removed.push((old.key.clone(), session_title(old)));
            }
        }
        for (id, title) in removed {
            self.keep_draft(&id, title, cx);
        }
        self.sessions = sessions;
    }

    pub(super) fn restore_draft(&mut self, key: &str, id: String, window: &mut Window, cx: &mut Context<Canvas>) {
        if let Some(mut saved) = self.saved.remove(key) {
            saved.composer.keep_closed_replies(&[], cx);
            saved.composer.append_replies(window, cx);
            self.drafts.insert(id, saved.composer);
        }
    }
}

impl Canvas {
    pub(super) fn unsent_replies(&self, p: Palette, cx: &mut Context<Self>) -> Div {
        let chat = &self.assistant;
        let text = chat.composer.unsent_replies.join("\n");
        let session = chat.current.clone();
        let source = chat.composer.input.clone();
        div().v_flex().gap(px(4.)).t_caption().child(div().text_color(p.secondary).child(t("canvasAgent.recovery.replies"))).child(
            div()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .child(div().id("chat-reply-preview").min_w_0().flex_1().max_h(px(54.)).overflow_y_scroll().child(text))
                .child(button::outline("chat-replies-insert", t("canvasAgent.recovery.insert")).small().disabled(chat.saving).on_click(
                    cx.listener(move |this, _, window, cx| {
                        if this.can_import(cx) && !this.assistant.saving && this.assistant.composer.input == source {
                            this.assistant.composer.append_replies(window, cx);
                            cx.notify();
                        }
                    }),
                ))
                .when(!chat.saving, |row| {
                    row.child(live::action("chat-replies-discard", "delete", "canvasAgent.recovery.discardReplies", p).on_click(
                        cx.listener(move |canvas, _, _, cx| {
                            if canvas.assistant.current != session || canvas.assistant.saving {
                                return;
                            }
                            let this = cx.weak_entity();
                            let session = session.clone();
                            let original = canvas.assistant.composer.unsent_replies.clone();
                            dialog::confirm(
                                cx,
                                dialog::Confirm {
                                    title: t("canvasAgent.recovery.discardReplies").into(),
                                    text: t("canvasAgent.recovery.confirmReplies").into(),
                                    ok: t("common.delete").into(),
                                    danger: true,
                                    on_ok: Rc::new(move |_, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            let chat = &mut this.assistant;
                                            if !chat.saving && chat.current == session && chat.composer.unsent_replies == original {
                                                chat.composer.unsent_replies.clear();
                                                cx.notify();
                                            }
                                        });
                                    }),
                                },
                            );
                        }),
                    ))
                }),
        )
    }

    pub(super) fn saved_drafts(&self, cx: &mut Context<Self>) -> Option<Div> {
        let saved = &self.assistant.saved;
        if saved.is_empty() {
            return None;
        }
        let p = cx.theme();
        let title = t_with("canvasAgent.recovery.count", &[("count", saved.len().to_string())]);
        if !self.assistant.menu {
            return Some(div().px(px(12.)).pb(px(8.)).child(
                button::outline("chat-drafts-review", title).small().disabled(self.assistant.saving).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.assistant.menu = true;
                        this.read_conversations(cx);
                        cx.notify();
                    },
                )),
            ));
        }
        let rows = saved.iter().enumerate().map(|(index, (key, saved))| {
            let restore = key.clone();
            let discard = key.clone();
            let name = saved.title.clone();
            div()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .min_w_0()
                .child(
                    div()
                        .id(("chat-draft-name", index))
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .tooltip(tooltip::text(name.clone()))
                        .child(name.clone()),
                )
                .child(
                    button::outline(("chat-draft-restore", index), t("canvasAgent.recovery.restore"))
                        .small()
                        .disabled(self.assistant.saving || self.assistant.loading || self.assistant.failed)
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.assistant_action(ChatAction::Restore(restore.clone()), window, cx)),
                        ),
                )
                .when(!self.assistant.saving, |row| {
                    row.child(live::action(("chat-draft-discard", index), "delete", "canvasAgent.recovery.discard", p).on_click(
                        cx.listener(move |_, _, _, cx| {
                            let this = cx.weak_entity();
                            let discard = discard.clone();
                            dialog::confirm(
                                cx,
                                dialog::Confirm {
                                    title: t("canvasAgent.recovery.discard").into(),
                                    text: t_with("canvasAgent.recovery.confirm", &[("name", name.clone())]).into(),
                                    ok: t("common.delete").into(),
                                    danger: true,
                                    on_ok: Rc::new(move |_, cx| {
                                        let _ = this.update(cx, |this, cx| {
                                            if this.owner() && !this.assistant.saving {
                                                this.assistant.saved.remove(&discard);
                                                cx.notify();
                                            }
                                        });
                                    }),
                                },
                            )
                        }),
                    ))
                })
        });
        Some(
            div()
                .v_flex()
                .p(px(8.))
                .gap(px(6.))
                .t_caption()
                .bg(p.background)
                .rounded(px(10.))
                .child(div().t_body_strong().child(title))
                .child(div().text_color(p.secondary).child(t("canvasAgent.recovery.note")))
                .children(rows),
        )
    }
}
