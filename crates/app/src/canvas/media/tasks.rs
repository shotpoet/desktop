//! 媒体工具提交前后核对画布、登录身份及团队权限

use super::*;
use shotpoet_core::api::{Client, account::Profile};
use std::sync::Arc;

#[derive(Clone)]
pub(in crate::canvas) struct Scope {
    pub(in crate::canvas) client: Arc<Client>,
    pub(in crate::canvas) key: String,
    slug: String,
    team: Option<String>,
    member: String,
    board: String,
    epoch: u64,
}

impl Scope {
    pub(in crate::canvas) fn new(canvas: &Canvas, cx: &App) -> Self {
        let account = &canvas.store.read(cx).account;
        Self {
            client: canvas.client(cx),
            key: canvas.client_key.clone(),
            slug: canvas.slug.clone(),
            team: account.workspace.as_ref().map(|workspace| workspace.key.clone()),
            member: account.email.clone(),
            board: canvas.board.clone(),
            epoch: canvas.access_epoch,
        }
    }

    pub(in crate::canvas) fn current(&self, canvas: &Canvas, cx: &App) -> bool {
        let account = &canvas.store.read(cx).account;
        canvas.owner()
            && !canvas.denied
            && !self.client.workspace_gone()
            && !self.client.is_canvas_guest()
            && canvas.access_epoch == self.epoch
            && self.board == canvas.board
            && Arc::ptr_eq(&self.client, &canvas.client(cx))
            && self.member == account.email
            && account.workspace.as_ref().map(|w| &w.key) == self.team.as_ref()
    }

    pub(in crate::canvas) async fn snapshot(&self) -> Result<Snapshot, Error> {
        self.client.canvas_snapshot_for(&self.key, &self.slug, self.team.as_deref(), &self.member).await
    }

    pub(in crate::canvas) async fn profile(&self) -> Result<Profile, Error> {
        let profile = self.client.profile().await?;
        if self.client.is_canvas_guest() || profile.workspace.as_ref().map(|w| &w.key) != self.team.as_ref() || profile.email != self.member
        {
            self.client.suspend_workspace();
            return Err(Error::WorkspaceGone);
        }
        Ok(profile)
    }
}

impl Canvas {
    pub(in crate::canvas) fn record_media_result(&self, reply: &Value, cx: &mut Context<Self>) -> bool {
        let id = key(&reply["generation"]);
        if id.is_empty() || !self.owner() || self.denied || self.client(cx).workspace_gone() {
            return false;
        }
        self.store.update(cx, |store, cx| {
            if let Some(balance) = reply["credits"].as_i64() {
                if let Some(team) = &mut store.account.workspace {
                    team.credits = balance;
                } else {
                    store.account.credits = balance;
                }
            }
            if let Some(local) = &store.local {
                local.saver.canvas_result(&self.name, id);
            }
            store.load_profile(cx);
            cx.notify();
        });
        true
    }

    pub(in crate::canvas) fn check_media_access(
        &mut self,
        snapshot: Result<Snapshot, Error>,
        cx: &mut Context<Self>,
    ) -> Result<Snapshot, Error> {
        if matches!(snapshot, Err(Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 403 | 404, .. })) {
            self.deny_access(cx);
        }
        let snapshot = snapshot?;
        if !sync::editable(&self.client(cx), &snapshot.content) || !self.owner() {
            self.downgrade(cx);
            self.load(true, cx);
            return Err(Error::Server(t("canvas.history.changed")));
        }
        if key(&snapshot.board) != self.board {
            self.load(true, cx);
            return Err(Error::Server(t("canvas.history.changed")));
        }
        Ok(snapshot)
    }
}
