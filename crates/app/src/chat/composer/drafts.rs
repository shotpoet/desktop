//! 输入与异步附件均归入开始操作时的项目和会话，只保存在当前工作区的内存中

use std::collections::HashMap;

use super::*;
use crate::store::Selection;

#[derive(Default)]
pub(super) struct Drafts {
    pub(super) bound: Option<Conversation>,
    pub(super) saved: HashMap<Conversation, Draft>,
    failed: HashMap<Conversation, Vec<Draft>>,
    reads: HashMap<u64, Conversation>,
    next_read: u64,
}

impl Drafts {
    pub(super) fn new(bound: Option<Conversation>) -> Self {
        Self { bound, ..Default::default() }
    }

    pub(super) fn discard(&mut self, key: &Conversation) {
        self.saved.retain(|k, _| !key.covers(k));
        self.failed.retain(|k, _| !key.covers(k));
        self.reads.retain(|_, k| !key.covers(k));
    }
}

fn filled(draft: &Draft) -> bool {
    !draft.text.trim().is_empty() || !draft.files.is_empty() || draft.skill.is_some()
}

impl Composer {
    pub(in crate::chat) fn saved_conversations(&self) -> impl Iterator<Item = &Conversation> {
        self.drafts.saved.iter().filter(|(_, draft)| filled(draft)).map(|(key, _)| key).chain(self.drafts.failed.keys())
    }

    pub(in crate::chat) fn restore_conversation(
        &mut self,
        old: &Conversation,
        key: Conversation,
        extra: Vec<Draft>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let drafts =
            self.drafts.saved.remove(old).into_iter().filter(filled).chain(self.drafts.failed.remove(old).unwrap_or_default()).chain(extra);
        for draft in drafts {
            self.keep_failed(key.clone(), draft, window, cx);
        }
    }

    pub(in crate::chat) fn has_unsent(&self, cx: &App) -> bool {
        self.ready(cx) || self.drafts.saved.values().any(filled) || !self.drafts.failed.is_empty()
    }

    pub(super) fn current_conversation(&self, cx: &App) -> Option<Conversation> {
        let store = self.store.read(cx);
        store.conversation().filter(|key| self.drafts.bound.as_ref() == Some(key) && store.agent_available())
    }

    pub(super) fn reading(&self) -> bool {
        self.drafts.reads.values().any(|key| self.drafts.bound.as_ref() == Some(key))
    }

    pub(super) fn can_send(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        self.ready(cx)
            && !self.reading()
            && !store.agent_exit_pending()
            && !store.chat.busy
            && self.current_conversation(cx).is_some_and(|key| !key.session.is_empty() || !store.chat.creating(&key.project))
    }

    pub(super) fn begin_read(&mut self, cx: &mut Context<Self>) -> Option<u64> {
        let key = self.current_conversation(cx)?;
        self.drafts.next_read += 1;
        self.drafts.reads.insert(self.drafts.next_read, key);
        self.store.update(cx, |store, cx| {
            store.chat.file_reads += 1;
            cx.notify();
        });
        Some(self.drafts.next_read)
    }

    pub(super) fn finish_read(&mut self, read: u64, files: Vec<(String, Vec<u8>)>, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| {
            store.chat.file_reads -= 1;
            cx.notify();
        });
        if let Some(key) = self.drafts.reads.remove(&read)
            && !files.is_empty()
            && self.store.read(cx).agent_available()
        {
            self.attach_files(key, files, cx);
        }
    }

    pub(super) fn first_conversation(&mut self, key: &Conversation, window: &mut Window, cx: &mut Context<Self>) {
        let old = Conversation { project: key.project.clone(), session: String::new() };
        for target in self.drafts.reads.values_mut() {
            if *target == old {
                *target = key.clone();
            }
        }
        if let Some(items) = self.drafts.failed.remove(&old) {
            self.drafts.failed.entry(key.clone()).or_default().extend(items);
        }
        if self.drafts.bound.as_ref() == Some(&old) && self.store.read(cx).conversation().as_ref() == Some(key) {
            self.drafts.bound = Some(key.clone());
        } else if let Some(draft) = self.drafts.saved.remove(&old) {
            self.keep_failed(key.clone(), draft, window, cx);
        }
        cx.notify();
    }

    pub(super) fn switch_draft(&mut self, selection: Selection, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.store.read(cx).conversation();
        if next == self.drafts.bound {
            self.store.update(cx, |store, _| store.selection = selection);
            return;
        }
        self.results = None;
        self.skills_open = false;
        self.model_open = false;
        self.picker = None;
        if let Some(key) = self.drafts.bound.take() {
            let mut draft = self.snapshot(cx);
            draft.selection = selection;
            if filled(&draft) || !draft.selection.picked.is_empty() || draft.selection.changed || draft.selection.scoped {
                self.drafts.saved.insert(key, draft);
            }
        }
        self.drafts.bound = next.clone();
        if let Some(draft) = next.and_then(|key| self.drafts.saved.remove(&key)) {
            self.apply(draft, window, cx);
        } else {
            self.clear(window, cx);
        }
    }

    /// 已写入另一条消息时，发送失败的内容单独保留，用户可逐条恢复
    pub(in crate::chat) fn keep_failed(&mut self, key: Conversation, mut draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let active = self.drafts.bound.as_ref() == Some(&key);
        if active && !self.ready(cx) && !self.reading() {
            draft.selection.merge(self.store.read(cx).selection.clone());
            self.apply(draft, window, cx);
        } else if !active && !self.drafts.saved.get(&key).is_some_and(filled) && !self.drafts.reads.values().any(|k| *k == key) {
            if let Some(other) = self.drafts.saved.remove(&key) {
                draft.selection.merge(other.selection);
            }
            self.drafts.saved.insert(key, draft);
        } else {
            self.drafts.failed.entry(key).or_default().push(draft);
        }
        cx.notify();
    }

    fn take_failed(&mut self, key: &Conversation, restore: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.current_conversation(cx).as_ref() != Some(key) || self.reading() {
            return;
        }
        if restore && self.ready(cx) {
            self.store.update(cx, |store, cx| store.chat_toast(t("agentDrafts.occupied"), false, cx));
            return;
        }
        let Some(items) = self.drafts.failed.get_mut(key) else { return };
        let mut draft = items.remove(0);
        if items.is_empty() {
            self.drafts.failed.remove(key);
        }
        if restore {
            draft.selection.merge(self.store.read(cx).selection.clone());
            self.apply(draft, window, cx);
            self.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn draft_notice(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.reading() {
            return Some(div().mb(px(8.)).t_caption().text_color(p.secondary).child(t("agentDrafts.reading")).into_any_element());
        }
        let key = self.drafts.bound.clone()?;
        let items = self.drafts.failed.get(&key)?;
        let first = items.first()?;
        let restore_key = key.clone();
        let text = if !first.text.trim().is_empty() {
            first.text.trim()
        } else {
            first.files.first().map(|file| file.name.as_str()).or(first.skill.as_deref()).unwrap_or_default()
        };
        Some(
            div()
                .h_flex()
                .gap(px(8.))
                .mb(px(8.))
                .t_caption()
                .items_center()
                .child(div().flex_none().text_color(p.warning).child(t_with("agentDrafts.failed", &[("count", items.len().to_string())])))
                .child(div().flex_1().min_w_0().truncate().text_color(p.secondary).child(text.chars().take(100).collect::<String>()))
                .child(
                    div()
                        .id("restore-unsent")
                        .flex_none()
                        .cursor_pointer()
                        .text_color(p.accent)
                        .child(t("agentDrafts.restore"))
                        .on_click(cx.listener(move |this, _, window, cx| this.take_failed(&restore_key, true, window, cx))),
                )
                .child(
                    div()
                        .id("remove-unsent")
                        .flex_none()
                        .cursor_pointer()
                        .child(icon("close", 14, p.tertiary))
                        .tip(t("common.delete"))
                        .on_click(cx.listener(move |this, _, window, cx| this.take_failed(&key, false, window, cx))),
                )
                .into_any_element(),
        )
    }
}
