//! 替换时核对目标原件、生成版本及所有直接引用它的节点

use super::*;

mod receipt;
mod redirect;
mod upload;

pub(in crate::canvas) use redirect::Redirect;

#[derive(Clone)]
pub(in crate::canvas) struct Replacement {
    scope: Scope,
    id: String,
    kind: String,
    solo: Option<String>,
    hide_ungrouped: bool,
    original: inspector::Launch,
    linked: HashMap<String, Value>,
    uploaded: bool,
}

fn inputs(node: &Value) -> Vec<Value> {
    let mut items = array(&node["inputs"]).to_vec();
    for item in &mut items {
        if item.is_object() && item["index"].is_null() {
            item["index"] = json!(0);
        }
    }
    items
}

fn input_changed(draft: &mut Value, role: &str) {
    let Some(edit) = draft.get_mut("videoEdit").and_then(Value::as_object_mut) else { return };
    match role {
        "ref" if edit.get("authorized").and_then(Value::as_bool) == Some(true) => {
            edit.remove("authorized");
        }
        "video" => {
            edit.remove("points");
        }
        _ => {}
    }
}

fn remap_prompt(prompt: &mut Value, pointed: &[Value], kept: &[Value]) {
    inspector::prompt::remap_copied(prompt, pointed, kept);
    if let Some(parts) = prompt.as_array_mut() {
        parts.dedup_by(|part, previous| {
            if let (Some(a), Some(b)) = (previous.as_str(), part.as_str()) {
                *previous = json!(format!("{a}{b}"));
                return true;
            }
            false
        });
    }
}

fn linked(nodes: &[Value], frames: &[Value], id: &str) -> HashMap<String, Value> {
    nodes
        .iter()
        .filter(|n| key(n) == id || array(&n["inputs"]).iter().any(|input| input["node"] == id))
        .map(|n| {
            let frame = frames.iter().find(|f| n["frame"] == f["key"]);
            let name = (key(n) == id).then(|| n["name"].as_str().unwrap_or_default());
            (
                key(n).to_owned(),
                json!([name, array(&n["versions"]), n["frame"], frame.map(|f| (f["locked"] == true, f["collapsed"] == true))]),
            )
        })
        .collect()
}

impl Replacement {
    fn capture(canvas: &Canvas, node: &Value, cx: &App) -> Self {
        let id = key(node);
        let linked = linked(&canvas.nodes, &canvas.frames, id);
        let original = inspector::Launch::capture(canvas, linked.keys().map(String::as_str));
        Self {
            scope: Scope::new(canvas, cx),
            id: id.to_owned(),
            kind: media(node).to_owned(),
            solo: canvas.manage.solo.clone(),
            hide_ungrouped: canvas.manage.hide_ungrouped,
            original,
            linked,
            uploaded: false,
        }
    }

    fn same(&self, nodes: &[Value], frames: &[Value]) -> bool {
        self.original.matches(nodes) && self.linked == linked(nodes, frames, &self.id)
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        let content = &snapshot.content;
        !self.scope.client.workspace_gone()
            && !self.scope.client.is_canvas_guest()
            && sync::editable(&self.scope.client, content)
            && self.same(&content.nodes, &content.frames)
            && layout::visible(&content.nodes, &content.groups, &content.frames, self.solo.as_deref(), self.hide_ungrouped)
                .iter()
                .any(|n| key(n) == self.id)
    }

    fn current(&self, canvas: &Canvas, cx: &App) -> bool {
        self.scope.current(canvas, cx)
            && !canvas.failed
            && canvas.boxes.contains_key(&self.id)
            && self.same(&canvas.nodes, &canvas.frames)
            && self.linked.keys().all(|id| !canvas.in_run(id))
    }

    fn unsaved(&self, canvas: &Canvas) -> bool {
        canvas.unsaved_edits()
            && self.linked.keys().filter_map(|id| canvas.node(id)).any(|node| canvas.copy_fields(node) != inspector::fields(node))
    }

    fn selected(&self, canvas: &Canvas, cx: &App) -> bool {
        canvas.replace_target().is_some_and(|n| key(n) == self.id) && self.settled(canvas, cx)
    }

    /// 原节点未变、没有未保存的内容，也没有其他任务在处理它
    fn settled(&self, canvas: &Canvas, cx: &App) -> bool {
        self.current(canvas, cx) && !self.unsaved(canvas) && !canvas.slots.on(&self.id)
    }

    pub(in crate::canvas) fn kind(&self) -> &str {
        &self.kind
    }

    pub(in crate::canvas) fn conflict(&self) -> &'static str {
        if self.uploaded { "canvasReplace.uploaded" } else { "canvasReplace.changed" }
    }

    pub(in crate::canvas) fn drops_images(&self, canvas: &Canvas) -> bool {
        self.kind == "video"
            && canvas.nodes.iter().any(|n| {
                array(&n["inputs"]).iter().any(|i| i["node"] == self.id && matches!(i["role"].as_str(), Some("ref" | "start" | "end")))
            })
    }
}

impl Canvas {
    pub(in crate::canvas) fn start_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.can_import(cx) {
            return;
        }
        let Some(node) = self.replace_target().filter(|node| !self.slots.on(key(node))) else { return };
        let expected = Replacement::capture(self, node, cx);
        if expected.unsaved(self) {
            self.flush_inspector(cx);
            return toast::error(cx, t("canvasReplace.unsaved"));
        }
        if !expected.current(self, cx) {
            return toast::error(cx, t("canvasReplace.changed"));
        }
        let audio = expected.kind == "audio";
        self.library.replacement = Some(expected);
        if audio {
            self.replace_file(cx);
        } else {
            self.open_panel(Panel::Replace, window, cx);
        }
    }

    pub(in crate::canvas) fn replacement_current(&self, cx: &App) -> bool {
        self.library.replacement.as_ref().is_some_and(|request| request.selected(self, cx))
    }

    fn take_replacement(&mut self, cx: &mut Context<Self>) -> Option<Replacement> {
        if self.busy || !self.can_import(cx) {
            return None;
        }
        let expected = self.library.replacement.take()?;
        self.panel = None;
        cx.notify();
        if !expected.selected(self, cx) {
            toast::error(cx, t("canvasReplace.changed"));
            return None;
        }
        Some(expected)
    }

    pub(in crate::canvas) fn choose_replacement(&mut self, value: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(asset) = value["id"].as_str().filter(|id| !id.is_empty()) else { return };
        let Some(expected) = self.take_replacement(cx) else { return };
        if value["media"] != expected.kind {
            return toast::error(cx, t("canvas.node.replaceFailed"));
        }
        if let Some(existing) = self.nodes.iter().find(|n| {
            key(n) != expected.id
                && ((n["kind"] == "asset" && output(n)["id"] == asset)
                    || (n["kind"] == "generation" && array(&n["generation"]["outputs"]).iter().any(|o| o["id"] == asset)))
        }) {
            if self.realtime() {
                return self.redirect_to(expected, existing.clone(), asset, false, cx);
            }
            if self.boxes.contains_key(key(existing)) {
                self.reveal(key(existing).to_owned(), window, cx);
            }
            toast::show(cx, t("canvas.alreadyHere"), false);
            return;
        }
        if value["entry"]["kind"] == "asset" {
            self.confirm_upload(expected, upload::Source::Library(asset.to_owned()), cx);
        } else if self.node(&expected.id).is_some_and(|n| n["kind"] == "draft") {
            self.redirect_to(expected, value["entry"].clone(), asset, true, cx);
        } else {
            self.replace_content(expected, asset.to_owned(), cx);
        }
    }

    fn replace_content(&mut self, expected: Replacement, asset: String, cx: &mut Context<Self>) {
        let id = expected.id.clone();
        if self.realtime()
            && let Some(existing) = self.nodes.iter().find(|n| key(n) != id && n["kind"] == "asset" && output(n)["id"] == asset)
        {
            return self.redirect_to(expected, existing.clone(), &asset, false, cx);
        }
        if self.node(&id).is_some_and(|n| n["kind"] == "draft") {
            return self.redirect_to(expected, json!({"kind":"asset","asset":asset}), &asset, true, cx);
        }
        if self.node(&id).is_some_and(|n| output(n)["id"] != asset) {
            self.send_replacement(&id, asset, expected, cx);
        }
    }
}
