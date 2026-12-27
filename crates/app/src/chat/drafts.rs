//! 切换会话时保留正在编辑的消息、手填答案、修改原因和结果卡引用

use super::*;

mod recovery;
use crate::store::chat::{Conversation, Draft};

#[derive(Default)]
struct View {
    editing: Option<Editing>,
    cards: CardUi,
    typing: String,
    changes: Option<(String, String)>,
}

pub(super) struct Views {
    bound: Option<Conversation>,
    saved: HashMap<Conversation, View>,
}

impl Views {
    pub(super) fn new(bound: Option<Conversation>) -> Self {
        Self { bound, saved: HashMap::new() }
    }

    pub(super) fn discard(&mut self, key: &Conversation) {
        self.saved.retain(|k, _| !key.covers(k));
    }
}

impl Editing {
    fn changed(&self, cx: &App) -> bool {
        let value = self.editor.read(cx).value();
        !value.trim().is_empty() && value.trim() != self.original.trim()
    }
}

impl CardUi {
    fn filled(&self, cx: &App) -> bool {
        self.question.values().any(|ui| ui.answers.values().any(|answer| answer.option.is_some() || !answer.text.trim().is_empty()))
            || self.reason.values().any(|input| !input.read(cx).value().trim().is_empty())
    }

    fn retain_pending(&mut self, messages: &[Message]) {
        if self.question.is_empty() && self.reason.is_empty() {
            return;
        }
        self.question
            .retain(|key, _| messages.iter().any(|m| m.kind == "question" && m.content["key"] == *key && m.content["status"] == "open"));
        self.reason.retain(|id, _| {
            let Some((kind, key)) = id.split_once('-') else { return false };
            messages.iter().any(|m| {
                m.content["key"] == key
                    && match kind {
                        "confirm" => m.kind == "confirmation" && m.content["status"] == "open",
                        "plan" => m.kind == "plan" && m.content["status"] == "pending",
                        _ => false,
                    }
            })
        });
    }
}

impl ChatPanel {
    pub(super) fn unsent(&self, cx: &App) -> bool {
        self.composer.read(cx).has_unsent(cx)
            || self.editing.as_ref().is_some_and(|edit| edit.changed(cx))
            || self.cards.filled(cx)
            || self.views.saved.values().any(|view| view.unsent(cx))
    }

    pub(super) fn switch_view(&mut self, cx: &mut Context<Self>) {
        let next = self.store.read(cx).conversation();
        if self.views.bound == next {
            return;
        }
        if let Some(key) = self.views.bound.take() {
            let editing = self.editing.take().filter(|edit| edit.changed(cx));
            if editing.is_some() || self.cards.filled(cx) || self.changes.is_some() || !self.typing.is_empty() {
                let view = View {
                    editing,
                    cards: std::mem::take(&mut self.cards),
                    typing: std::mem::take(&mut self.typing),
                    changes: self.changes.take(),
                };
                self.views.saved.insert(key, view);
            }
        }
        self.views.bound = next.clone();
        let view = next.and_then(|key| self.views.saved.remove(&key)).unwrap_or_default();
        self.editing = view.editing;
        self.cards = view.cards;
        self.typing = view.typing;
        self.changes = view.changes;
        cx.notify();
    }

    /// 队友回退或重发后，序号可能已指向另一条消息。手改的文字保留为普通草稿
    pub(super) fn check_edit(&mut self, snap: &Snap, window: &mut Window, cx: &mut Context<Self>) {
        self.cards.retain_pending(&snap.messages);
        let Some(editing) = &mut self.editing else { return };
        let current = snap.messages.iter().find(|message| message.seq == editing.seq);
        if current.is_none() && editing.seq < snap.before {
            return;
        }
        let original = current.filter(|m| m.role == "user" && m.kind == "text").and_then(|m| m.content["text"].as_str());
        if current.is_some_and(|message| editing.target.matches(message)) {
            if let Some(latest) = self.store.read(cx).history_target(editing.seq)
                && latest != editing.target
            {
                editing.target = latest;
                editing.review = true;
            }
            return;
        }
        if let Some(key) = self.views.bound.clone()
            && editing.changed(cx)
        {
            let text = editing.editor.read(cx).value().to_string();
            if original != Some(&text) {
                let draft = Draft { text, ..Default::default() };
                self.composer.update(cx, |composer, cx| composer.keep_failed(key, draft, window, cx));
                self.store.update(cx, |store, cx| {
                    let changed = t("agentDrafts.historyChanged");
                    store.chat.toasts.retain(|toast| toast.text != changed);
                    store.chat_toast(t("agentDrafts.editedDraft"), false, cx);
                });
            }
        }
        self.editing = None;
    }
}
