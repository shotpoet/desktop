//! 移出节点的范围与协作校验

use super::*;

#[derive(Clone, PartialEq)]
struct Member {
    frame: String,
    details: Value,
    groups: Vec<String>,
}

/// 服务端在事务内核对正文、草稿、名称、位置与连线。其余内容按移出前的快照核对
#[derive(Clone)]
pub(in crate::canvas) struct Members {
    nodes: HashMap<String, Member>,
}

impl Members {
    pub(in crate::canvas) fn capture<'a>(items: impl Iterator<Item = &'a Value>, groups: &[Value]) -> Self {
        let mut nodes: HashMap<_, _> = items
            .map(|node| {
                let details = json!({
                    "kind": node["kind"], "script": node["script"], "scene": node["scene"], "edit": node["cut"]["edit"],
                    "bypass": node["bypass"] == true, "chosen": node["chosen"].as_u64().unwrap_or_default(),
                    "output": node["output"], "versions": array(&node["versions"]),
                    "generation": node["generation"]["key"], "asset": node["upload"]["output"]["id"]
                });
                (key(node).to_owned(), Member { frame: node["frame"].as_str().unwrap_or_default().to_owned(), details, groups: vec![] })
            })
            .collect();
        for group in groups {
            for id in array(&group["members"]).iter().filter_map(Value::as_str) {
                if let Some(member) = nodes.get_mut(id) {
                    member.groups.push(key(group).to_owned());
                }
            }
        }
        for member in nodes.values_mut() {
            member.groups.sort_unstable();
        }
        Self { nodes }
    }

    pub(in crate::canvas) fn matches(&self, content: &Content) -> bool {
        let current = Self::capture(content.nodes.iter().filter(|node| self.contains(key(node))), &content.groups);
        current.nodes == self.nodes
    }

    pub(in crate::canvas) fn pending(&self, canvas: &Canvas) -> bool {
        self.nodes.keys().any(|id| canvas.in_run(id) || canvas.node(id).is_some_and(|n| canvas.copy_fields(n) != inspector::fields(n)))
    }

    pub(in crate::canvas) fn join(&mut self, other: &Self) {
        self.nodes.extend(other.nodes.iter().map(|(id, member)| (id.clone(), member.clone())));
    }

    pub(in crate::canvas) fn contains(&self, id: &str) -> bool {
        self.nodes.contains_key(id)
    }

    pub(in crate::canvas) fn len(&self) -> usize {
        self.nodes.len()
    }

    pub(in crate::canvas) fn belongs(&self, node: &Value, frame: &str) -> bool {
        self.nodes.get(key(node)).is_some_and(|member| member.frame == frame && node["kind"] == member.details["kind"])
    }

    pub(in crate::canvas) fn inside(&self, frame: &str) -> usize {
        self.nodes.values().filter(|member| member.frame == frame).count()
    }
}

/// 删除确认框显示的范围和内容在打开时确定
pub(in crate::canvas) struct Removal {
    pub roots: Vec<String>,
    direct: Value,
    members: Members,
    subtree: Option<Value>,
}

impl Removal {
    pub fn count(&self) -> usize {
        self.subtree.as_ref().and_then(|v| v["nodes"].as_object()).map_or(self.roots.len(), |nodes| nodes.len())
    }
}

impl Canvas {
    pub(in crate::canvas) fn removal_state<'a>(
        &self,
        targets: impl Iterator<Item = &'a Value>,
        linked: &[Value],
        include_editor: bool,
    ) -> Value {
        let mut expected = json!({"nodes":{},"links":{}});
        for n in targets {
            let mut item = json!({"kind":n["kind"], "x":n["x"], "y":n["y"], "inputs":array(&n["inputs"])});
            let edit = (include_editor && !n["cut"].is_object()).then(|| self.copy_fields(n));
            let content = edit.as_ref().unwrap_or(n);
            for field in ["name", "text", "draft", "inputs"] {
                if n.get(field).is_some() || (field == "name" && content["name"].as_str().is_some_and(|s| !s.is_empty())) {
                    item[field] = content[field].clone();
                }
            }
            expected["nodes"][key(n)] = item;
        }
        for n in linked {
            if expected["nodes"].get(key(n)).is_some() {
                continue;
            }
            let links: Vec<_> = array(&n["inputs"])
                .iter()
                .filter(|input| input["node"].as_str().is_some_and(|id| expected["nodes"].get(id).is_some()))
                .collect();
            if !links.is_empty() {
                expected["links"][key(n)] = json!(links);
            }
        }
        expected
    }

    pub(in crate::canvas) fn confirm_removal(&mut self, cx: &mut Context<Self>) -> Option<Removal> {
        if self.selected.is_empty() || self.read_only {
            return None;
        }
        // 文本节点首次写入时取得输出标识，删除确认同时核对该标识和正文
        let tree = self.subtree();
        if self.realtime()
            && self.nodes.iter().any(|node| {
                node["kind"] == "text"
                    && node["output"].is_null()
                    && node["text"].is_null()
                    && tree.contains(key(node))
                    && self.copy_fields(node)["text"].as_str().is_some_and(|text| !text.is_empty())
            })
        {
            if self.retry_pending_text(cx) {
                return None;
            }
            self.flush_inspector(cx);
            toast::error(cx, t(if self.busy || self.loading { "canvasGeneration.saving" } else { "canvasInspector.unsaved" }));
            return None;
        }
        let capture = |keys: &HashSet<&str>| self.removal_state(self.nodes.iter().filter(|n| keys.contains(key(n))), &self.nodes, true);
        let keys = self.selected.iter().map(String::as_str).collect::<HashSet<_>>();
        let mut members = Members::capture(self.nodes.iter().filter(|n| tree.contains(key(n))), &self.groups);
        for node in self.nodes.iter().filter(|n| tree.contains(key(n)) && n["kind"] == "script") {
            if let Some(member) = members.nodes.get_mut(key(node)) {
                member.details["script"] = self.copy_fields(node)["script"].clone();
            }
        }
        Some(Removal {
            members,
            roots: self.selected.clone(),
            direct: capture(&keys),
            subtree: (tree.len() > keys.len()).then(|| capture(&tree)),
        })
    }

    pub(in crate::canvas) fn remove(&mut self, subtree: bool, cx: &mut Context<Self>) {
        self.panel = None;
        let Some(removal) = self.removal.take().filter(|_| !self.read_only) else { return };
        if self.retry_pending_text(cx) {
            return;
        }
        let expected = if subtree {
            let Some(expected) = removal.subtree else { return };
            expected
        } else {
            removal.direct
        };
        self.flush_inspector(cx);
        let mut members = removal.members;
        if !subtree {
            members.nodes.retain(|id, _| expected["nodes"].get(id).is_some());
        }
        self.send_removal(json!({"nodes":removal.roots,"subtree":subtree,"expect":expected}), members, cx);
    }
}
