//! 多个编组各自核对成员，撤销只处理服务端已确认写入的部分

use super::*;
use shotpoet_core::api::Client;

#[derive(Clone)]
pub(in crate::canvas) struct Changes(Vec<Change>);

#[derive(Clone)]
struct Change {
    before: Value,
    after: Value,
}

fn same_members(a: &Value, b: &Value) -> bool {
    let members = array(a);
    members.len() == array(b).len() && members.iter().all(|m| array(b).contains(m))
}

pub(in crate::canvas) fn same_group(before: &Value, current: &Value) -> bool {
    key(current) == key(before)
        && current["name"] == before["name"]
        && current["color"] == before["color"]
        && (current["hidden"] == true) == (before["hidden"] == true)
        && same_members(&current["members"], &before["members"])
}

impl Change {
    fn new(group: &Value, members: &[Value]) -> Self {
        let mut after = Value::Null;
        if !members.is_empty() {
            after = group.clone();
            after["members"] = json!(members);
        }
        Self { before: group.clone(), after }
    }

    fn id(&self) -> &str {
        key(if self.before.is_null() { &self.after } else { &self.before })
    }

    fn matches(&self, content: &Content) -> bool {
        let id = self.id();
        let current = content.groups.iter().find(|g| key(g) == id);
        let unchanged = match current {
            // 增减成员只写成员列表，解散编组才需要核对名称、颜色和显示状态
            Some(group) if self.after.is_null() => same_group(&self.before, group),
            Some(group) => !self.before.is_null() && same_members(&self.before["members"], &group["members"]),
            None => self.before.is_null(),
        };
        unchanged
            && !id.is_empty()
            && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            && array(&self.after["members"]).iter().all(|id| content.nodes.iter().any(|n| n["key"] == *id && n["kind"] != "draft"))
    }

    async fn write(&self, client: &Client, client_key: &str, path: &str) -> Result<Value, Error> {
        let (code, saved) = if self.before.is_null() {
            client.canvas_write(client_key, Method::POST, path, &self.after).await?
        } else {
            let path = format!("/api/canvas/groups/{}/members", self.id());
            let body = json!({"members":array(&self.after["members"]), "expect":self.before["members"]});
            client.canvas_write(client_key, Method::PUT, &path, &body).await?
        };
        if self.after.is_null() && code == 204 {
            return Ok(Value::Null);
        }
        if !self.after.is_null() && key(&saved) == self.id() && same_members(&saved["members"], &self.after["members"]) {
            return Ok(saved);
        }
        Err(Error::Status { status: 409, message: String::new() })
    }
}

impl Changes {
    pub(in crate::canvas) fn dissolve(group: &Value) -> Self {
        Self(vec![Change::new(group, &[])])
    }

    pub(in crate::canvas) fn matches(&self, content: &Content) -> bool {
        self.0.iter().all(|change| change.matches(content))
    }

    // 已经移出画布的节点从两侧一起去掉。仍在画布上的节点发生编组变更时保留并发检查
    fn prepare_history(self, content: &Content) -> Result<Self, Error> {
        let present: HashSet<_> = content.nodes.iter().filter(|node| node["kind"] != "draft").map(key).collect();
        let mut prepared = Vec::new();
        for mut change in self.0 {
            let current = content.groups.iter().find(|group| key(group) == change.id());
            for group in [&mut change.before, &mut change.after] {
                if let Some(members) = group.get_mut("members").and_then(Value::as_array_mut) {
                    members.retain(|id| id.as_str().is_some_and(|id| present.contains(id)));
                }
            }
            if array(&change.after["members"]).is_empty() {
                change.after = Value::Null;
            }
            if let Some(group) = current {
                if !change.after.is_null()
                    && group["name"] == change.after["name"]
                    && same_members(&group["members"], &change.after["members"])
                {
                    continue;
                }
                // 解散后重做采用当前显示状态，名称和成员仍须一致
                if !change.before.is_null() && change.after.is_null() {
                    change.before["hidden"] = group["hidden"].clone();
                    change.before["color"] = group["color"].clone();
                }
            } else if change.after.is_null() {
                continue;
            }
            if !change.matches(content) {
                return Err(Error::Status { status: 409, message: String::new() });
            }
            if let Some(group) = current {
                change.before = group.clone();
            }
            prepared.push(change);
        }
        Ok(Self(prepared))
    }

    pub(in crate::canvas) fn replay(
        &self,
        canvas: &Canvas,
        path: &str,
        cx: &App,
    ) -> impl Future<Output = Result<(Self, Value), Error>> + use<> {
        let client = canvas.client(cx);
        let id = canvas.client_key.clone();
        let board = canvas.board.clone();
        let slug = canvas.slug.clone();
        let team = canvas.store.read(cx).account.workspace.as_ref().map(|team| team.key.clone());
        let path = path.to_owned();
        let changes = self.clone();
        async move {
            let snapshot = client.canvas_snapshot(&id, &slug, team.as_deref()).await?;
            if !crate::canvas::sync::editable(&client, &snapshot.content) {
                return Err(Error::Status { status: 403, message: String::new() });
            }
            if key(&snapshot.board) != board || path != format!("/api/canvas/boards/{board}/groups") {
                return Err(Error::Status { status: 409, message: String::new() });
            }
            let prepared = changes.prepare_history(&snapshot.content)?;
            let (_, reply) = prepared.write(&client, &id, &path).await?;
            Ok((prepared, reply))
        }
    }

    pub(in crate::canvas) async fn write(&self, client: &Client, client_key: &str, path: &str) -> Result<(u16, Value), Error> {
        let mut replies = Vec::new();
        for change in &self.0 {
            match change.write(client, client_key, path).await {
                Ok(group) => replies.push(group),
                Err(error) if replies.is_empty() || matches!(error, Error::Unauthorized | Error::WorkspaceGone) => return Err(error),
                Err(_) => break,
            }
        }
        Ok((200, Value::Array(replies)))
    }

    pub(in crate::canvas) fn inverse(&self, reply: &Value) -> Self {
        Self(
            self.0.iter().zip(array(reply)).map(|(change, saved)| Change { before: saved.clone(), after: change.before.clone() }).collect(),
        )
    }

    pub(in crate::canvas) fn remaining(&self, reply: &Value) -> Option<Self> {
        let done = array(reply).len();
        (done < self.0.len()).then(|| Self(self.0[done..].to_vec()))
    }

    pub(in crate::canvas) fn apply(&self, groups: &mut Vec<Value>, reply: &Value) {
        for (change, saved) in self.0.iter().zip(array(reply)) {
            groups.retain(|group| key(group) != change.id());
            if !saved.is_null() {
                groups.push(saved.clone());
            }
        }
        groups.sort_by_key(|group| group["sort"].as_i64());
    }
}

impl Canvas {
    pub(super) fn change_group(&mut self, group: &Value, body: &Value, cx: &mut Context<Self>) {
        if !self.groups.contains(group) || group["members"] != body["expect"] {
            return toast::error(cx, t("canvas.history.changed"));
        }
        self.send_group_changes(Changes(vec![Change::new(group, array(&body["members"]))]), cx);
    }

    pub(in crate::canvas) fn group(&mut self, ungroup: bool, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        let members = self.group_selection();
        if ungroup {
            let changes: Vec<_> = self
                .groups
                .iter()
                .filter_map(|group| {
                    let body = changed_members(group, &members, false)?;
                    Some(Change::new(group, array(&body["members"])))
                })
                .collect();
            if changes.is_empty() {
                return toast::error(cx, t("canvas.groups.noneGrouped"));
            }
            self.send_group_changes(Changes(changes), cx);
        } else {
            if members.is_empty() {
                return toast::error(cx, t("canvas.groups.needNode"));
            }
            let sort = self.groups.iter().filter_map(|g| g["sort"].as_i64()).max().unwrap_or(-1);
            let name = t_with("canvas.groups.defaultName", &[("number", sort.saturating_add(2).to_string())]);
            self.send(Method::POST, self.endpoint("groups"), json!({"name":name,"members":members}), cx);
            self.show_groups();
        }
    }
}
