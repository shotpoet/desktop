//! 发起前核对节点和实际输入，位置、名称与评论不参与比较

use super::super::layout::{key, media, output};
use super::*;

#[derive(Clone, PartialEq)]
pub(in crate::canvas) struct Launch(HashMap<String, Value>);

/// 跳过草稿会改变下游实际取得的素材，撤销与重做也核对两端的连接。部分草稿已发起生成时只核对其余草稿的跳过状态
#[derive(Clone)]
pub(in crate::canvas) struct Bypass {
    roots: HashSet<String>,
    sources: Launch,
    downstream: HashMap<String, Vec<Value>>,
    partial: bool,
}

impl Bypass {
    pub(in crate::canvas) fn capture(canvas: &Canvas, changes: &[Value]) -> Self {
        let roots = changes.iter().map(|n| key(n).to_owned()).collect();
        let sources = Launch::capture(canvas, changes.iter().map(key));
        let downstream = Self::links(&canvas.nodes, &roots);
        Self { roots, sources, downstream, partial: false }
    }

    #[cfg(test)]
    pub(in crate::canvas) fn sample(nodes: &[Value], roots: &[&str]) -> Self {
        let roots = roots.iter().map(|&id| id.to_owned()).collect();
        let sources =
            Launch(nodes.iter().filter(|node| node["kind"] == "draft").map(|node| (key(node).to_owned(), state(node, node))).collect());
        let downstream = Self::links(nodes, &roots);
        Self { roots, sources, downstream, partial: false }
    }

    /// 只保留还没有发起生成的草稿
    pub(in crate::canvas) fn keep(&mut self, ids: &[&str]) {
        self.roots.retain(|id| ids.contains(&id.as_str()));
        self.partial = true;
    }

    fn links(nodes: &[Value], roots: &HashSet<String>) -> HashMap<String, Vec<Value>> {
        let mut links = HashMap::new();
        for node in nodes {
            for input in array(&node["inputs"]) {
                if roots.contains(string(&input["node"])) {
                    links.entry(key(node).to_owned()).or_insert_with(Vec::new).push(input.clone());
                }
            }
        }
        links
    }

    pub(in crate::canvas) fn queued(&self, canvas: &Canvas) -> bool {
        self.roots.iter().any(|id| canvas.in_run(id))
    }

    pub(in crate::canvas) fn matches(&self, nodes: &[Value]) -> bool {
        if self.partial {
            return self.roots.iter().all(|id| {
                let expected = self.sources.0.get(id).is_some_and(|node| node["bypass"] == true);
                nodes.iter().any(|node| key(node) == id && node["kind"] == "draft" && (node["bypass"] == true) == expected)
            });
        }
        self.sources.matches(nodes) && self.downstream == Self::links(nodes, &self.roots)
    }

    pub(in crate::canvas) fn reversed(&self) -> Self {
        let mut next = self.clone();
        for id in &self.roots {
            if let Some(node) = next.sources.0.get_mut(id) {
                node["bypass"] = json!(node["bypass"] != true);
            }
        }
        next
    }
}

impl Launch {
    pub(in crate::canvas) fn capture<'a>(canvas: &'a Canvas, ids: impl IntoIterator<Item = &'a str>) -> Self {
        Self::collect(canvas, ids.into_iter().filter_map(|id| canvas.node(id)))
    }

    pub(in crate::canvas) fn includes(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    /// 切换和删除版本会改写直接引用该版本的草稿
    pub(super) fn version_links(nodes: &[Value], source: &str) -> Self {
        Self(
            nodes
                .iter()
                .filter(|node| {
                    (node["kind"] == "generation" && key(node) == source)
                        || (node["kind"] == "draft" && array(&node["inputs"]).iter().any(|input| input["node"] == source))
                })
                .map(|node| (key(node).to_owned(), state(node, node)))
                .collect(),
        )
    }

    pub(super) fn queued(&self, canvas: &Canvas) -> bool {
        self.0.keys().any(|id| canvas.in_run(id))
    }

    pub(in crate::canvas) fn same_content(node: &Value, other: &Value) -> bool {
        string(&node["name"]) == string(&other["name"]) && state(node, node) == state(other, other)
    }

    pub(in crate::canvas) fn new_node(canvas: &Canvas, node: &Value) -> Self {
        Self::collect(canvas, std::iter::once(node))
    }

    pub(in crate::canvas) fn inputs(canvas: &Canvas, node: &Value, template: Option<&Value>) -> Option<Self> {
        if array(&node["inputs"]).is_empty() {
            return None;
        }
        let mut review = Self::collect(canvas, std::iter::once(node).chain(template));
        review.0.remove(key(node));
        Some(review)
    }

    fn collect<'a>(canvas: &'a Canvas, roots: impl IntoIterator<Item = &'a Value>) -> Self {
        let mut checks = HashMap::new();
        let mut inputs = Vec::new();
        for root in roots {
            let edit = canvas.copy_fields(root);
            checks.insert(key(root).to_owned(), state(root, &edit));
            inputs.extend(array(&edit["inputs"]).iter().map(|i| string(&i["node"]).to_owned()));
            if root["kind"] == "generation" && edit["inputs"] != root["inputs"] {
                inputs.extend(array(&root["inputs"]).iter().map(|i| string(&i["node"]).to_owned()));
            }
        }
        while let Some(id) = inputs.pop() {
            if checks.contains_key(&id) {
                continue;
            }
            let Some(source) = canvas.node(&id) else {
                checks.insert(id, Value::Null);
                continue;
            };
            let edit = canvas.copy_fields(source);
            if source["kind"] == "draft"
                && source["bypass"] == true
                && let Some(input) = sources::primary_input(&edit)
            {
                inputs.push(string(&input["node"]).to_owned());
            }
            checks.insert(id, state(source, &edit));
        }
        Self(checks)
    }

    pub(in crate::canvas) fn matches(&self, nodes: &[Value]) -> bool {
        let mut found = 0;
        for node in nodes {
            if let Some(expected) = self.0.get(key(node)) {
                if state(node, node) != *expected {
                    return false;
                }
                found += 1;
            }
        }
        found == self.0.len() && found != 0
    }
}

impl Canvas {
    pub(in crate::canvas) fn unsaved_agent_input(&self, references: Option<&Launch>) -> Option<&'static str> {
        for edit in self.inspector.active.iter().chain(&self.inspector.held) {
            if !self.node(&edit.key).is_some_and(|n| edit.matches(n)) {
                continue;
            }
            if edit.save_error.is_some() || edit.dirty() || edit.saving > 0 || edit.rename.is_some() {
                return Some("canvasAgent.composer.notSaved");
            }
            if edit.modified() && references.is_some_and(|r| r.includes(&edit.key)) {
                return Some("canvas.run.unsentVersion");
            }
        }
        None
    }
}

fn result(output: &Value) -> Value {
    json!([
        output["id"],
        output["file"],
        output["image"],
        output["video"],
        output["audio"],
        super::super::layout::output_seconds(output),
        output["status"],
        !output["deletedAt"].is_null(),
        output["pending"] == true
    ])
}

// 服务端省略音视频参数的零值。数组中的顺序、索引与提示词片段保留原样
fn normalize(value: &mut Value) {
    if let Some(fields) = value.as_object_mut() {
        fields.retain(|name, item| {
            if name != "prompt" {
                normalize(item);
            }
            !(item.is_null() || *item == false || *item == "" || item.as_f64() == Some(0.) || item.as_array().is_some_and(Vec::is_empty))
        });
    } else if let Some(items) = value.as_array_mut() {
        items.iter_mut().for_each(normalize);
    } else if let Some(n) = value.as_f64() {
        *value = json!(n);
    }
}

fn state(node: &Value, edit: &Value) -> Value {
    let kind = string(&node["kind"]);
    let fields = if kind == "generation" { node } else { edit };
    let inputs: Vec<_> = array(&fields["inputs"]).iter().map(|i| json!([i["node"], i["role"], i["index"].as_u64().unwrap_or(0)])).collect();
    let value = match kind {
        "draft" => {
            let mut draft = edit["draft"].clone();
            if let Some(map) = draft.as_object_mut() {
                map.remove("session");
            }
            normalize(&mut draft);
            draft
        }
        "generation" => {
            let g = &node["generation"];
            let outputs: Vec<_> = array(&g["outputs"]).iter().map(result).collect();
            json!([key(g), media(node), node["chosen"].as_u64().unwrap_or(0), g["sending"] == true, outputs])
        }
        "asset" => json!([media(node), result(output(node))]),
        _ => json!([string(&edit["text"]), edit["script"]]),
    };
    json!({"kind":kind, "bypass":node["bypass"] == true, "inputs":inputs, "value":value})
}
