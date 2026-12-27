//! 脚本展开的节点与画框共用一次撤销。节点移出和还原的凭证由服务端保管

use super::*;
use shotpoet_core::api::Client;

#[derive(Clone)]
pub(super) struct History {
    source: String,
    frames: Vec<Value>,
    members: HashMap<String, String>,
    restoring: bool,
}

fn unchanged(frame: &Value, before: &Value) -> bool {
    ["title", "color", "locked", "collapsed"].iter().all(|&k| frame[k] == before[k])
        && ["x", "y", "w", "h"].iter().all(|&k| frame[k].as_f64() == before[k].as_f64())
}

impl History {
    pub(super) fn capture(source: &str, reply: &Value) -> Option<Self> {
        let frames = array(&reply["frames"]);
        let nodes = array(&reply["nodes"]);
        if frames.is_empty() || nodes.is_empty() || frames.len() > 3 {
            return None;
        }
        let mut members = HashMap::new();
        for node in nodes {
            let frame = node["frame"].as_str()?;
            if key(node).is_empty() || node["kind"] != "draft" || frame.is_empty() || !frames.iter().any(|f| key(f) == frame) {
                return None;
            }
            members.insert(key(node).to_owned(), frame.to_owned());
        }
        if members.len() != nodes.len() || frames.iter().any(|f| !members.values().any(|id| id == key(f))) {
            return None;
        }
        Some(Self { source: source.to_owned(), frames: frames.to_owned(), members, restoring: false })
    }

    pub(super) fn reversed(&self) -> Self {
        Self { restoring: !self.restoring, ..self.clone() }
    }

    pub(super) fn pending(&self, canvas: &Canvas) -> bool {
        !self.restoring
            && self
                .members
                .keys()
                .any(|id| canvas.in_run(id) || canvas.node(id).is_some_and(|node| canvas.copy_fields(node) != inspector::fields(node)))
    }

    pub(super) fn matches(&self, content: &Content) -> bool {
        if content.groups.iter().flat_map(|g| array(&g["members"])).filter_map(Value::as_str).any(|id| self.members.contains_key(id)) {
            return false;
        }
        for expected in &self.frames {
            match content.frames.iter().find(|f| key(f) == key(expected)) {
                Some(frame) if !unchanged(frame, expected) => return false,
                None if !self.restoring => return false,
                _ => {}
            }
        }
        let mut found = 0;
        for node in &content.nodes {
            if let Some(frame) = self.members.get(key(node)) {
                if self.restoring || node["kind"] != "draft" || node["bypass"] == true || node["frame"] != *frame {
                    return false;
                }
                found += 1;
            } else if self.frames.iter().any(|f| f["key"] == node["frame"]) {
                return false;
            }
        }
        self.restoring || found == self.members.len()
    }

    pub(super) fn apply(&self, canvas: &mut Canvas, reply: &Value, cx: &mut Context<Canvas>) {
        if array(&reply["frames"]).len() != self.frames.len() {
            toast::error(cx, t("canvasExpand.partial"));
        }
        if self.restoring {
            canvas.expansion_created(&self.source, reply, cx);
        } else if canvas.selected.len() == self.members.len()
            && canvas.selected.iter().all(|id| self.members.contains_key(id))
            && canvas.boxes.contains_key(&self.source)
        {
            canvas.select(vec![self.source.clone()], cx);
            canvas.fit(true);
            canvas.viewport_changed(cx);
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
            if key(&snapshot.board) != board || content.at == 0 || !editable(client, content) || client.is_canvas_guest() {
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
                if content.nodes.iter().any(|node| node["frame"] == id && !self.members.contains_key(key(node))) {
                    continue;
                }
                let mut patches = vec![];
                let mut found = 0;
                for node in &content.nodes {
                    if self.members.get(key(node)).is_none_or(|expected| expected != id) {
                        continue;
                    }
                    if node["kind"] != "draft" || node["frame"].as_str().is_some_and(|s| !s.is_empty() && s != id) {
                        continue;
                    }
                    if node["frame"] != id {
                        patches.push(json!({"key":key(node), "frame":id, "expectFrame":""}));
                    }
                    found += 1;
                }
                if found != self.members.values().filter(|s| *s == id).count() {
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
                        for node in nodes.iter_mut().filter(|n| self.members.get(key(n)).is_some_and(|s| s == id)) {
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
