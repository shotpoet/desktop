//! 剧本批注随项目读取，消息送达后只移除本次引用的批注

use std::sync::Arc;

use shotpoet_core::agent::ScriptNoteInput;

use super::*;

impl AppStore {
    pub(crate) fn script_writable(&self, project: &str) -> bool {
        self.agent_available()
            && !self.agent_exit_pending()
            && !self.acct.changing_team
            && self.canvas_board.is_none()
            && self.project.as_deref() == Some(project)
            && self.board.as_ref().is_some_and(|board| board.project.key == project)
    }

    pub(crate) fn busy_notes(&self, project: &str) -> bool {
        self.chat.note_requests.contains(project)
    }

    pub(crate) fn delivered_note(&self, project: &str, key: &str) -> bool {
        self.chat.delivered_notes.contains(&(project.to_owned(), key.to_owned()))
    }

    pub(crate) fn add_script_note(&mut self, project: String, input: ScriptNoteInput, cx: &mut Context<Self>) -> Task<Result<(), Error>> {
        if !self.script_writable(&project) || !self.chat.note_requests.insert(project.clone()) {
            return Task::ready(Err(Error::Server(String::new())));
        }
        let client = self.client.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let api = client.clone();
            let key = project.clone();
            let result = shotpoet_core::spawn(async move { api.add_script_note(&key, &input).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&this.client, &client) {
                    return;
                }
                this.chat.note_requests.remove(&project);
                if !this.script_writable(&project) {
                    return;
                }
                if let Ok(item) = &result
                    && let Some(board) = &mut this.board
                    && !board.notes.iter().any(|note| note.key == item.key)
                {
                    board.notes.push(item.clone());
                }
                if matches!(&result, Err(Error::Status { status: 403 | 404, .. })) {
                    this.recheck_agent_access(cx);
                }
                cx.notify();
            });
            result.map(|_| ())
        })
    }

    pub(crate) fn remove_script_notes(
        &mut self,
        project: String,
        keys: Vec<String>,
        message: Option<String>,
        cx: &mut Context<Self>,
    ) -> Task<bool> {
        if !self.script_writable(&project)
            || keys.is_empty()
            || self.board.as_ref().is_none_or(|board| keys.iter().any(|key| !board.notes.iter().any(|note| &note.key == key)))
            || message.is_some() && keys.iter().any(|key| self.delivered_note(&project, key))
            || !self.chat.note_requests.insert(project.clone())
        {
            return Task::ready(false);
        }
        let client = self.client.clone();
        let receipt = message.map(|text| self.deliver_script_notes(text, cx));
        cx.notify();
        cx.spawn(async move |this, cx| {
            if let Some(receipt) = receipt {
                let sent = receipt.await.is_ok();
                let proceed = this.update(cx, |this, cx| {
                    if !Arc::ptr_eq(&client, &this.client) {
                        return false;
                    }
                    if sent {
                        this.chat.delivered_notes.extend(keys.iter().map(|key| (project.clone(), key.clone())));
                    }
                    if !sent || !this.script_writable(&project) {
                        this.chat.note_requests.remove(&project);
                        if !sent && this.script_writable(&project) {
                            this.chat_toast(t("agent.notes.sendFailed"), false, cx);
                        }
                        cx.notify();
                        return false;
                    }
                    true
                });
                if !proceed.unwrap_or(false) {
                    return false;
                }
            }
            let api = client.clone();
            let target = project.clone();
            let sent = keys.clone();
            let result = shotpoet_core::spawn(async move { api.remove_script_notes(&target, &sent).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if !Arc::ptr_eq(&client, &this.client) {
                    return;
                }
                this.chat.note_requests.remove(&project);
                if !this.script_writable(&project) {
                    return;
                }
                if let Err(error) = &result {
                    this.chat_toast(failure_text(error, "agent.notes.removeFailed"), false, cx);
                    if matches!(error, Error::Status { status: 403 | 404, .. }) {
                        this.recheck_agent_access(cx);
                    }
                } else if let Some(board) = &mut this.board {
                    board.notes.retain(|note| !keys.contains(&note.key));
                }
                cx.notify();
            });
            result.is_ok()
        })
    }
}
