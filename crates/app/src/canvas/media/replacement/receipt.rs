//! 整体验证替换回执，输入为空时兼容服务端的空数组和空值

use super::*;

fn inputs(node: &Value) -> Vec<Value> {
    let mut items = array(&node["inputs"]).to_vec();
    for item in &mut items {
        if item.is_object() && item["index"].is_null() {
            item["index"] = json!(0);
        }
    }
    items
}

fn valid_change(source: &Value, node: &Value, patch: Option<&Value>) -> bool {
    let before = inputs(node);
    let mut pointed = before.clone();
    let mut kept = Vec::new();
    let mut portrait = false;
    for input in &mut pointed {
        if input["node"] == source["key"] {
            let role = input["role"].as_str().unwrap_or_default();
            portrait |= role == "ref";
            let valid = match media(source) {
                "audio" => role == "audio",
                "video" if role == "video" => true,
                "video" if source["kind"] == "asset" => false,
                _ => matches!(role, "ref" | "start" | "end"),
            };
            if !valid {
                continue;
            }
            input["index"] = source["chosen"].clone();
        }
        if !kept.contains(input) {
            kept.push(input.clone());
        }
    }
    let mut draft = node["draft"].clone();
    if draft.is_object() && kept.len() < pointed.len() {
        inspector::prompt::remap(&mut draft["prompt"], &pointed, &kept);
    }
    if portrait && draft["videoEdit"]["authorized"] == true {
        draft["videoEdit"]["authorized"] = json!(false);
    }
    let Some(patch) = patch else { return before == kept && draft == node["draft"] };
    if !patch.get("inputs").is_some_and(|i| i.is_array() || i.is_null()) || inputs(patch) != kept {
        return false;
    }
    let mut actual = patch.get("draft").unwrap_or(&node["draft"]).clone();
    if draft["videoEdit"]["authorized"] == false && actual["videoEdit"].is_object() && actual["videoEdit"]["authorized"].is_null() {
        actual["videoEdit"]["authorized"] = json!(false);
    }
    draft == actual
}

fn versions_match(before: &Value, after: &Value) -> bool {
    let actual = array(&after["versions"]);
    let original = array(&before["versions"]);
    let source = key(&before["generation"]);
    let next = key(&after["generation"]);
    if after["kind"] == "asset" {
        return actual.is_empty();
    }
    if after["kind"] != "generation" || next.is_empty() {
        return false;
    }
    if original.len() < 2 || !original.iter().any(|v| v == source) {
        return actual.is_empty();
    }
    let mut versions: Vec<_> = original
        .iter()
        .filter(|v| **v == source || **v != next)
        .map(|v| if v == source { next } else { v.as_str().unwrap_or_default() })
        .collect();
    if versions.len() < 2 {
        versions.clear();
    }
    actual == versions
}

impl Replacement {
    fn confirmed(&self, canvas: &Canvas, asset: &Value, reply: &Value) -> bool {
        let replaced = &reply["node"];
        let Some(before) = canvas.node(&self.id) else { return false };
        if self.id != key(replaced)
            || self.kind != media(replaced)
            || !versions_match(before, replaced)
            || !ready(replaced)
            || output(replaced)["id"] != *asset
            || inputs(before) != inputs(replaced)
            || replaced["chosen"].as_u64() != Some(layout::output_index(replaced) as u64)
            || !reply["changed"].is_array()
        {
            return false;
        }
        let mut changes = HashMap::new();
        for patch in array(&reply["changed"]) {
            if changes.insert(key(patch), patch).is_some() {
                return false;
            }
        }
        for id in self.linked.keys().filter(|id| **id != self.id) {
            let Some(node) = canvas.node(id) else { return false };
            if !valid_change(replaced, node, changes.remove(id.as_str())) {
                return false;
            }
        }
        changes.is_empty()
    }
}

impl Canvas {
    pub(in crate::canvas) fn apply_replacement(&mut self, expected: &Replacement, asset: &Value, reply: &Value, cx: &mut Context<Self>) {
        if !expected.current(self, cx) || expected.unsaved(self) || !expected.confirmed(self, asset, reply) {
            self.full_pending = true;
            self.cancel_close();
            return toast::error(cx, t("canvasReplace.unconfirmed"));
        }
        let replaced = &reply["node"];
        let dropped = replaced["kind"] == "asset" && expected.drops_images(self);
        // 名称、坐标和画框归属仍由各自的编辑操作维护
        let Some(node) = self.nodes.iter_mut().find(|n| key(n) == expected.id).and_then(Value::as_object_mut) else { return };
        for field in ["kind", "generation", "upload", "chosen", "versions"] {
            if let Some(value) = replaced.get(field) {
                node.insert(field.to_owned(), value.clone());
            } else {
                node.remove(field);
            }
        }
        for patch in array(&reply["changed"]) {
            let Some(node) = self.nodes.iter_mut().find(|n| key(n) == key(patch)) else { continue };
            node["inputs"] = json!(array(&patch["inputs"]));
            if patch["draft"].is_object() {
                node["draft"] = patch["draft"].clone();
            }
        }
        if dropped {
            toast::show(cx, t("canvas.node.replaceDropped"), false);
        }
        self.relayout();
    }
}
