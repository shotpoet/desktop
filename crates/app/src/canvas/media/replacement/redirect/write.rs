//! 还原或加入目标、批量重连、移出原节点。每次移出都要求服务端核对原节点已无其他引用

use super::*;
use shotpoet_core::api::Client;

fn conflict() -> Error {
    Error::Status { status: 409, message: String::new() }
}

fn same(current: &Value, node: &Value) -> bool {
    key(current) == key(node)
        && inspector::Launch::same_content(current, node)
        && current["frame"] == node["frame"]
        && array(&current["versions"]) == array(&node["versions"])
}

fn same_position(a: &Value, b: &Value) -> bool {
    a["order"] == b["order"] && ["x", "y"].iter().all(|&axis| a[axis].as_f64() == b[axis].as_f64())
}

fn matches_drafts(nodes: &[Value], drafts: &[Value]) -> bool {
    let by_id: HashMap<_, _> = nodes.iter().map(|node| (key(node), node)).collect();
    drafts.iter().all(|draft| by_id.get(key(draft)).is_some_and(|n| n["kind"] == "draft" && draft_state(n) == *draft))
}

impl Redirect {
    fn source_matches(&self, content: &Content) -> bool {
        let check_position = self.remove.is_some() || matches!(self.add, Add::New);
        content.nodes.iter().any(|n| same(n, &self.source) && (!check_position || same_position(n, &self.source)))
            && self.remove.as_ref().is_none_or(|(members, _)| members.matches(content))
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        let content = &snapshot.content;
        if !self.source_matches(content) || !matches_drafts(&content.nodes, &self.drafts) {
            return false;
        }
        if let Change::Replace { expected, .. } = &self.change
            && !expected.same(&content.nodes, &content.frames)
        {
            return false;
        }
        if self.remove.is_some() {
            let affected: HashSet<_> = self.drafts.iter().map(key).collect();
            if content.nodes.iter().any(|n| references(n, key(&self.source)) && !affected.contains(key(n))) {
                return false;
            }
        }
        let target = content.nodes.iter().find(|n| key(n) == key(&self.target));
        match self.add {
            Add::Existing => target.is_some_and(|n| same(n, &self.target)),
            Add::New => target.is_none() && (!layout::positioned(&self.target) || snapshot.board["mode"] == "free"),
            Add::Restore(_) => {
                target.is_none() && array(&self.target["inputs"]).iter().all(|input| content.nodes.iter().any(|n| input["node"] == key(n)))
            }
        }
    }

    async fn place(&self, client: &Client, author: &str, base: &str) -> Result<Value, Error> {
        match &self.add {
            Add::Existing => Ok(json!({"target":self.target})),
            Add::New => {
                let (status, node) = client.canvas_write(author, Method::POST, &format!("{base}/nodes"), &self.target).await?;
                if status != 201 || key(&node) != key(&self.target) || node["kind"] != self.target["kind"] {
                    return Err(conflict());
                }
                Ok(json!({"target":node}))
            }
            Add::Restore(token) => {
                let path = format!("{base}/removals/{token}/restore");
                let (_, result) = client.canvas_write(author, Method::POST, &path, &Value::Null).await?;
                let [node] = array(&result["nodes"]) else { return Err(conflict()) };
                if !same(node, &self.target) || !array(&result["changed"]).is_empty() {
                    return Err(conflict());
                }
                Ok(json!({"target":node,"groups":result["groups"]}))
            }
        }
    }

    fn changes(&self, target: &Value) -> Result<Vec<Value>, Error> {
        match &self.change {
            Change::Replace { asset, .. } => {
                let index = result_index(target, asset).ok_or_else(conflict)?;
                if matches!(self.add, Add::New) && layout::output_index(target) != index {
                    return Err(conflict());
                }
                Ok(self.drafts.iter().map(|n| redirected(n, key(&self.source), target, index)).collect())
            }
            Change::Replay(previous) => Ok(previous.clone()),
        }
    }

    async fn rewire(&self, client: &Client, author: &str, base: &str, target: &mut Value) -> Result<Vec<Value>, Error> {
        let drafts = self.changes(target)?;
        let mut patches: Vec<_> = self
            .drafts
            .iter()
            .zip(&drafts)
            .map(|(before, after)| {
                json!({"key":key(before), "draft":after["draft"], "inputs":after["inputs"],
                "expect":{"draft":before["draft"],"inputs":before["inputs"]}})
            })
            .collect();
        let frame = self.source["frame"].as_str().filter(|f| matches!(self.add, Add::New) && !f.is_empty());
        if patches.is_empty() && frame.is_none() {
            return Ok(drafts);
        }
        for node in [&self.source, &*target] {
            let mut guard = json!({"key":key(node),"expect":{"draft":node["draft"],"inputs":array(&node["inputs"])},
                "expectBypass":node["bypass"] == true,"expectFrame":node["frame"].as_str().unwrap_or_default()});
            if key(node) == key(target)
                && let Some(frame) = frame
            {
                guard["frame"] = json!(frame);
            }
            patches.push(guard);
        }
        let body = json!({"nodes":patches,"layoutVersion":LAYOUT_VERSION});
        let (_, reply) = client.canvas_write(author, Method::PATCH, &format!("{base}/nodes"), &body).await?;
        if let Some(frame) = frame {
            target["frame"] = json!(frame);
        }
        // 服务端会规范化草稿的空字段，撤销时以实际回执作为下一次写入的预期值
        let saved: HashMap<_, _> = array(&reply["nodes"]).iter().map(|n| (key(n), n)).collect();
        Ok(drafts
            .into_iter()
            .map(|draft| saved.get(key(&draft)).filter(|n| n["kind"] == "draft").map_or(draft, |n| draft_state(n)))
            .collect())
    }

    pub(in crate::canvas) async fn write(
        &self,
        client: &Client,
        author: &str,
        board: &str,
        slug: &str,
        team: Option<&str>,
    ) -> Result<(u16, Value), Error> {
        let base = format!("/api/canvas/boards/{board}");
        let read = async || {
            let snapshot = client.canvas_snapshot(author, slug, team).await?;
            if !sync::editable(client, &snapshot.content) || client.is_canvas_guest() || snapshot.content.at == 0 {
                return Err(Error::Status { status: 403, message: String::new() });
            }
            if key(&snapshot.board) != board {
                return Err(conflict());
            }
            Ok(snapshot.content)
        };
        let mut result = self.place(client, author, &base).await?;
        let rewire = async {
            if !matches!(self.add, Add::Existing) {
                let current = read().await?;
                if !self.source_matches(&current)
                    || !matches_drafts(&current.nodes, &self.drafts)
                    || !current.nodes.iter().any(|n| same(n, &result["target"]) && same_position(n, &result["target"]))
                {
                    return Err(conflict());
                }
            }
            self.rewire(client, author, &base, &mut result["target"]).await
        }
        .await;
        match rewire {
            Ok(drafts) => result["drafts"] = Value::Array(drafts),
            Err(error) if matches!(self.add, Add::Existing) || denied(&error) => return Err(error),
            Err(_) => {
                // 新节点已写入，后续冲突时仍允许单独撤销这次加入
                result["partial"] = json!(true);
                result["onlyAdded"] = json!(true);
                return Ok((200, result));
            }
        }
        if let Some((_, body)) = &self.remove {
            let removal = async {
                let current = read().await?;
                if !self.source_matches(&current)
                    || !matches_drafts(&current.nodes, array(&result["drafts"]))
                    || !current.nodes.iter().any(|n| same(n, &result["target"]))
                    || current.nodes.iter().any(|n| references(n, key(&self.source)))
                {
                    return Err(conflict());
                }
                let (_, reply) = client.canvas_write(author, Method::POST, &format!("{base}/removals"), body).await?;
                let token = reply["removal"].as_str().filter(|key| !key.is_empty()).ok_or_else(conflict)?;
                if array(&reply["removed"]) != [self.source["key"].clone()] || !array(&reply["changed"]).is_empty() {
                    return Err(conflict());
                }
                Ok(json!(token))
            }
            .await;
            match removal {
                Ok(token) => result["removal"] = token,
                Err(error) if denied(&error) || self.drafts.is_empty() && matches!(self.add, Add::Existing) => return Err(error),
                Err(_) => result["partial"] = json!(true),
            }
        } else if matches!(self.add, Add::New) && self.drafts.is_empty() {
            // 原草稿仍被文本等节点引用，撤销只移出新加入的素材
            result["onlyAdded"] = json!(true);
        }
        Ok((200, result))
    }
}

fn denied(error: &Error) -> bool {
    matches!(error, Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 403, .. })
}
