//! 改用另一个节点的指定结果。只重连直接依赖原节点且不会形成环的草稿

use super::*;

mod write;

#[derive(Clone)]
enum Add {
    Existing,
    New,
    Restore(String),
}

// 首次替换按目标的实际输出重算引用，撤销与重做使用上次保存前的完整输入和草稿
#[derive(Clone)]
enum Change {
    Replace { expected: Box<Replacement>, asset: String, left: usize },
    Replay(Vec<Value>),
}

#[derive(Clone)]
pub(in crate::canvas) struct Redirect {
    source: Value,
    target: Value,
    add: Add,
    change: Change,
    drafts: Vec<Value>,
    remove: Option<(edit::Members, Value)>,
}

fn references(node: &Value, id: &str) -> bool {
    array(&node["inputs"]).iter().any(|link| link["node"] == id)
}

fn result_index(node: &Value, asset: &str) -> Option<usize> {
    if node["kind"] == "asset" {
        return (output(node)["id"] == asset && layout::output_ready(output(node))).then_some(0);
    }
    array(&node["generation"]["outputs"]).iter().position(|item| item["id"] == asset && layout::output_ready(item))
}

fn supports(target: &Value, input: &Value) -> bool {
    let index = input["index"].as_u64().unwrap_or_default() as usize;
    let result = if target["kind"] == "asset" && index == 0 { output(target) } else { &target["generation"]["outputs"][index] };
    if !layout::output_ready(result) {
        return target["kind"] == "generation"
            && result.is_object()
            && result["deletedAt"].is_null()
            && input["role"] != "prompt"
            && (media(target) == "audio") == (input["role"] == "audio");
    }
    let file = |field: &str| result[field].as_str().is_some_and(|s| !s.is_empty());
    match (media(target), input["role"].as_str()) {
        ("video", Some("video")) => file("file") || file("video"),
        ("video", Some("ref" | "start" | "end")) => file("image"),
        ("image", Some("ref" | "start" | "end")) => file("file") || file("image"),
        ("audio", Some("audio")) => file("file"),
        _ => false,
    }
}

fn redirected(node: &Value, source: &str, target: &Value, index: usize) -> Value {
    let mut draft = node["draft"].clone();
    let mut pointed = inputs(node);
    for link in pointed.iter_mut().filter(|link| link["node"] == source) {
        link["node"] = target["key"].clone();
        link["index"] = json!(index);
        input_changed(&mut draft, link["role"].as_str().unwrap_or_default());
    }
    let mut seen = HashSet::new();
    let kept: Vec<_> = pointed
        .iter()
        .filter(|link| {
            (link["node"] != key(target) || supports(target, link))
                && seen.insert((link["node"].as_str(), link["role"].as_str(), link["index"].as_u64()))
        })
        .cloned()
        .collect();
    remap_prompt(&mut draft["prompt"], &pointed, &kept);
    json!({"key":node["key"],"draft":draft,"inputs":kept})
}

fn draft_state(node: &Value) -> Value {
    json!({"key":node["key"],"draft":node["draft"],"inputs":array(&node["inputs"])})
}

fn removal(canvas: &Canvas, node: &Value, groups: &[Value]) -> (edit::Members, Value) {
    let members = edit::Members::capture(std::iter::once(node), groups);
    let expect = canvas.removal_state(std::iter::once(node), &[], false);
    (members, json!({"nodes":[key(node)],"subtree":false,"expect":expect}))
}

impl Canvas {
    pub(in crate::canvas) fn replaceable_source(&self, node: &Value) -> Option<&Value> {
        if !self.owner() || !self.realtime() || !inspector::tool(node) || !layout::output_ready(output(node)) {
            return None;
        }
        let source = self.node(node["inputs"][0]["node"].as_str()?)?;
        self.nodes.iter().any(|other| other["kind"] == "draft" && references(other, key(source))).then_some(source)
    }

    pub(in crate::canvas) fn replace_source(&mut self, cx: &mut Context<Self>) {
        let [id] = self.selected.as_slice() else { return };
        let Some(node) = self.node(id) else { return };
        let Some(source) = self.replaceable_source(node) else { return };
        let Some(asset) = output(node)["id"].as_str().map(str::to_owned) else { return };
        let expected = Replacement::capture(self, source, cx);
        self.redirect_to(expected, node.clone(), &asset, false, cx);
    }

    pub(super) fn redirect_to(&mut self, expected: Replacement, mut target: Value, asset: &str, fresh: bool, cx: &mut Context<Self>) {
        if self.busy || self.fetching || !self.can_import(cx) || !self.realtime() || !expected.scope.current(self, cx) {
            return;
        }
        self.panel = None;
        cx.notify();
        if expected.unsaved(self) {
            self.flush_inspector(cx);
            return toast::error(cx, t("canvasReplace.unsaved"));
        }
        let Some(source) = self.node(&expected.id) else { return };
        if !expected.same(&self.nodes, &self.frames) || self.failed {
            return toast::error(cx, t(expected.conflict()));
        }
        if fresh {
            target["key"] = json!(new_key());
            target["order"] = source["order"].clone();
            if !self.auto && layout::positioned(source) {
                target["x"] = source["x"].clone();
                target["y"] = source["y"].clone();
            }
            target["layoutVersion"] = json!(LAYOUT_VERSION);
        } else if key(&target) == expected.id || result_index(&target, asset).is_none() {
            return toast::error(cx, t("canvas.node.replaceFailed"));
        }
        let mut left = 0;
        let mut drafts = vec![];
        for node in self.nodes.iter().filter(|n| key(n) != key(&target) && references(n, &expected.id)) {
            if node["kind"] == "draft" && node["draft"].is_object() && (fresh || !self.creates_cycle(key(&target), key(node))) {
                drafts.push(draft_state(node));
            } else {
                left += 1;
            }
        }
        let remove = (left == 0 && !references(&target, &expected.id)).then(|| removal(self, source, &self.groups));
        if drafts.is_empty() && remove.is_none() {
            if !fresh {
                self.focus_redirect(key(&target), cx);
            }
            if left == 0 {
                return toast::show(cx, t("canvas.alreadyHere"), false);
            }
            return toast::show(cx, t_with("canvas.node.redirectKept", &[("count", left.to_string())]), false);
        }
        let redirect = Redirect {
            source: source.clone(),
            target,
            add: if fresh { Add::New } else { Add::Existing },
            drafts,
            change: Change::Replace { expected: Box::new(expected), asset: asset.to_owned(), left },
            remove,
        };
        if redirect.queued(self) {
            return toast::error(cx, t("canvas.run.locked"));
        }
        if redirect.pending(self) {
            self.flush_inspector(cx);
            return toast::error(cx, t("canvasReplace.unsaved"));
        }
        self.send_redirect(redirect, cx);
    }

    fn focus_redirect(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.boxes.contains_key(id) {
            self.select(vec![id.to_owned()], cx);
            self.fit(true);
            self.viewport_changed(cx);
        }
    }
}

impl Redirect {
    fn ids(&self) -> impl Iterator<Item = &str> {
        [key(&self.source), key(&self.target)].into_iter().chain(self.drafts.iter().map(key))
    }

    pub(in crate::canvas) fn queued(&self, canvas: &Canvas) -> bool {
        self.ids().any(|id| canvas.in_run(id))
    }

    pub(in crate::canvas) fn pending(&self, canvas: &Canvas) -> bool {
        canvas.unsaved_edits() && self.ids().filter_map(|id| canvas.node(id)).any(|n| canvas.copy_fields(n) != inspector::fields(n))
    }

    pub(in crate::canvas) fn reverse(&self, canvas: &Canvas, reply: &Value) -> Self {
        let add = match reply["removal"].as_str() {
            Some(token) => Add::Restore(token.to_owned()),
            None => Add::Existing,
        };
        let source = reply["target"].clone();
        let remove = (!matches!(self.add, Add::Existing)).then(|| removal(canvas, &source, array(&reply["groups"])));
        Self {
            source,
            target: self.source.clone(),
            add,
            remove,
            drafts: array(&reply["drafts"]).to_vec(),
            change: Change::Replay(self.drafts.clone()),
        }
    }

    pub(in crate::canvas) fn apply(&self, canvas: &mut Canvas, reply: &Value, cx: &mut Context<Canvas>) {
        let target = &reply["target"];
        if !matches!(self.add, Add::Existing) {
            if target["frame"].is_string() && target["frame"] == self.source["frame"] {
                canvas.inherit_frame_size(key(&self.source), key(target));
            }
            canvas.merge_node(target.clone());
        }
        if let Some(groups) = reply["groups"].as_array() {
            canvas.groups = groups.clone();
        }
        for draft in array(&reply["drafts"]) {
            if let Some(&index) = canvas.node_index.get(key(draft)) {
                canvas.nodes[index]["draft"] = draft["draft"].clone();
                canvas.nodes[index]["inputs"] = draft["inputs"].clone();
            }
        }
        let selected = canvas.selected == [key(&self.source)] || canvas.selected == [key(target)];
        if reply["removal"].is_string() {
            canvas.nodes.retain(|n| key(n) != key(&self.source));
            canvas.reindex_nodes();
            for group in &mut canvas.groups {
                if let Some(members) = group["members"].as_array_mut() {
                    members.retain(|m| m != key(&self.source));
                }
            }
            canvas.groups.retain(|g| !array(&g["members"]).is_empty());
        }
        canvas.relayout();
        if selected {
            canvas.focus_redirect(key(target), cx);
        }
        if reply["partial"] == true {
            canvas.cancel_close();
            canvas.full_pending = true;
            return toast::error(cx, t("canvasReplace.unconfirmed"));
        }
        if let Change::Replace { left, .. } = &self.change {
            if *left > 0 {
                toast::show(cx, t_with("canvas.node.redirectKept", &[("count", left.to_string())]), false);
            } else if !self.drafts.is_empty() {
                toast::show(cx, t("canvas.node.redirected"), false);
            } else if matches!(self.add, Add::Existing) {
                toast::show(cx, t("canvas.alreadyHere"), false);
            }
        }
    }
}
