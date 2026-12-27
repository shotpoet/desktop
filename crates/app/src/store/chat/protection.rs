//! 回退、重试和编辑重发都按消息序号改写对话。操作前核对原消息、最新进度和项目版本

use super::*;
use shotpoet_core::api::Client;

#[derive(Clone, PartialEq)]
pub struct HistoryTarget {
    project: String,
    version: i64,
    session: String,
    rewinds: i64,
    pending: bool,
    latest: i64,
    seq: i64,
    created_at: String,
    content: serde_json::Value,
}

impl HistoryTarget {
    pub(crate) fn matches(&self, message: &Message) -> bool {
        message.seq == self.seq
            && message.role == "user"
            && message.kind == "text"
            && message.created_at == self.created_at
            && message.content == self.content
    }

    fn same_session(&self, session: &Session) -> bool {
        self.session == session.key && self.rewinds == session.rewinds && self.pending == session.pending && session.status != "running"
    }

    async fn unchanged(&self, client: &Client) -> Result<bool, Error> {
        let page = client.messages(&self.session, 0, PAGE, &[]).await?;
        if !self.same_session(&page.session) || page.messages.last().map(|m| m.seq) != Some(self.latest) {
            return Ok(false);
        }
        if let Some(original) = page.messages.iter().find(|m| m.seq == self.seq) {
            if !self.matches(original) {
                return Ok(false);
            }
        } else if page.has_more {
            let earlier = client.messages_before(&self.session, self.seq.saturating_add(1), 1).await?;
            if !self.same_session(&earlier.session) || !earlier.messages.iter().any(|m| self.matches(m)) {
                return Ok(false);
            }
        } else {
            return Ok(false);
        }
        Ok(client.project_version(&self.project).await? == self.version)
    }
}

impl AppStore {
    pub(crate) fn history_target(&self, seq: i64) -> Option<HistoryTarget> {
        let board = self.board.as_ref()?;
        let session = self.session.as_ref()?;
        let original = self.messages.iter().find(|m| m.seq == seq && m.role == "user" && m.kind == "text")?;
        if !self.agent_available()
            || self.acct.changing_team
            || self.agent_exit_pending()
            || self.project.as_ref() != Some(&board.project.key)
            || session.status == "running"
            || self.chat.history.rewinds != Some(session.rewinds)
            || self.chat.busy
            || !self.chat.local.is_empty()
            || self.chat.dispatching.contains(&session.key)
            || original.content["checkpoint"].as_str().is_none_or(str::is_empty)
        {
            return None;
        }
        Some(HistoryTarget {
            project: board.project.key.clone(),
            version: board.project.version,
            session: session.key.clone(),
            rewinds: session.rewinds,
            pending: session.pending,
            latest: self.messages.last()?.seq,
            seq,
            created_at: original.created_at.clone(),
            content: original.content.clone(),
        })
    }

    pub(crate) fn history_changed(&mut self, cx: &mut Context<Self>) {
        if !self.agent_available() || self.acct.changing_team || self.agent_exit_pending() {
            return;
        }
        self.chat_toast(t("agentDrafts.historyChanged"), false, cx);
        self.poke(cx);
        self.check_board(cx);
    }

    fn check_history(
        &mut self,
        target: HistoryTarget,
        action: impl FnOnce(&mut Self, i64, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.history_target(target.seq).as_ref() != Some(&target) {
            self.history_changed(cx);
            return;
        }
        let client = self.client.clone();
        let expected = target.clone();
        self.chat_action(cx, async move { expected.unchanged(&client).await }, move |this, result, cx| match result {
            Ok(true) if this.history_target(target.seq).as_ref() == Some(&target) => action(this, target.seq, cx),
            Ok(_) => this.history_changed(cx),
            Err(error) => {
                if matches!(error, Error::Unauthorized | Error::Status { status: 403 | 404, .. }) {
                    this.fail(&error, cx);
                }
                this.chat_toast(t("agentDrafts.historyUnavailable"), false, cx);
            }
        });
    }

    pub(crate) fn rewind(&mut self, target: HistoryTarget, cx: &mut Context<Self>) {
        self.check_history(target, Self::apply_rewind, cx);
    }

    pub(crate) fn retry_message(&mut self, target: HistoryTarget, cx: &mut Context<Self>) {
        self.check_history(target, |this, seq, cx| this.apply_replace(seq, None, cx), cx);
    }

    pub(crate) fn edit_message(
        &mut self,
        target: HistoryTarget,
        text: String,
        unchanged: impl FnOnce(&App, &str) -> bool + 'static,
        cx: &mut Context<Self>,
    ) {
        self.check_history(
            target,
            move |this, seq, cx| {
                if unchanged(cx, &text) {
                    this.apply_replace(seq, Some(text), cx);
                } else {
                    this.chat_toast(t("agentDrafts.editInterrupted"), false, cx);
                }
            },
            cx,
        );
    }
}
