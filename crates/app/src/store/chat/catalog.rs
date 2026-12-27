//! 项目快照中的会话目录，以及用户主动取回已删除会话的本地草稿

use super::*;
use crate::store::Board;

impl AppStore {
    /// 仅完整的项目快照能证明会话已删除，消息请求失败时不改目录
    pub(in crate::store) fn sync_sessions(&mut self, board: &Board, cx: &mut Context<Self>) {
        if self.project.as_deref() != Some(&board.project.key)
            || self.canvas_board.is_some()
            || self.chat.catalog_version.is_some_and(|version| version > board.project.version)
        {
            return;
        }
        self.chat.catalog_version = Some(board.project.version);
        let previous = self.session.as_ref().map(|s| s.key.clone());
        self.sessions = board
            .sessions
            .iter()
            .filter(|s| !self.chat.removed.iter().any(|c| c.project == board.project.key && (c.session.is_empty() || c.session == s.key)))
            .cloned()
            .collect();
        for session in &self.sessions {
            if Some(&session.key) == previous.as_ref() {
                self.session = Some(session.clone());
                return;
            }
        }
        if let Some(key) = previous {
            self.chat.stalled.insert(key);
        }
        if let Some(next) = self.sessions.first().map(|s| s.key.clone()) {
            self.select_session(&next, cx);
        } else if self.session.is_some() {
            self.shift_conversation(cx);
            self.reset_session();
        }
    }

    pub(crate) fn missing_conversation(&self, key: &Conversation) -> bool {
        self.agent_available()
            && self.project.as_ref() == Some(&key.project)
            && self
                .board
                .as_ref()
                .is_some_and(|board| board.project.key == key.project && self.chat.catalog_version == Some(board.project.version))
            && !self.chat.removed.iter().any(|entry| entry.covers(key))
            && if key.session.is_empty() {
                !self.sessions.is_empty() && !self.chat.creating(&key.project)
            } else {
                !self.sessions.iter().any(|s| s.key == key.session)
            }
    }

    pub(crate) fn missing_queues(&self) -> impl Iterator<Item = Conversation> + '_ {
        self.chat
            .queue_projects
            .iter()
            .filter(|(session, _)| self.chat.queues.get(*session).is_some_and(|items| !items.is_empty()))
            .map(|(session, project)| Conversation { session: session.clone(), project: project.clone() })
            .filter(|key| self.missing_conversation(key))
    }

    /// 恢复仅新建空会话，排队内容一同转成草稿，逐条由用户确认发送
    pub(crate) fn recover_conversation(&mut self, key: Conversation, cx: &mut Context<Self>) {
        if !self.missing_conversation(&key) || self.acct.changing_team || self.agent_exit_pending() {
            return;
        }
        if self.agent_sending() {
            self.chat_toast(t("agentExit.sending"), false, cx);
            return;
        }
        let client = self.client.clone();
        let epoch = self.epoch;
        let project = key.project.clone();
        self.chat.pending += 1;
        self.chat.creating.insert(project.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_session(&project, "").await }).await;
            let _ = this.update(cx, |this, cx| {
                this.chat.pending -= 1;
                this.chat.creating.remove(&key.project);
                cx.notify();
                if !this.agent_available() || this.acct.changing_team || this.chat.removed.iter().any(|entry| entry.covers(&key)) {
                    return;
                }
                let active = this.epoch == epoch && this.missing_conversation(&key);
                let session = match result {
                    Ok(Ok(created)) if !created.key.is_empty() && created.key != key.session => created,
                    _ if !active => return,
                    Ok(Err(error)) => {
                        this.chat_toast(failure_text(&error, &t("agent.chat.createFailed")), false, cx);
                        return;
                    }
                    _ => {
                        this.chat_toast(t("agent.chat.createFailed"), false, cx);
                        return;
                    }
                };
                let created = session.key.clone();
                let target = Conversation { project: key.project.clone(), session: created.clone() };
                if this.chat.removed.iter().any(|entry| entry.covers(&target)) {
                    return;
                }
                // 离开后读到新会话的回执时只移动本地草稿，保留当前项目和会话
                if this.project.as_ref() == Some(&key.project) && this.board.is_some() {
                    if !this.sessions.iter().any(|item| item.key == created) {
                        this.sessions.insert(0, session);
                    }
                    if active {
                        this.select_session(&created, cx);
                    }
                }
                this.chat.queue_projects.remove(&key.session);
                this.chat.stalled.remove(&key.session);
                let drafts = this.chat.queues.remove(&key.session).unwrap_or_default().into_iter().map(|item| item.draft).collect();
                cx.emit(StoreEvent::RecoveredConversation(key, created, drafts));
            });
        })
        .detach();
    }
}
