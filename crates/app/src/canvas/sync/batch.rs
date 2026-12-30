//! 批量添加的节点与画框共用一次撤销。节点移出和还原的凭证由服务端保管

use super::*;
use shotpoet_core::api::Client;

#[derive(Clone)]
pub(super) struct History {
    source: Option<String>,
    frames: Vec<Value>,
    members: edit::Members,
    restoring: bool,
}

fn unchanged(frame: &Value, before: &Value) -> bool {
    ["title", "color", "locked", "collapsed"].iter().all(|&k| frame[k] == before[k])
        && ["x", "y", "w", "h"].iter().all(|&k| frame[k].as_f64() == before[k].as_f64())
}

impl History {
    pub(super) fn adjust(&mut self, offsets: &Offsets<'_>) {
        for frame in &mut self.frames {
            offsets.frame(frame);
        }
    }

    pub(super) fn capture(source: Option<&str>, frames: &[Value], nodes: &[Value]) -> Option<Self> {
        if frames.is_empty() || nodes.is_empty() || frames.len() > 100 || frames.iter().any(|frame| key(frame).is_empty()) {
            return None;
        }
        let members = edit::Members::capture(nodes.iter(), &[]);
        if members.len() != nodes.len() || nodes.iter().any(|node| key(node).is_empty()) {
            return None;
        }
        if source.is_some()
            && (frames.len() > 3
                || frames.iter().any(|frame| members.inside(key(frame)) == 0)
                || nodes.iter().any(|node| node["kind"] != "draft" || !frames.iter().any(|f| node["frame"] == key(f))))
        {
            return None;
        }
        let mut frames = frames.to_vec();
        for f in &mut frames {
            f["title"] = json!(f["title"].as_str().unwrap_or_default().trim());
            f["locked"] = json!(f["locked"] == true);
            f["collapsed"] = json!(f["collapsed"] == true);
        }
        Some(Self { source: source.map(str::to_owned), frames, members, restoring: false })
    }

    pub(super) fn owner_only(&self) -> bool {
        self.source.is_some()
    }

    pub(super) fn reversed(&self) -> Self {
        Self { restoring: !self.restoring, ..self.clone() }
    }

    pub(super) fn pending(&self, canvas: &Canvas) -> bool {
        !self.restoring && self.members.pending(canvas)
    }

    pub(super) fn matches(&self, content: &Content) -> bool {
        if !self.restoring && !self.members.matches(content) {
            return false;
        }
        for expected in &self.frames {
            match content.frames.iter().find(|f| key(f) == key(expected)) {
                Some(frame) if !unchanged(frame, expected) => return false,
                None if !self.restoring => return false,
                _ => {}
            }
        }
        !content.nodes.iter().any(|node| {
            if self.members.contains(key(node)) { self.restoring } else { self.frames.iter().any(|frame| node["frame"] == key(frame)) }
        })
    }

    pub(super) fn apply(&self, canvas: &mut Canvas, reply: &Value, cx: &mut Context<Canvas>) {
        if array(&reply["frames"]).len() != self.frames.len() {
            toast::error(cx, t("canvasExpand.partial"));
        }
        if self.restoring {
            if let Some(source) = &self.source {
                canvas.expansion_created(source, reply, cx);
            } else {
                for frame in array(&reply["frames"]) {
                    if !canvas.frames.iter().any(|other| key(other) == key(frame)) {
                        canvas.frames.push(frame.clone());
                    }
                }
                for node in array(&reply["nodes"]) {
                    canvas.merge_node(node.clone());
                }
                canvas.relayout();
                if canvas.selected.is_empty() {
                    canvas.select(array(&reply["nodes"]).iter().map(|n| key(n).to_owned()).collect(), cx);
                    canvas.bring_into_view();
                }
            }
        } else {
            let selected = canvas.selected.len() == self.members.len() && canvas.selected.iter().all(|id| self.members.contains(id));
            canvas.frames.retain(|f| !array(&reply["frames"]).iter().any(|gone| key(gone) == key(f)));
            if selected && let Some(source) = self.source.as_ref().filter(|source| canvas.boxes.contains_key(*source)) {
                canvas.select(vec![source.clone()], cx);
                canvas.fit(true);
                canvas.viewport_changed(cx);
            } else if canvas.selected.iter().any(|id| self.members.contains(id)) {
                let remaining = canvas.selected.iter().filter(|id| !self.members.contains(id)).cloned().collect();
                canvas.select(remaining, cx);
            }
        }
    }

    // 删除画框没有条件更新，每个请求前都重新核对空框。后续失败不能丢失已经生效的节点还原凭证
    pub(super) async fn finish(&self, client: &Client, author: &str, slug: &str, team: Option<&str>, board: &str, reply: &mut Value) {
        if !reply.is_object() {
            return;
        }
        let path = format!("/api/canvas/boards/{board}/frames");
        let mut done = vec![];
        for frame in &self.frames {
            let Ok(snapshot) = client.canvas_snapshot(author, slug, team).await else { break };
            let content = &snapshot.content;
            if key(&snapshot.board) != board
                || content.at == 0
                || !editable(client, content)
                || self.owner_only() && client.is_canvas_guest()
            {
                break;
            }
            let id = key(frame);
            let current = content.frames.iter().find(|f| key(f) == id);
            if current.is_some_and(|other| !unchanged(other, frame)) {
                continue;
            }
            if !self.restoring {
                if current.is_none() || content.nodes.iter().any(|n| n["frame"] == id) {
                    continue;
                }
                if client.canvas_write(author, Method::DELETE, &format!("{path}/{id}"), &Value::Null).await.is_err() {
                    break;
                }
            } else {
                if content.nodes.iter().any(|node| node["frame"] == id && !self.members.contains(key(node))) {
                    continue;
                }
                let mut patches = vec![];
                let mut found = 0;
                for node in &content.nodes {
                    if !self.members.belongs(node, id) {
                        continue;
                    }
                    if node["frame"].as_str().is_some_and(|s| !s.is_empty() && s != id) {
                        continue;
                    }
                    if node["frame"] != id {
                        patches.push(json!({"key":key(node), "frame":id, "expectFrame":""}));
                    }
                    found += 1;
                }
                if found != self.members.inside(id) {
                    continue;
                }
                if current.is_none() {
                    let mut body = frame.clone();
                    body["members"] = json!([]);
                    if client.canvas_write(author, Method::POST, &path, &body).await.is_err() {
                        break;
                    }
                }
                if !patches.is_empty() {
                    let guard = manage::frames::geometry(frame, None);
                    let body = json!({"nodes":patches, "frames":[guard], "layoutVersion":LAYOUT_VERSION});
                    if client.canvas_write(author, Method::PATCH, &format!("/api/canvas/boards/{board}/nodes"), &body).await.is_err() {
                        break;
                    }
                    if let Some(nodes) = reply["nodes"].as_array_mut() {
                        for node in nodes.iter_mut().filter(|n| self.members.belongs(n, id)) {
                            node["frame"] = json!(id);
                        }
                    }
                }
            }
            done.push(frame.clone());
        }
        reply["frames"] = Value::Array(done);
    }
}
