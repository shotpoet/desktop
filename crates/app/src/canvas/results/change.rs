//! 同一生成内切换结果时，仅更新直接引用它且未排队的草稿

use super::*;
use shotpoet_core::api::Client;

#[derive(Clone)]
struct Draft {
    key: String,
    before: Value,
    after: Value,
}

impl Draft {
    fn change(node: &Value, source: &str, kind: &str, index: usize) -> Option<Self> {
        let before = json!({"draft":node["draft"],"inputs":array(&node["inputs"])});
        let mut pointed = array(&before["inputs"]).to_vec();
        let mut person = false;
        for link in pointed.iter_mut().filter(|link| link["node"] == source) {
            person |= link["role"] == "ref" && link["index"].as_u64().unwrap_or(0) != index as u64;
            link["index"] = json!(index);
        }
        let mut seen = HashSet::new();
        let mut inputs = Vec::new();
        for link in &pointed {
            let role = link["role"].as_str().unwrap_or_default();
            if link["node"] == source
                && (if kind == "audio" { role != "audio" } else { role == "audio" || (kind != "video" && role == "video") })
            {
                continue;
            }
            if seen.insert((link["node"].as_str(), role, link["index"].as_u64().unwrap_or(0))) {
                inputs.push(link.clone());
            }
        }
        let mut after = before.clone();
        if inputs.len() != pointed.len() {
            inspector::prompt::remap(&mut after["draft"]["prompt"], &pointed, &inputs);
        }
        if person && after["draft"]["videoEdit"]["authorized"] == true {
            after["draft"]["videoEdit"]["authorized"] = json!(false);
        }
        after["inputs"] = Value::Array(inputs);
        inspector::wiring::clear_replaced_points(array(&before["inputs"]), &mut after);
        (after != before).then(|| Self { key: key(node).into(), before, after })
    }

    fn reverse(&self) -> Self {
        let mut after = self.before.clone();
        if self.after["draft"]["videoEdit"]["authorized"] == false && after["draft"]["videoEdit"]["authorized"] == true {
            after["draft"]["videoEdit"]["authorized"] = json!(false);
        }
        Self { key: self.key.clone(), before: self.after.clone(), after }
    }

    fn patch(&self) -> Value {
        let mut patch = json!({"key":self.key,"inputs":self.after["inputs"],"expect":self.before});
        if self.before["draft"] != self.after["draft"] {
            patch["draft"] = self.after["draft"].clone();
        }
        patch
    }

    fn matches(node: &Value, state: &Value) -> bool {
        node["kind"] == "draft" && node["draft"] == state["draft"] && array(&node["inputs"]) == array(&state["inputs"])
    }
}

#[derive(Clone)]
pub(in crate::canvas) struct Choice {
    source: Source,
    next: usize,
    drafts: Vec<Draft>,
    dependents: HashSet<String>,
}

fn references(node: &Value, source: &str) -> bool {
    node["kind"] == "draft" && array(&node["inputs"]).iter().any(|link| link["node"] == source)
}

impl Choice {
    pub(in crate::canvas) fn request(&self) -> (String, Value) {
        (format!("/api/canvas/nodes/{}", self.source.key), json!({"chosen":self.next,"layoutVersion":LAYOUT_VERSION}))
    }

    pub(in crate::canvas) fn matches(&self, content: &Content) -> bool {
        self.matches_state(content, self.source.chosen, false)
    }

    fn matches_state(&self, content: &Content, chosen: usize, applied: bool) -> bool {
        let nodes: HashMap<_, _> = content.nodes.iter().map(|n| (key(n), n)).collect();
        nodes.get(self.source.key.as_str()).is_some_and(|node| self.source.matches(node, chosen))
            && self.drafts.iter().all(|d| {
                let state = if applied { &d.after } else { &d.before };
                nodes.get(d.key.as_str()).is_some_and(|n| Draft::matches(n, state))
            })
            && content.nodes.iter().filter(|n| references(n, &self.source.key)).all(|n| self.dependents.contains(key(n)))
    }

    pub(in crate::canvas) fn queued(&self, canvas: &Canvas) -> bool {
        canvas.in_run(&self.source.key) || self.drafts.iter().any(|d| canvas.in_run(&d.key))
    }

    pub(in crate::canvas) fn reverse(&self) -> Option<Self> {
        let previous = &self.source.shown[self.source.position()];
        if !previous.ready {
            return None;
        }
        let mut source = self.source.clone();
        source.chosen = self.next;
        Some(Self {
            source,
            next: previous.index,
            drafts: self.drafts.iter().map(Draft::reverse).collect(),
            dependents: self.dependents.clone(),
        })
    }

    pub(in crate::canvas) fn apply(&self, nodes: &mut [Value]) {
        let drafts: HashMap<_, _> = self.drafts.iter().map(|d| (d.key.as_str(), d)).collect();
        for node in nodes {
            if key(node) == self.source.key {
                node["chosen"] = json!(self.next);
            } else if let Some(draft) = drafts.get(key(node)) {
                node["inputs"] = draft.after["inputs"].clone();
                node["draft"] = draft.after["draft"].clone();
            }
        }
    }

    /// 切换结果与修改草稿是两次请求。写入之间复核来源与草稿，回执丢失时只读回，不重发
    pub(in crate::canvas) async fn write(
        &self,
        client: &Client,
        id: &str,
        board: &str,
        slug: &str,
        team: Option<&str>,
    ) -> Result<(u16, Value), Error> {
        let check = || Error::Server(t("canvas.results.checkInputs"));
        let read = async || {
            let snapshot = client.canvas_snapshot(id, slug, team).await?;
            if !sync::editable(client, &snapshot.content) {
                return Err(Error::Status { status: 403, message: String::new() });
            }
            if key(&snapshot.board) != board {
                return Err(Error::Status { status: 409, message: String::new() });
            }
            Ok(snapshot.content)
        };
        let (path, body) = self.request();
        let result = client.canvas_write(id, Method::PATCH, &path, &body).await;
        match &result {
            Ok((_, node)) if self.drafts.is_empty() && self.source.matches(node, self.next) => return result,
            Err(err) if !uncertain(err) => return result,
            _ => {}
        }
        let current = read().await.map_err(|err| if result.is_ok() && uncertain(&err) { check() } else { err })?;
        let Some(node) = current.nodes.iter().find(|n| key(n) == self.source.key && self.source.matches(n, self.next)) else {
            return Err(result.err().unwrap_or_else(|| Error::Status { status: 409, message: String::new() }));
        };
        let reply = (200, node.clone());
        if self.matches_state(&current, self.next, true) {
            return Ok(reply);
        }
        if self.drafts.is_empty() || !self.matches_state(&current, self.next, false) {
            return Err(check());
        }
        let path = format!("/api/canvas/boards/{board}/nodes");
        let body = json!({"nodes":self.drafts.iter().map(Draft::patch).collect::<Vec<_>>(),"layoutVersion":LAYOUT_VERSION});
        let result = if current.at > 0 {
            client.canvas_write(id, Method::PATCH, &path, &body).await
        } else {
            client.snapshot_write(id, slug, Method::PATCH, &path, &body).await
        };
        match result {
            Ok(_) => Ok(reply),
            Err(error @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. })) => Err(error),
            Err(error) if uncertain(&error) => match read().await {
                Ok(content) if self.matches_state(&content, self.next, true) => Ok(reply),
                Err(error @ (Error::Unauthorized | Error::Status { status: 403 | 404, .. })) => Err(error),
                _ => Err(check()),
            },
            Err(_) => Err(check()),
        }
    }
}

fn uncertain(error: &Error) -> bool {
    matches!(error, Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500..=599, .. })
}

impl Canvas {
    pub(super) fn choose_result(&mut self, source: &Source, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_results(window, cx);
        if self.read_only
            || self.busy
            || self.closing
            || self.in_run(&source.key)
            || index == source.shown[source.position()].index
            || !source.ready(index)
        {
            return;
        }
        let Some(node) = self.node(&source.key).filter(|node| source.matches(node, source.chosen)) else {
            return toast::error(cx, t("canvas.history.changed"));
        };
        let kind = media(node);
        let mut drafts = Vec::new();
        let mut dependents = HashSet::new();
        for node in self.nodes.iter().filter(|n| references(n, &source.key)) {
            dependents.insert(key(node).to_owned());
            if self.in_run(key(node)) {
                continue;
            }
            let local = self.copy_fields(node);
            if local["draft"] != node["draft"] || array(&local["inputs"]) != array(&node["inputs"]) {
                self.flush_inspector(cx);
                return toast::error(cx, t("canvas.results.pending"));
            }
            if let Some(draft) = Draft::change(node, &source.key, kind, index) {
                drafts.push(draft);
            }
        }
        self.flush_inspector(cx);
        self.send_choice(Choice { source: source.clone(), next: index, drafts, dependents }, cx);
    }
}
