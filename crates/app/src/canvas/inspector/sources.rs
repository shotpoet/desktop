//! 解析草稿实际使用的来源、结果与文本，连续生成按同一套规则检查依赖

use super::super::layout::{key, media, output, output_ready};
use super::*;
use shotpoet_core::api::models::InputMode;

fn input_result<'a>(node: &'a Value, input: &Value) -> &'a Value {
    if node["kind"] == "asset" {
        return output(node);
    }
    let index = input["index"].as_u64().unwrap_or(0) as usize;
    let result = &node["generation"]["outputs"][index];
    if result.is_object() && result["deletedAt"].is_null() && !output_ready(result) && output_ready(output(node)) {
        output(node)
    } else {
        result
    }
}

pub(in crate::canvas) fn primary_input(node: &Value) -> Option<&Value> {
    ["video", "start", "ref"].iter().find_map(|role| array(&node["inputs"]).iter().find(|input| input["role"] == *role))
}

pub(in crate::canvas) fn matches_role(source: &Value, role: &str, result: &Value) -> bool {
    match role {
        "video" => media(source) == "video",
        "audio" => media(source) == "audio",
        "prompt" => matches!(media(source), "text" | "script"),
        "ref" | "start" | "end" => {
            media(source) == "image"
                || (media(source) == "video" && (result["image"].is_string() || source["kind"] == "draft" || running(source)))
        }
        _ => false,
    }
}

// 引用的角色与场景换成名称，没有对应的内容时保留括号里的文字
fn named(text: &str, elements: &[&Value]) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("@[") {
        let (before, tail) = rest.split_at(start);
        result.push_str(before);
        let inner = &tail[2..];
        match inner.find(['[', ']']) {
            Some(end) if end > 0 && inner[end..].starts_with(']') => {
                let key = inner[..end].trim();
                let found = elements.iter().find(|item| item["id"] == key || item["name"] == key);
                result.push_str(found.map_or(key, |item| string(&item["name"])));
                rest = &inner[end + 1..];
            }
            _ => {
                result.push_str("@[");
                rest = inner;
            }
        }
    }
    result + rest
}

pub(in crate::canvas) fn source_text(node: &Value) -> Option<String> {
    if node["kind"] == "text" {
        return node["text"].as_str().map(str::to_owned);
    }
    let script = &node["script"];
    if !script.is_object() {
        return None;
    }
    let mut lines: Vec<_> = ["title", "style"].iter().map(|field| string(&script[field]).to_owned()).filter(|s| !s.is_empty()).collect();
    let mut elements = Vec::new();
    for field in ["characters", "scenes"] {
        lines.push(String::new());
        for item in array(&script[field]) {
            elements.push(item);
            lines.push(format!("- {}: {}", string(&item["name"]), string(&item["prompt"])));
        }
    }
    lines.push(String::new());
    for (i, shot) in array(&script["shots"]).iter().enumerate() {
        let image = named(string(&shot["image"]), &elements);
        lines.push(format!("{}. ({}s) {image} {}", i + 1, shot["seconds"], string(&shot["video"])).trim().to_owned());
        if let Some(text) = shot["dialogue"].as_str().filter(|s| !s.is_empty()) {
            lines.push(text.to_owned());
        }
    }
    Some(lines.join("\n").trim().to_owned())
}

impl Canvas {
    /// 跳过的草稿沿主输入向上查找，未完成的序号优先使用同一节点上已完成的结果
    pub(in crate::canvas) fn input_source(&self, input: &Value) -> Option<(&Value, &Value)> {
        let mut current = input;
        for _ in 0..=self.nodes.len() {
            let node = self.node(string(&current["node"]))?;
            if node["kind"] == "draft" && node["bypass"] == true {
                current = primary_input(node)?;
                continue;
            }
            return Some((node, input_result(node, current)));
        }
        None
    }

    pub(super) fn source_seconds(&self, input: &Value) -> Option<f64> {
        let (source, result) = self.input_source(input)?;
        [&result["seconds"], &result["duration"], &source["generation"]["duration"], &source["draft"]["duration"]]
            .into_iter()
            .filter_map(Value::as_f64)
            .find(|n| *n > 0.)
    }

    pub(in crate::canvas) fn stale_sources(&self, node: &Value) -> Vec<String> {
        let record = &node["generation"];
        if node["kind"] != "generation" || tool(node) || record["sending"] == true || string(&record["source"]).is_empty() {
            return vec![];
        }
        let known = array(&record["sources"]);
        let mut stale = Vec::new();
        for input in array(&node["inputs"]) {
            let Some(source) = self.node(string(&input["node"])) else { continue };
            if source["kind"] != "generation" || !source["generation"].is_object() {
                continue;
            }
            let id = &input_result(source, input)["id"];
            if (string(id).is_empty() || (*id != record["source"] && !known.contains(id))) && !stale.iter().any(|k| k == key(source)) {
                stale.push(key(source).to_owned());
            }
            if known.is_empty() {
                break;
            }
        }
        stale
    }

    pub(super) fn prompt_text(&self, value: &Value) -> String {
        let draft = &value["draft"];
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        // 音频和视频编辑的生成记录已包含连线带入的文字
        if fixed && value["kind"] == "generation" {
            return array(&draft["prompt"]).iter().filter_map(Value::as_str).collect::<String>().trim().to_owned();
        }
        let inputs: Vec<_> = array(&value["inputs"])
            .iter()
            .filter(|i| i["role"] == "prompt")
            .filter_map(|i| self.node(string(&i["node"])).and_then(source_text))
            .collect();
        let mut inserted = HashSet::new();
        let mut text = String::new();
        for part in array(&value["draft"]["prompt"]) {
            if let Some(index) = part["text"].as_u64().and_then(|i| i.checked_sub(1))
                && let Some(input) = inputs.get(index as usize)
            {
                text.push_str(input);
                inserted.insert(index as usize);
            } else if let Some(s) = part.as_str() {
                text.push_str(s);
            } else if !fixed && part.is_object() {
                text.push('@');
                text.push_str(string(&part["name"]));
            }
        }
        let mut full =
            inputs.into_iter().enumerate().filter(|(i, s)| !inserted.contains(i) && !s.is_empty()).map(|(_, s)| s).collect::<Vec<_>>();
        full.push(text);
        full.join("\n\n").trim().to_owned()
    }

    pub(super) fn source_issue(&self, inputs: &[Value], members: &[String]) -> Option<String> {
        for input in inputs {
            let Some((source, result)) = self.input_source(input) else { return Some(t("canvas.run.blocked.source")) };
            if !matches_role(source, string(&input["role"]), result) {
                return Some(t("composer.references.unavailable"));
            }
            if members.iter().any(|id| id == key(source)) {
                continue;
            }
            if source["kind"] == "draft" {
                return Some(t("canvas.composer.inputDraft"));
            }
            if input["role"] == "prompt" {
                if source_text(source).is_none_or(|text| text.trim().is_empty()) {
                    return Some(t("canvas.composer.inputText"));
                }
            } else if result.is_null()
                || !result["deletedAt"].is_null()
                || (source["kind"] == "generation" && result["status"] != "succeeded")
            {
                return Some(t(if running(source) { "canvas.composer.inputRunning" } else { "canvas.composer.inputFailed" }));
            }
        }
        None
    }

    pub(super) fn input_limit(&self, value: &Value, cx: &App) -> Option<String> {
        let draft = &value["draft"];
        let inputs = &value["inputs"];
        let model = self.store.read(cx).model(string(&draft["model"]))?;
        let counts = params::counts(inputs);
        let mode = params::mode(draft, inputs);
        let caps = model.capabilities_of(Some(mode));
        let count = |name: &str, n: i64| Some(t_with(&format!("composer.references.{name}"), &[("count", n.to_string())]));
        if caps.resolutions.is_empty()
            || (counts.end_frame && !model.capabilities_by_input.contains_key(&InputMode::Frames) && !caps.end_frame)
            || (draft["subjects"] == true
                && mode == InputMode::Reference
                && !model.capabilities_by_input.contains_key(&InputMode::Reference))
        {
            return Some(t("composer.references.unavailable"));
        }
        if counts.end_frame && counts.videos > 0 {
            return Some(t("errors.generation.videosWithFrames"));
        }
        if counts.end_frame && counts.audios > 0 {
            return Some(t("errors.generation.audiosWithFrames"));
        }
        if i64::from(counts.references) > caps.max_references {
            return if caps.max_references == 0 { Some(t("composer.references.unsupported")) } else { count("max", caps.max_references) };
        }
        if i64::from(counts.videos) > caps.max_videos {
            return count("maxVideos", caps.max_videos);
        }
        if i64::from(counts.audios) > caps.max_audios {
            return count("maxAudios", caps.max_audios);
        }
        let mut tenths = 0.;
        for input in array(inputs).iter().filter(|input| input["role"] == "audio") {
            if let Some(secs) = self.source_seconds(input) {
                let span = (secs * 10.).round();
                if span > 0. && span < caps.min_audio_seconds as f64 * 10. {
                    return count("audioTooShort", caps.min_audio_seconds);
                }
                tenths += span;
            }
        }
        if caps.max_audio_seconds > 0 && tenths > caps.max_audio_seconds as f64 * 10. {
            return count("audioTooLong", caps.max_audio_seconds);
        }
        None
    }

    pub(super) fn visual_issue(&self, value: &Value, cx: &App) -> Option<String> {
        if let Some(issue) = self.input_limit(value, cx) {
            return Some(issue);
        }
        let draft = &value["draft"];
        let inputs = &value["inputs"];
        let model = self.store.read(cx).model(string(&draft["model"]))?;
        let caps = model.capabilities_of(Some(params::mode(draft, inputs)));
        let counts = params::counts(inputs);
        if i64::from(counts.references) < caps.min_references {
            return Some(t_with("composer.references.min", &[("count", caps.min_references.to_string())]));
        }
        let length = self.prompt_text(value).chars().count();
        if caps.max_prompt > 0 && length > caps.max_prompt as usize {
            return Some(t_with("composer.promptCount", &[("length", length.to_string()), ("max", caps.max_prompt.to_string())]));
        }
        None
    }
}
