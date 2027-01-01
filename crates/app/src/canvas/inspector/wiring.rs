//! 草稿的连线随内容保存，生成节点的连线在发起新版本时提交

use super::super::layout::media;
use super::direct::{Files, request_prompt};
use super::sources::matches_role;
use super::*;

/// 目标不在检查器中时，来源的去向
pub(in crate::canvas) enum Link {
    /// 目标还有未保存的编辑，或音频模型尚未读到
    Wait,
    /// 已在输入中，或已写入生成节点尚未提交的修改
    Kept,
    Save(Value),
}

fn audio_roles(op: &str) -> &'static [&'static str] {
    match op {
        "dub" => &["video", "prompt"],
        "separate" => &["audio"],
        _ => &["prompt"],
    }
}

pub(in crate::canvas) fn filter_inputs(value: &mut Value) {
    let before = array(&value["inputs"]);
    let draft = &value["draft"];
    let mut person = false;
    let mut clip = false;
    let mut inputs = Vec::new();
    for link in before {
        let role = string(&link["role"]);
        let keep = if draft["audio"].is_object() {
            audio_roles(string(&draft["audio"]["operation"])).contains(&role) && (role == "prompt" || !std::mem::replace(&mut clip, true))
        } else if draft["videoEdit"].is_object() {
            match role {
                "video" => !std::mem::replace(&mut clip, true),
                "start" | "ref" => {
                    !matches!(string(&draft["videoEdit"]["operation"]), "swap" | "motion") || !std::mem::replace(&mut person, true)
                }
                "prompt" => true,
                _ => false,
            }
        } else {
            true
        };
        if keep {
            let mut next = link.clone();
            if draft["videoEdit"].is_object() && role == "start" {
                next["role"] = json!("ref");
            }
            inputs.push(next);
        }
    }
    set_inputs(value, inputs);
}

fn set_inputs(value: &mut Value, inputs: Vec<Value>) {
    let before = value["inputs"].take();
    prompt::remap(&mut value["draft"]["prompt"], array(&before), &inputs);
    value["inputs"] = Value::Array(inputs);
}

// 点选位置只对应原片的同一条结果。修改其他输入时保留点选位置
pub(in crate::canvas) fn clear_replaced_points(before: &[Value], after: &mut Value) {
    fn source(inputs: &[Value]) -> Option<(&str, u64)> {
        let link = inputs.iter().find(|link| link["role"] == "video")?;
        Some((link["node"].as_str()?, link["index"].as_u64().unwrap_or_default()))
    }
    if !after["draft"]["videoEdit"]["points"].is_null() && source(before) != source(array(&after["inputs"])) {
        fixed::remove(&mut after["draft"]["videoEdit"], "points");
    }
}

impl Canvas {
    pub(in crate::canvas) fn can_fork_version(&self, node: &Value) -> bool {
        self.owner() && node["kind"] == "generation" && node["generation"]["sending"] != true && !tool(node)
    }

    pub(in crate::canvas) fn version_role(&self, original: &Value, link: &Value) -> Option<&'static str> {
        let (source, result) = self.input_source(link)?;
        if !self.can_fork_version(original) || !super::super::edit::can_feed(source) || !result["deletedAt"].is_null() {
            return None;
        }
        let record = &original["generation"];
        if record["audio"].is_object() || record["videoEdit"].is_object() {
            let role = match media(source) {
                "text" | "script" => "prompt",
                "audio" => "audio",
                "video" => "video",
                _ => "ref",
            };
            let allowed =
                if record["audio"].is_object() { audio_roles(string(&record["audio"]["operation"])) } else { &["prompt", "ref", "video"] };
            return allowed.contains(&role).then_some(role);
        }
        match media(source) {
            "image" | "video" if matches_role(source, "ref", result) => Some("ref"),
            "video" => Some("video"),
            _ => None,
        }
    }

    pub(in crate::canvas) fn version_from(&mut self, id: &str, mut link: Value, cx: &mut Context<Self>) {
        let Some(original) = self.node(id) else { return };
        let Some(role) = self.version_role(original, &link) else { return toast::error(cx, t("canvas.wire.refused")) };
        let (mut draft, inputs) = copied_draft("generation", &self.copy_fields(original));
        let mut before = array(&inputs).to_vec();
        let mut next = before.clone();
        if draft["audio"].is_object() || draft["videoEdit"].is_object() {
            next.retain(|old| old["role"] != role);
            if role == "prompt" {
                draft["prompt"] = json!([]);
            }
            link["role"] = json!(role);
        } else {
            let main = before.first_mut();
            let chosen = main.as_ref().map(|old| string(&old["role"]));
            link["role"] = match (role, chosen) {
                ("video", _) => json!("video"),
                (_, Some("start" | "end" | "ref")) => json!(chosen),
                _ if draft["kind"] == "video" => json!("start"),
                _ => json!("ref"),
            };
            if let Some(main) = main {
                main["node"] = link["node"].clone();
                main["index"] = link["index"].clone();
                next.remove(0);
            }
            next.retain(|old| old["node"] != link["node"] || old["index"].as_u64().unwrap_or(0) != link["index"].as_u64().unwrap_or(0));
            if role == "video" && draft["kind"] != "video" {
                let prompt = draft["prompt"].take();
                draft = self.default_draft("video", cx);
                draft["prompt"] = prompt;
            }
        }
        next.insert(0, link);
        prompt::remap(&mut draft["prompt"], &before, &next);
        let mut body = json!({"kind":"draft","draft":draft,"inputs":next});
        filter_inputs(&mut body);
        clear_replaced_points(&before, &mut body);
        self.normalize_draft(&mut body, cx);
        if let Some(problem) = self.input_limit(&body, cx) {
            return toast::error(cx, problem);
        }
        self.anchor = None;
        self.place_branch(body, super::super::Placement::Version(id.to_owned()), cx);
    }

    pub(in crate::canvas) fn accepts_inputs(&self, node: &Value) -> bool {
        if self.read_only || self.in_run(string(&node["key"])) {
            return false;
        }
        let record = &node["generation"];
        node["kind"] == "draft"
            || (node["kind"] == "generation"
                && self.owner()
                && !running(node)
                && !tool(node)
                && !record["audio"].is_object()
                && !record["videoEdit"].is_object()
                && matches!(media(node), "image" | "video"))
    }

    pub(in crate::canvas) fn creates_cycle(&self, source: &str, target: &str) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![source];
        while let Some(id) = stack.pop() {
            if id == target {
                return true;
            }
            if seen.insert(id)
                && let Some(node) = self.node(id)
            {
                stack.extend(self.edge_inputs(node).iter().filter_map(|i| i["node"].as_str()));
            }
        }
        false
    }

    pub(in crate::canvas) fn connect(&mut self, sources: &[Value], target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node(target).cloned() else { return };
        if !self.accepts_inputs(&node) {
            toast::error(cx, t("canvas.wire.refused"));
            return;
        }
        if self.selected != [target] {
            self.select(vec![target.to_owned()], cx);
        }
        self.bind_editor(&node, window, cx);
        self.bring_into_view();
        let Some(edit) = self.inspector.active.as_ref().filter(|e| e.matches(&node)) else { return };
        if edit.save_error.is_some() || edit.composing(cx) {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        if edit.value["draft"]["audio"].is_object() && self.inspector.audio.is_none() {
            if self.inspector.catalog.audio_failed {
                toast::error(cx, t("canvasFixed.audioFailed"));
                return;
            }
            let id = edit.editor.entity_id();
            if let Some((_, links, _)) = self.inspector.pending_wire.as_mut().filter(|(old, _, _)| *old == id) {
                links.extend_from_slice(sources);
            } else {
                self.inspector.pending_wire = Some((id, sources.to_vec(), edit.value["inputs"].clone()));
            }
            self.fetch_fixed_models(cx);
            return;
        }
        let value = match self.with_sources(edit.value.clone(), sources, target, edit.kind == "draft", cx) {
            Ok(value) => value,
            Err(message) => return toast::error(cx, message),
        };
        let Some(edit) = &self.inspector.active else { return };
        if value == edit.value {
            return;
        }
        let reset_text = value["draft"]["prompt"] != edit.value["draft"]["prompt"];
        let reset_extra = value["draft"]["audio"]["operation"] != edit.value["draft"]["audio"]["operation"];
        if self
            .tools
            .framing
            .as_ref()
            .is_some_and(|framing| framing.replace.is_some() || array(&value["inputs"]).iter().any(|input| input["role"] == "end"))
        {
            self.tools.framing = None;
        }
        self.set_parameters(value, reset_text, reset_extra, window, cx);
        self.flush_inspector(cx);
    }

    /// 来源接到草稿后的用途，不能接入时为原因
    pub(in crate::canvas) fn wire_role(&self, source: &str, target: &str, cx: &App) -> Result<String, String> {
        let refused = || t("desktop.canvas.wire.unsupported");
        let (Some(from), Some(node)) = (self.node(source), self.node(target)) else { return Err(refused()) };
        if self.tools.framing.as_ref().is_some_and(|framing| framing.node == target && framing.replace.is_some()) {
            return Ok(t("desktop.canvas.wire.replace"));
        }
        let link = super::super::edit::input(from);
        let base = match self.inspector.active.as_ref().filter(|edit| edit.matches(node)) {
            Some(edit) => edit.value.clone(),
            None => fields(node),
        };
        let value = self.with_sources(base, std::slice::from_ref(&link), target, node["kind"] == "draft", cx)?;
        let role =
            array(&value["inputs"]).iter().rev().find(|input| input["node"] == link["node"]).map(|input| string(&input["role"]).to_owned());
        role.map(|role| t(&format!("desktop.canvas.wire.as.{role}"))).ok_or_else(refused)
    }

    fn with_sources(&self, mut value: Value, sources: &[Value], target: &str, is_draft: bool, cx: &App) -> Result<Value, String> {
        for link in sources {
            let source = string(&link["node"]);
            if array(&value["inputs"]).iter().any(|existing| {
                existing["node"] == source && existing["index"].as_u64().unwrap_or(0) == link["index"].as_u64().unwrap_or(0)
            }) {
                continue;
            }
            if self.creates_cycle(source, target) {
                return Err(t("canvas.wire.loop"));
            }
            let framing = self.tools.framing.as_ref().filter(|framing| framing.node == target);
            if let Some(old) = framing.and_then(|framing| framing.replace.as_ref())
                && self.input_source(link).is_some_and(|(from, result)| matches_role(from, "ref", result))
                && let Some(index) = array(&value["inputs"]).iter().position(|input| input == old)
            {
                let before = array(&value["inputs"]).to_vec();
                value["inputs"][index]["node"] = link["node"].clone();
                value["inputs"][index]["index"] = link["index"].clone();
                let next = array(&value["inputs"]).to_vec();
                prompt::remap(&mut value["draft"]["prompt"], &before, &next);
                continue;
            }
            self.append_source(&mut value, link.clone(), is_draft, false, cx)?;
            let inputs = array(&value["inputs"]);
            let has = |role: &str| inputs.iter().any(|input| input["role"] == role);
            if framing.is_some()
                && has("start")
                && !has("end")
                && let Some(last) = inputs.len().checked_sub(1).filter(|&i| inputs[i]["role"] == "ref")
            {
                value["inputs"][last]["role"] = json!("end");
            }
        }
        Ok(value)
    }

    /// 目标暂时不能接收来源：正在用输入法输入、保存失败待处理，或音频模型尚未读到
    pub(in crate::canvas) fn input_blocked(&mut self, target: &str, cx: &mut Context<Self>) -> bool {
        let Some(node) = self.node(target) else { return false };
        let edits = self.inspector.active.iter().chain(&self.inspector.held);
        if edits.filter(|edit| edit.matches(node)).any(|edit| edit.save_error.is_some() || edit.composing(cx)) {
            return true;
        }
        if node["draft"]["audio"].is_object() && self.inspector.audio.is_none() && !self.inspector.catalog.audio_failed {
            self.fetch_fixed_models(cx);
            return true;
        }
        false
    }

    /// 目标不在检查器中时接入来源，不改变选择。草稿返回待保存的改动，生成节点留作尚未提交的修改
    pub(in crate::canvas) fn link_unselected(
        &mut self,
        sources: &[Value],
        target: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> Result<Link, String> {
        if self.input_blocked(target, cx) {
            return Ok(Link::Wait);
        }
        let Some(node) = self.node(target).cloned() else { return Err(t("canvas.wire.detached")) };
        if node["draft"]["audio"].is_object() && self.inspector.audio.is_none() {
            return Err(t("canvasFixed.audioFailed"));
        }
        if node["kind"] == "draft" {
            if self.inspector.active.iter().chain(&self.inspector.held).any(|edit| edit.matches(&node) && edit.keep()) {
                return Ok(Link::Wait);
            }
            let base = fields(&node);
            let mut value = self.with_sources(base.clone(), sources, target, true, cx)?;
            if value == base {
                return Ok(Link::Kept);
            }
            clear_replaced_points(array(&base["inputs"]), &mut value);
            params::fixed_fields(&mut value["draft"]);
            let expect = json!({"draft":base["draft"],"inputs":base["inputs"]});
            return Ok(Link::Save(json!({"key":target,"draft":value["draft"],"inputs":value["inputs"],"expect":expect})));
        }
        let Some(window) = window else { return Err(t("canvas.wire.detached")) };
        // 另建一份检查器状态读写目标的修改，当前正在编辑的节点不受影响
        let mut current = std::mem::take(&mut self.inspector);
        self.inspector.active = if current.active.as_ref().is_some_and(|edit| edit.matches(&node)) {
            current.active.take()
        } else {
            current.held.iter().position(|edit| edit.matches(&node)).map(|index| current.held.swap_remove(index))
        };
        self.bind_editor(&node, window, cx);
        let edit = self.inspector.active.take();
        self.inspector = current;
        let Some(mut edit) = edit else { return Err(t("canvas.wire.detached")) };
        let value = self.with_sources(edit.value.clone(), sources, target, false, cx);
        if let Ok(value) = &value {
            let rewritten = value["draft"]["prompt"] != edit.value["draft"]["prompt"];
            edit.value = value.clone();
            if rewritten {
                edit.editor.update(cx, |state, cx| state.set_value(display_prompt(&edit.value), window, cx));
            }
        }
        if edit.keep() {
            self.inspector.held.push(edit);
        }
        cx.notify();
        value.map(|_| Link::Kept)
    }

    pub(super) fn append_source(&self, value: &mut Value, link: Value, is_draft: bool, video: bool, cx: &App) -> Result<(), String> {
        let unavailable = || t("canvas.run.blocked.source");
        let (from, result) = self.input_source(&link).ok_or_else(unavailable)?;
        let role = match media(from) {
            "text" | "script" if is_draft => "prompt",
            "audio" => "audio",
            "video" => "video",
            "image" => "ref",
            _ => return Err(t("canvas.wire.refused")),
        };
        // 已注明用作参考的图片不充当首帧
        let still = !video && link["role"] != "ref" && matches_role(from, "ref", result);
        self.append_role(value, link, role, still, cx)
    }

    pub(super) fn append_role(&self, value: &mut Value, mut link: Value, role: &str, still: bool, cx: &App) -> Result<(), String> {
        let mut inputs = array(&value["inputs"]).to_vec();
        let draft = &mut value["draft"];
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let role = if draft["audio"].is_object() {
            let current = string(&draft["audio"]["operation"]);
            let next = match role {
                "video" => "dub",
                "audio" => "separate",
                "prompt" if current == "separate" => "speech",
                "prompt" => current,
                _ => return Err(t("canvas.audio.unsupportedInput")),
            };
            if current != next {
                if !self.operation_available(next, false) {
                    return Err(t("canvas.audio.unsupportedInput"));
                }
                *draft = json!({"kind":"audio","model":"","prompt":draft["prompt"],"outputs":1,"audio":{"operation":next}});
            }
            let allowed = audio_roles(string(&draft["audio"]["operation"]));
            inputs.retain(|i| allowed.contains(&string(&i["role"])) && (role == "prompt" || i["role"] != role));
            role
        } else if draft["videoEdit"].is_object() {
            if role == "audio" {
                return Err(t("canvas.videoEdit.unsupportedInput"));
            }
            if role == "video" || (role == "ref" && matches!(string(&draft["videoEdit"]["operation"]), "swap" | "motion")) {
                inputs.retain(|i| i["role"] != role);
            }
            if role == "ref" {
                draft["videoEdit"]["authorized"] = json!(false);
            }
            role
        } else if matches!(role, "ref" | "video") && still {
            if draft["kind"] == "video" && draft["subjects"] != true && !inputs.iter().any(|i| i["role"] == "start") {
                "start"
            } else {
                "ref"
            }
        } else {
            role
        };
        link["role"] = json!(role);
        if fixed && matches!(role, "video" | "audio") {
            inputs.insert(0, link);
        } else {
            inputs.push(link);
        }
        set_inputs(value, inputs);
        self.normalize_draft(value, cx);
        if !fixed
            && role != "prompt"
            && let Some(problem) = self.input_limit(value, cx)
        {
            return Err(problem);
        }
        Ok(())
    }
}

impl Canvas {
    /// 新版本与单独发起的草稿共用的请求。草稿的版本为空，节点已在别处发起时服务端拒绝且不扣积分
    pub(super) fn generation_payload(&self, node: &Value, edit: &Edit, value: &Value, price: Option<i64>, cx: &App) -> Option<Value> {
        let record = &node["generation"];
        let mut body = value["draft"].clone();
        let inputs = &value["inputs"];
        let draft = edit.kind == "draft";
        body["canvas"] = if draft {
            json!({"node":node["key"],"version":""})
        } else {
            json!({"node":node["key"],"version":record["key"],"inputs":inputs})
        };
        if self.previewing(edit, value, cx) {
            body["draft"] = json!(true);
        }
        if let Some(record) = self.enhancement(edit) {
            body["enhancement"] = json!(record);
        }
        body["requestId"] = json!(format!(
            "{}-{}",
            self.client_key,
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()
        ));
        if let Some(price) = price {
            body["maxUnitCredits"] = json!(price);
        }
        if !draft && *inputs == edit.base["inputs"] && array(inputs).iter().all(|link| link["role"] == "prompt") {
            for field in ["refs", "audios", "videos"] {
                body[field] = Value::Array(array(&record[field]).iter().filter_map(Value::as_str).map(|url| json!({"url":url})).collect());
            }
            if let Some(url) = record["endFrame"].as_str().filter(|s| !s.is_empty()) {
                body["endFrame"] = json!({"url":url});
            }
            for field in ["source", "sources"] {
                if !record[field].is_null() {
                    body[field] = record[field].clone();
                }
            }
            return Some(body);
        }

        let mut sources = Vec::new();
        let mut refs = Vec::new();
        let mut videos = Vec::new();
        let mut audios = Vec::new();
        for link in array(inputs).iter().filter(|i| i["role"] != "prompt") {
            let (source, result) = self.input_source(link)?;
            let role = string(&link["role"]);
            let fields: &[&str] = match role {
                "audio" => &["file"],
                "video" => &["file", "video"],
                _ if media(source) == "video" => &["image"],
                _ => &["file", "image"],
            };
            let url = fields.iter().find_map(|&k| result[k].as_str().filter(|s| !s.is_empty()))?;
            let file = json!({"url":url});
            match role {
                "start" => refs.insert(0, file),
                "end" => body["endFrame"] = file,
                "ref" => refs.push(file),
                "video" => videos.push(file),
                "audio" => audios.push(file),
                _ => return None,
            }
            if source["kind"] == "generation"
                && let Some(id) = result["id"].as_str().filter(|id| !id.is_empty())
            {
                sources.push(id);
            }
        }

        if draft {
            let urls = |files: &[Value]| files.iter().map(|file| string(&file["url"]).to_owned()).collect();
            let files = Files { refs: urls(&refs), videos: videos.len(), audios: audios.len(), end_frame: !body["endFrame"].is_null() };
            let texts: Vec<_> = array(inputs)
                .iter()
                .filter(|link| link["role"] == "prompt")
                .map(|link| self.node(string(&link["node"])).and_then(super::sources::source_text).unwrap_or_default())
                .collect();
            body["prompt"] = json!(request_prompt(&body["prompt"], &texts, &files));
        }

        // 从资源库带入的版本可能含独立的文件，只有画布连线对应的文件随输入替换
        let old = params::counts(&edit.base["inputs"]);
        for (field, files, count) in [("refs", refs, old.references), ("videos", videos, old.videos), ("audios", audios, old.audios)] {
            let mut files = files;
            files.extend(array(&record[field]).iter().skip(count as usize).filter_map(Value::as_str).map(|url| json!({"url":url})));
            body[field] = Value::Array(files);
        }
        if !old.end_frame
            && body["endFrame"].is_null()
            && let Some(url) = record["endFrame"].as_str().filter(|s| !s.is_empty())
        {
            body["endFrame"] = json!({"url":url});
        }
        if let Some(first) = sources.first() {
            body["source"] = json!(first);
            body["sources"] = json!(sources);
        }
        Some(body)
    }
}
