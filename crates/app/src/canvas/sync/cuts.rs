//! 画布剪辑节点的标题随方案保存，撤销时仍要核对节点与原名称

use super::*;
use shotpoet_core::api::Client;
use shotpoet_editor::Edit;

impl Canvas {
    pub(super) fn queue_cut_name(
        &self,
        command: &Command,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<AppStore>, futures::channel::oneshot::Receiver<Edit>)> {
        let id = command.cut_edit()?;
        let store = self.cut_name_store(cx)?;
        let ready = store.update(cx, |store, cx| store.queue_cut_name(id, cx))?;
        Some((store, ready))
    }

    // 时间线未能保存时保留名称草稿或原来的撤销步骤，后续撤销不跨过这次失败
    pub(super) fn cut_name_blocked(&mut self, command: &Command, direction: Direction, cx: &mut Context<Self>) {
        self.busy = false;
        self.active_write = None;
        self.cancel_close();
        self.cancel_pending_history();
        // 后续改名基于这次尚未写入的名称，按提交的反序恢复编辑起点
        for queued in std::mem::take(&mut self.writes).into_iter().rev() {
            if let Queued::Write(next, Direction::Inspector(id)) = &queued
                && next.path == command.path
            {
                self.inspector_result(*id, Some((&next.body, false)));
            } else {
                self.writes.push_front(queued);
            }
        }
        match direction {
            Direction::Inspector(id) => self.inspector_result(id, Some((&command.body, false))),
            Direction::Undo => self.undo.push(command.clone()),
            Direction::Redo => self.redo.push(command.clone()),
            _ => {}
        }
        toast::error(cx, t("canvasCuts.resolveFirst"));
        self.run_next(cx);
        cx.notify();
    }
}

impl Command {
    pub(super) fn placing_cut(&self) -> bool {
        self.method == Method::POST && self.path.starts_with("/api/canvas/edits/") && self.path.ends_with("/node")
    }

    pub(super) fn cut_edit(&self) -> Option<&str> {
        (self.method == Method::PATCH).then(|| self.path.strip_prefix("/api/canvas/edits/")).flatten()
    }

    pub(super) async fn rename_cut(
        &self,
        edit: &str,
        client: &Client,
        author: &str,
        project: &str,
        team: Option<&str>,
        board: &str,
    ) -> Result<Value, Error> {
        let snapshot = client.canvas_snapshot(author, project, team).await?;
        if client.is_canvas_guest() || !editable(client, &snapshot.content) || snapshot.content.at == 0 {
            return Err(Error::Status { status: 403, message: String::new() });
        }
        let patch = &self.body["nodes"][0];
        let conflict = || Error::Status { status: 409, message: t("canvas.history.changed") };
        let current = snapshot.content.nodes.iter().find(|n| key(n) == key(patch) && n["cut"]["edit"] == edit).ok_or_else(conflict)?;
        if key(&snapshot.board) != board || current["cut"]["name"] != patch["expectName"] {
            return Err(conflict());
        }
        Ok(json!({"name":patch["name"]}))
    }

    pub(super) fn reverse_cut(&self) -> Self {
        let patch = &self.body["nodes"][0];
        let body = json!({"nodes":[{"key":key(patch),"expectName":patch["name"],"name":patch["expectName"]}]});
        Self::new(Method::PATCH, self.path.clone(), body)
    }
}
