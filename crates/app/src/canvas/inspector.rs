//! 单个节点的内容与生成参数，文本和草稿按编辑前的内容校验并保存

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputContent, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqwest::Method;
use serde_json::{Value, json};

use super::{Canvas, layout::array};
use crate::i18n::{language, t, t_with};
use crate::theme::{Palette, ThemeExt as _, Typography as _};
use crate::ui::{
    button, field, icon,
    menu::{self, MenuView},
    popup::{Align, BoundsCell, Place, Side},
    toast,
};

mod controls;
mod fixed;
mod panel;
pub(super) mod params;
pub(super) mod prompt;
mod run;
pub(super) mod script;
pub(super) mod sources;

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Inspector {
    active: Option<Edit>,
    sheet: Option<script::Sheet>,
    pub(super) focus_new: Option<String>,
    timer: Option<Task<()>>,
    pub(super) menu: Option<(Bounds<Pixels>, Entity<MenuView>, Subscription)>,
    held: HashMap<String, (Value, Option<SaveError>)>,
    audio: Option<Vec<Value>>,
    video: Option<Vec<Value>>,
    fetching: bool,
    run: run::RunState,
}

#[derive(Clone, Copy, PartialEq)]
enum SaveError {
    Conflict,
    Failed,
}

struct Edit {
    key: String,
    kind: String,
    version: String,
    name: Entity<InputState>,
    editor: Entity<TextareaState>,
    audio_input: Entity<TextareaState>,
    base: Value,
    value: Value,
    save_error: Option<SaveError>,
    hidden: HashSet<String>,
    media: &'static str,
    dialogue: bool,
}

pub(super) fn fields(node: &Value) -> Value {
    let mut value = json!({"name":string(&node["name"]),"text":string(&node["text"]),"inputs":array(&node["inputs"])});
    if node["kind"] == "script" && node["script"].is_object() {
        value["script"] = node["script"].clone();
    }
    if node["kind"] == "generation" {
        value["draft"] = params::from_record(&node["generation"]);
    } else if node["kind"] == "draft" {
        value["draft"] = node["draft"].clone();
    }
    value
}

fn display_prompt(value: &Value) -> InputContent {
    if value["draft"].is_null() { InputContent::new(string(&value["text"]).to_owned()) } else { prompt::content(&value["draft"]["prompt"]) }
}

fn audio_key(value: &Value) -> &'static str {
    if value["draft"]["audio"]["operation"] == "music" { "lyrics" } else { "style" }
}

impl Edit {
    fn dirty(&self) -> bool {
        self.value["name"] != self.base["name"]
            || self.value["text"] != self.base["text"]
            || self.value["script"] != self.base["script"]
            || (self.kind == "draft" && self.value != self.base)
    }

    fn modified(&self) -> bool {
        self.kind == "generation" && self.value["draft"] != self.base["draft"]
    }

    fn patch(&self) -> Value {
        let mut patch = json!({"key":self.key});
        if self.kind == "draft" {
            patch["draft"] = self.value["draft"].clone();
            patch["inputs"] = self.value["inputs"].clone();
            patch["expect"] = json!({"draft":self.base["draft"],"inputs":self.base["inputs"]});
        }
        if self.base["script"] != self.value["script"] {
            patch["script"] = self.value["script"].clone();
            patch["expectScript"] = self.base["script"].clone();
        }
        if self.base["text"] != self.value["text"] {
            patch["text"] = self.value["text"].clone();
            patch["expectText"] = self.base["text"].clone();
        }
        if self.kind != "draft" && self.base["name"] != self.value["name"] {
            patch["name"] = self.value["name"].clone();
            patch["expectName"] = self.base["name"].clone();
        }
        patch
    }
}

impl Canvas {
    pub(super) fn default_draft(&self, kind: &str, cx: &App) -> Value {
        params::defaults(kind, &self.store.read(cx).acct.models)
    }

    pub(super) fn inspector_focused(&self, window: &Window, cx: &App) -> bool {
        self.inspector.menu.is_some()
            || self.inspector.active.as_ref().is_some_and(|edit| {
                edit.editor.read(cx).focus_handle(cx).is_focused(window)
                    || edit.name.read(cx).focus_handle(cx).is_focused(window)
                    || edit.audio_input.read(cx).focus_handle(cx).is_focused(window)
            })
    }

    pub(super) fn focus_inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.selected.len() != 1 || self.in_run(&self.selected[0]) {
            return;
        }
        let Some(node) = self.node(&self.selected[0]).cloned() else { return };
        self.bind_editor(&node, window, cx);
        let Some(edit) = &self.inspector.active else { return };
        if edit.kind == "asset" || tool(&node) || (edit.kind == "generation" && !self.owner()) {
            edit.name.update(cx, |s, cx| s.focus(window, cx));
        } else {
            edit.editor.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    fn bind_editor(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let key = string(&node["key"]);
        let kind = string(&node["kind"]);
        let version = string(&node["generation"]["key"]);
        let base = fields(node);
        let normal = if kind == "draft" && string(&base["draft"]["model"]).is_empty() {
            let mut value = base.clone();
            self.normalize_draft(&mut value, cx);
            Some(value)
        } else {
            None
        };
        if let Some(edit) = self.inspector.active.as_mut()
            && edit.key == key
            && edit.kind == kind
            && edit.version == version
        {
            if edit.base == base
                && string(&edit.value["draft"]["model"]).is_empty()
                && let Some(normal) = normal
                && !string(&normal["draft"]["model"]).is_empty()
            {
                let prompt = edit.value["draft"]["prompt"].clone();
                edit.value["draft"] = normal["draft"].clone();
                edit.value["draft"]["prompt"] = prompt;
            }
            if edit.base == base || self.busy || self.loading || edit.save_error.is_some() {
                return;
            }
            if edit.dirty() {
                edit.save_error = Some(SaveError::Conflict);
                self.inspector.timer = None;
                return;
            }
            if edit.modified() && edit.base["draft"] == base["draft"] {
                edit.base = base.clone();
                edit.value["name"] = base["name"].clone();
                edit.value["inputs"] = base["inputs"].clone();
                return;
            }
        }
        if let Some(old) = self.inspector.active.take() {
            if old.modified() && old.key != key {
                self.inspector.held.insert(old.version, (old.value, old.save_error));
            } else if old.dirty() || old.save_error.is_some() {
                self.inspector.held.insert(old.key, (old.value, old.save_error));
            }
        }
        self.inspector.timer = None;
        self.inspector.menu = None;
        let held = self.inspector.held.remove(if version.is_empty() { key } else { version });
        let (mut value, save_error) = held.unwrap_or_else(|| (base.clone(), None));
        if kind == "draft" && value["draft"]["model"].as_str().is_none_or(str::is_empty) {
            self.normalize_draft(&mut value, cx);
        }
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvas.node.name")));
        name.update(cx, |input, cx| input.set_value(string(&value["name"]).to_owned(), window, cx));
        let placeholder = match kind {
            "text" => "canvas.text.placeholder",
            "script" => "canvas.script.placeholder",
            _ => "canvas.composer.placeholder",
        };
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder(t(placeholder)));
        editor.update(cx, |state, cx| state.set_value(display_prompt(&value), window, cx));
        let audio_input = cx.new(|cx| TextareaState::new(window, cx));
        audio_input.update(cx, |state, cx| state.set_value(string(&value["draft"]["audio"][audio_key(&value)]).to_owned(), window, cx));
        cx.subscribe_in(&name, window, |this, input, event: &InputEvent, window, cx| {
            let Some(edit) = this.inspector.active.as_mut().filter(|edit| edit.name == *input) else { return };
            match event {
                InputEvent::Change => {
                    edit.value["name"] = json!(input.read(cx).value().to_string());
                    this.schedule_save(cx);
                }
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                InputEvent::Blur => this.schedule_save(cx),
                _ => {}
            }
        })
        .detach();
        for input in [&editor, &audio_input] {
            cx.subscribe_in(input, window, |this, input, event: &InputEvent, _, cx| {
                let Some(edit) = this.inspector.active.as_mut().filter(|edit| edit.editor == *input || edit.audio_input == *input) else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        if edit.audio_input == *input {
                            let key = audio_key(&edit.value);
                            edit.value["draft"]["audio"][key] = json!(input.read(cx).value().to_string());
                        } else if edit.value["draft"].is_null() {
                            edit.value["text"] = json!(input.read(cx).value().to_string());
                        } else {
                            edit.value["draft"]["prompt"] = prompt::parts(&input.read(cx).content());
                        }
                        this.schedule_save(cx);
                    }
                    InputEvent::PressEnter { secondary: true, .. } => this.generate_selected(cx),
                    InputEvent::Blur => this.schedule_save(cx),
                    _ => {}
                }
            })
            .detach();
        }
        self.inspector.active = Some(Edit {
            key: key.to_owned(),
            kind: kind.to_owned(),
            version: version.to_owned(),
            name,
            editor,
            audio_input,
            base,
            value,
            save_error,
            hidden: HashSet::new(),
            media: "both",
            dialogue: false,
        });
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.read_only || !self.inspector.active.as_ref().is_some_and(|e| e.dirty() && e.save_error.is_none()) {
            return;
        }
        self.inspector.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| this.flush_inspector(cx));
        }));
    }

    pub(super) fn copy_fields(&self, node: &Value) -> Value {
        self.inspector.active.as_ref().filter(|edit| edit.key == node["key"]).map(|edit| edit.value.clone()).unwrap_or_else(|| fields(node))
    }

    pub(super) fn unsaved_edits(&self) -> bool {
        self.inspector.active.as_ref().is_some_and(|edit| edit.save_error.is_some() || edit.dirty())
            || self.inspector.held.values().any(|(_, error)| error.is_some())
    }

    pub(super) fn flush_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector.timer = None;
        let Some(edit) = self.inspector.active.as_mut() else { return };
        if self.read_only || !edit.dirty() || edit.save_error.is_some() {
            return;
        }
        let patch = edit.patch();
        if edit.kind == "generation" {
            edit.base["name"] = edit.value["name"].clone();
        } else {
            edit.base = edit.value.clone();
        }
        let path = format!("/api/canvas/boards/{}/nodes", self.board);
        self.send(Method::PATCH, path, json!({"nodes":[patch],"layoutVersion":2}), cx);
    }

    pub(super) fn inspector_write_failed(&mut self, path: &str, body: &Value, concurrent: bool, cx: &mut Context<Self>) {
        if path != format!("/api/canvas/boards/{}/nodes", self.board) {
            return;
        }
        for item in array(&body["nodes"]) {
            if item["draft"].is_null() && item["text"].is_null() && item["name"].is_null() && item["script"].is_null() {
                continue;
            }
            let key = string(&item["key"]);
            let error = if concurrent { SaveError::Conflict } else { SaveError::Failed };
            if let Some(edit) = self.inspector.active.as_mut().filter(|edit| edit.key == key) {
                edit.save_error = Some(error);
                self.inspector.timer = None;
            } else if let Some(node) = self.nodes.iter().find(|node| node["key"] == key) {
                let mut local = fields(node);
                for key in ["name", "text", "draft", "inputs", "script"] {
                    if !item[key].is_null() {
                        local[key] = item[key].clone();
                    }
                }
                self.inspector.held.insert(key.to_owned(), (local, Some(error)));
            }
        }
        cx.notify();
    }

    pub(super) fn save_and_send(&mut self, method: Method, action: &str, body: Value, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if self.busy || !self.owner() || edit.save_error.is_some() {
            return;
        }
        let key = edit.key.clone();
        self.flush_inspector(cx);
        self.send(method, format!("/api/canvas/nodes/{key}/{action}"), body, cx);
    }

    pub(super) fn generate_selected(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.owner() || self.selected.len() != 1 || self.in_run(&self.selected[0]) {
            return;
        }
        let Some(node) = self.nodes.iter().find(|n| n["key"] == self.selected[0]) else { return };
        let Some(edit) =
            self.inspector.active.as_ref().filter(|edit| node["key"] == edit.key && edit.save_error.is_none() && node["kind"] == edit.kind)
        else {
            return;
        };
        if edit.kind == "script" {
            if string(&edit.value["text"]).trim().is_empty() && array(&node["inputs"]).is_empty() {
                return;
            }
            self.save_and_send(Method::POST, "breakdown", json!({"language":language().code(),"dialogue":edit.dialogue}), cx);
            return;
        }
        if !matches!(edit.kind.as_str(), "draft" | "generation")
            || node["bypass"] == true
            || running(node)
            || tool(node)
            || string(&node["generation"]["key"]) != edit.version
        {
            return;
        }
        if let Some(problem) = self.blocked(edit, cx) {
            toast::error(cx, problem);
            return;
        }
        let price = self.unit_price(edit, cx);
        let draft = &edit.value["draft"];
        if !self.realtime() && edit.kind == "draft" {
            let mut member = json!({"node":edit.key});
            if let Some(price) = price {
                member["maxUnitCredits"] = json!(price);
            }
            self.flush_inspector(cx);
            self.send(Method::POST, self.endpoint("runs"), json!({"members":[member]}), cx);
        } else if (!self.realtime() || edit.modified()) && draft["audio"].is_null() && draft["videoEdit"].is_null() {
            let body = params::version_payload(node, draft, price, &self.client_key);
            self.flush_inspector(cx);
            self.send(Method::POST, "/api/generations".to_owned(), body, cx);
        } else {
            let mut body = json!({});
            if let Some(price) = price {
                body["maxUnitCredits"] = json!(price);
            }
            if edit.modified() {
                body["draft"] = draft.clone();
            }
            self.save_and_send(Method::POST, "launch", body, cx);
        }
    }

    fn blocked(&self, edit: &Edit, cx: &App) -> Option<String> {
        self.blocked_draft(&edit.value, &[], cx).or_else(|| self.credit_issue(std::iter::once(&edit.value), cx))
    }

    fn blocked_draft(&self, value: &Value, members: &[String], cx: &App) -> Option<String> {
        let draft = &value["draft"];
        let inputs = array(&value["inputs"]);
        let audio = string(&draft["audio"]["operation"]);
        let video_edit = string(&draft["videoEdit"]["operation"]);
        if string(&draft["model"]).is_empty() || self.price_of(value, cx).is_none() {
            return Some(t("composer.references.unavailable"));
        }
        if matches!(video_edit, "motion" | "swap") && draft["videoEdit"]["authorized"] != true {
            return Some(t("canvas.videoEdit.needsConsent"));
        }
        if matches!(video_edit, "motion" | "swap") && !inputs.iter().any(|i| i["role"] == "ref") {
            return Some(t("canvas.videoEdit.needsPerson"));
        }
        if (!video_edit.is_empty() || audio == "dub") && !inputs.iter().any(|i| i["role"] == "video") {
            return Some(t("canvas.audio.needsVideo"));
        }
        if audio == "separate" && !inputs.iter().any(|i| i["role"] == "audio") {
            return Some(t("canvas.audio.needsAudio"));
        }
        if audio != "separate"
            && !matches!(video_edit, "swap" | "motion")
            && !inputs.iter().any(|i| i["role"] == "prompt")
            && !array(&draft["prompt"]).iter().any(|p| !string(p).trim().is_empty() || p.is_object())
        {
            return Some(t("canvas.run.blocked.prompt"));
        }
        if inputs.iter().any(|i| i["role"] == "end") && !inputs.iter().any(|i| matches!(string(&i["role"]), "ref" | "start")) {
            return Some(t("composer.frames.missingStart"));
        }
        if let Some(problem) = self.source_issue(inputs, members) {
            return Some(problem);
        }
        if audio.is_empty() && video_edit.is_empty() {
            return self.visual_issue(value, cx);
        }
        None
    }
}

pub(super) fn running(node: &Value) -> bool {
    array(&node["generation"]["outputs"]).iter().any(|o| matches!(string(&o["status"]), "pending" | "running" | "queued"))
}

pub(super) fn tool(node: &Value) -> bool {
    node["generation"]["erased"] == true || !string(&node["generation"]["refined"]).is_empty()
}
