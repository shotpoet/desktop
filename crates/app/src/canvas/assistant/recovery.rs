//! 已关闭对话中的本机草稿只保留到离开当前画布。恢复到新对话时不发送消息

use super::*;
use composer::Composer;

pub(super) struct Saved {
    title: String,
    composer: Composer,
}

impl Composer {
    pub(super) fn pause_queue(&mut self) {
        if !self.queue.is_empty() {
            self.paused = true;
        }
    }

    // 新对话无法继续提交原卡片，把手动填写的内容附在原输入之后
    fn recover_answers(&mut self, window: &mut Window, cx: &mut Context<Canvas>) {
        let mut notes = self.answers.values().flat_map(|card| card.replies(cx)).collect::<Vec<_>>();
        self.answers.clear();
        if let Some((_, input)) = self.decline.take() {
            let note = input.read(cx).value().trim().to_owned();
            if !note.is_empty() {
                notes.push(note);
            }
        }
        if !notes.is_empty()
            && let Some(input) = &self.input
        {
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
        self.queue_ready = false;
        self.composer.pause_queue();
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
            saved.composer.recover_answers(window, cx);
            self.drafts.insert(id, saved.composer);
        }
    }
}

impl Canvas {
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
