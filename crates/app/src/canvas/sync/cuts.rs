//! 画布剪辑节点的标题随方案保存，撤销时仍要核对节点与原名称

use super::*;
use shotpoet_core::api::Client;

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
