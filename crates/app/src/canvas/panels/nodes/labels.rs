//! 节点列表和查找共用的生成标签与提示词

use super::*;

fn field<'a>(value: &'a Value, name: &str) -> &'a str {
    value[name].as_str().unwrap_or_default()
}

pub(in crate::canvas) fn prompt_text(record: &Value) -> String {
    let mut text = String::new();
    for part in array(&record["prompt"]) {
        if let Some(s) = part.as_str().or_else(|| part["text"].as_str()) {
            text.push_str(s);
            continue;
        }
        text.push(' ');
        if let Some((key, index)) = [
            ("composer.mention.image", &part["ref"]),
            ("composer.mention.video", &part["video"]),
            ("composer.referenceAudio", &part["audio"]),
        ]
        .into_iter()
        .find(|(_, index)| index.is_number())
        {
            text.push('@');
            text.push_str(&t_with(key, &[("index", index.to_string())]));
        } else if part["text"].is_number() {
            text.push_str(field(part, "name"));
        }
        text.push(' ');
    }
    text.trim().split('\n').map(|line| line.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n")
}

/// 同一组有序输入和相同提示词中，只有最早加入的节点是原版
pub(super) fn variations(nodes: &[Value]) -> HashSet<&str> {
    let mut first = HashMap::new();
    let mut variants = HashSet::new();
    for n in nodes.iter().filter(|n| n["kind"] == "generation" && n["generation"].is_object()) {
        let inputs = array(&n["inputs"]).iter().map(|i| (field(i, "node"), field(i, "role"), i["index"].as_u64())).collect::<Vec<_>>();
        let mut current = (timestamp(&n["createdAt"]).unwrap_or_default(), key(n));
        match first.entry((prompt_text(&n["generation"]), inputs)) {
            std::collections::hash_map::Entry::Occupied(mut old) => {
                if current < *old.get() {
                    current = old.insert(current);
                }
                variants.insert(current.1);
            }
            std::collections::hash_map::Entry::Vacant(slot) => {
                slot.insert(current);
            }
        }
    }
    variants
}

fn translated(prefix: &str, operation: &str, fallback: &str) -> String {
    let key = format!("{prefix}.{operation}");
    let text = t(&key);
    if text == key { t(fallback) } else { text }
}

pub(super) fn label(canvas: &Canvas, node: &Value, variation: bool) -> String {
    let record = &node["generation"];
    match field(node, "kind") {
        "text" => return t("canvas.labels.text"),
        "script" => return t("canvas.labels.script"),
        "draft" => return t("canvas.labels.draft"),
        "tool" if node["cut"].is_object() => return t("canvas.labels.cut"),
        "tool" => return t("canvas.director.label"),
        "asset" => return t("canvas.labels.upload"),
        _ => {}
    }
    if record["kind"] == "audio" {
        return translated("canvasInspector.audioTools", record["audio"]["operation"].as_str().unwrap_or("speech"), "common.audio");
    }
    if record["videoEdit"].is_object() {
        return translated("canvasInspector.videoEditTools", field(&record["videoEdit"], "operation"), "common.video");
    }
    if record["erased"] == true {
        return t(if record["model"] == "video-eraser" { "common.erasePrecise" } else { "common.eraseSubtitles" });
    }
    if !field(record, "refined").is_empty() {
        return translated("common.refine", field(record, "refined"), "detail.nodes.editing");
    }
    if variation {
        return t("canvas.labels.variation");
    }
    let Some(parent) = layout::parent(node).and_then(|id| canvas.node(id)).and_then(|n| n.get("generation")).filter(|g| g.is_object())
    else {
        return t("detail.nodes.original");
    };
    if record["finalized"] == true {
        return t("detail.nodes.finalize");
    }
    if record["kind"] == "video" && parent["kind"] != "video" {
        return t("detail.nodes.animate");
    }
    let edit = field(record, "editKind");
    if prompt_text(record) == prompt_text(parent) {
        if record["model"] != parent["model"] {
            return t("detail.nodes.model");
        }
        if ["ratio", "resolution", "quality", "duration", "sound", "draft", "transparent"].iter().any(|k| record[*k] != parent[*k]) {
            return t("detail.nodes.settings");
        }
    } else if !edit.is_empty() {
        return translated("detail.edits", edit, "detail.nodes.editing");
    } else if array(&record["prompt"]).iter().any(|p| p["mark"].is_number()) {
        return t("detail.nodes.editing");
    } else if record["kind"] == "video" && !array(&record["videos"]).is_empty() {
        return t("detail.nodes.clip");
    }
    let sources = std::iter::once(&record["source"]).chain(array(&record["sources"])).filter_map(Value::as_str).filter(|s| !s.is_empty());
    if edit.is_empty() && (array(&node["inputs"]).len() >= 2 || sources.collect::<HashSet<_>>().len() >= 2) {
        return t("canvas.labels.composition");
    }
    t("detail.nodes.reference")
}
