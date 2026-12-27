use super::*;
use crate::chat::widgets::Tip;

impl View {
    pub(super) fn unsent(&self, cx: &App) -> bool {
        self.editing.is_some() || self.cards.filled(cx)
    }

    fn into_drafts(self, cx: &App) -> Vec<Draft> {
        let mut texts = Vec::new();
        if let Some(editing) = self.editing {
            texts.push(editing.editor.read(cx).value().to_string());
        }
        for input in self.cards.reason.into_values() {
            texts.push(input.read(cx).value().to_string());
        }
        for ui in self.cards.question.into_values() {
            let mut answers: Vec<_> = ui.answers.into_iter().collect();
            answers.sort_by(|a, b| a.0.cmp(&b.0));
            for (_, answer) in answers {
                texts.push(answer.option.unwrap_or(answer.text));
            }
        }
        texts.into_iter().filter(|text| !text.trim().is_empty()).map(|text| Draft { text, ..Default::default() }).collect()
    }
}

impl ChatPanel {
    pub(in crate::chat) fn orphan_notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        let composer = self.composer.read(cx);
        let key = self
            .views
            .saved
            .iter()
            .filter(|(_, view)| view.unsent(cx))
            .map(|(key, _)| key)
            .chain(composer.saved_conversations())
            .filter(|key| store.missing_conversation(key))
            .cloned()
            .chain(store.missing_queues())
            .min_by(|a, b| a.session.cmp(&b.session))?;
        let creating = store.chat.creating(&key.project);
        Some(
            div()
                .mx(px(12.))
                .mb(px(6.))
                .rounded(px(10.))
                .p(px(8.))
                .bg(p.alpha1)
                .h_flex()
                .items_center()
                .gap(px(8.))
                .t_caption()
                .child(div().flex_1().min_w_0().text_color(p.secondary).child(t(if key.session.is_empty() {
                    "agentDrafts.unassigned"
                } else {
                    "agentDrafts.missing"
                })))
                .child(
                    div()
                        .id("recover-deleted-session")
                        .flex_none()
                        .text_color(p.accent)
                        .child(t("agentDrafts.recover"))
                        .tip(t("agentDrafts.recoverHelp"))
                        .when(creating, |item| item.opacity(0.5))
                        .when(!creating, |item| {
                            item.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                this.store.update(cx, |store, cx| store.recover_conversation(key.clone(), cx));
                            }))
                        }),
                )
                .into_any_element(),
        )
    }

    pub(in crate::chat) fn bring_back(
        &mut self,
        key: &Conversation,
        created: &str,
        queued: &[Draft],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = Conversation { project: key.project.clone(), session: created.to_owned() };
        let mut extra = self.views.saved.remove(key).map(|view| view.into_drafts(cx)).unwrap_or_default();
        extra.extend_from_slice(queued);
        self.composer.update(cx, |composer, cx| composer.restore_conversation(key, target, extra, window, cx));
        cx.notify();
    }
}
