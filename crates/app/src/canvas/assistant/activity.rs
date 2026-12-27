//! 当前画布内按对话记录已读的操作序号。其他对话只核对摘要，不加载消息

use std::{collections::BTreeSet, time::Instant};

use super::*;

#[derive(Default)]
pub(super) struct Activity {
    listed: bool,
    pub(super) list_failed: bool,
    latest: BTreeMap<String, i64>,
    pub(super) unread: BTreeSet<String>,
    retry_at: Option<Instant>,
}

fn changed(before: &Session, after: &Session) -> bool {
    before.title != after.title
        || before.updated_at != after.updated_at
        || before.status != after.status
        || before.pending != after.pending
        || before.rewinds != after.rewinds
}

impl Activity {
    pub(super) fn limited(&self) -> bool {
        self.retry_at.is_some_and(|until| until > Instant::now())
    }

    pub(super) fn failed(&mut self, error: Option<&Error>) {
        if let Some(Error::RateLimited { retry_after, .. }) = error {
            self.retry_at = Instant::now().checked_add(Duration::from_secs(retry_after.unwrap_or(60).max(1)));
        }
    }

    pub(super) fn observe_list(&mut self, current: &str, before: &[Session], after: &[Session]) -> bool {
        self.latest.retain(|id, _| after.iter().any(|s| s.key == *id));
        self.unread.retain(|id| after.iter().any(|s| s.key == *id));
        let mut refresh = false;
        for item in after {
            let old = before.iter().find(|s| s.key == item.key);
            if old.is_some_and(|s| s.rewinds != item.rewinds) {
                self.latest.remove(&item.key);
            }
            if self.listed && item.key != current && old.is_none_or(|s| changed(s, item)) {
                self.unread.insert(item.key.clone());
                refresh = true;
            }
        }
        self.listed = true;
        self.list_failed = false;
        refresh
    }

    pub(super) fn rewind(&mut self, id: &str) {
        self.latest.remove(id);
    }

    pub(super) fn observe_page(&mut self, id: &str, messages: &[Message]) -> bool {
        self.unread.remove(id);
        let known = self.latest.entry(id.to_owned()).or_default();
        let fresh = messages.iter().any(|m| m.seq > *known && m.kind == "operation");
        if let Some(last) = messages.iter().map(|m| m.seq).max() {
            *known = last.max(*known);
        }
        fresh
    }
}

impl ChatAction {
    pub(super) fn applies_to(&self, current: Option<&Session>) -> bool {
        match self {
            Self::Rename(old, _) => current.is_some_and(|s| s.key == old.key && s.title == old.title),
            Self::Delete(old) => current.is_some_and(|s| s.key == old.key && !s.busy() && !changed(old, s)),
            _ => true,
        }
    }
}
