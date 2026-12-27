//! 媒体工具提交前后核对画布、登录身份及团队权限

use super::*;
use shotpoet_core::api::{
    Client,
    account::{Profile, Workspace},
};
use std::sync::Arc;

pub(in crate::canvas) fn member_limit(team: Option<&Workspace>, total: i64) -> Option<String> {
    let team = team?;
    let left = team.cap?.saturating_sub(team.used).max(0);
    (total > left).then(|| {
        if left == 0 { t("composer.memberCapShort") } else { t_with("errors.team.memberCap", &[("count", ui::number::integer(left))]) }
    })
}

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

    pub(in crate::canvas) fn check_funds(profile: &Profile, total: i64) -> Result<i64, Error> {
        let team = profile.workspace.as_ref();
        let balance = team.map_or(profile.credits, |team| team.credits);
        if total > balance {
            return Err(Error::Server(t("composer.notEnoughCredits")));
        }
        if let Some(issue) = member_limit(team, total) {
            return Err(Error::Server(issue));
        }
        Ok(balance)
    }
}

impl Canvas {
    /// 画框锁定限制排版，框内的素材仍可用作参考。核对期间归属和锁定状态须一致
    pub(in crate::canvas) fn media_source<'a>(&self, snapshot: &'a Snapshot, id: &str) -> Option<&'a Value> {
        if self.in_run(id) || !self.boxes.contains_key(id) {
            return None;
        }
        let local = self.node(id)?;
        let remote = snapshot.content.nodes.iter().find(|n| key(n) == id)?;
        let name = local["frame"].as_str().unwrap_or_default();
        if name != remote["frame"].as_str().unwrap_or_default() {
            return None;
        }
        if !name.is_empty() {
            let current = self.frames.iter().find(|f| key(f) == name)?;
            let actual = snapshot.content.frames.iter().find(|f| key(f) == name)?;
            if actual["collapsed"] == true || (current["locked"] == true) != (actual["locked"] == true) {
                return None;
            }
        }
        Some(remote)
    }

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
