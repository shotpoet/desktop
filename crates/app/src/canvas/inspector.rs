//! 单个节点的内容与生成参数，文本和草稿按编辑前的内容校验并保存

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputContent, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqwest::Method;
use serde_json::{Value, json};

use super::{AppStore, Canvas, layout::array};
use crate::i18n::{language, t, t_with};
use crate::theme::{Palette, ThemeExt as _, Typography as _};
use crate::ui::{
    button, field, icon,
    menu::{self, MenuView},
    popup::{Align, BoundsCell, Place, Side},
    toast,
};
use shotpoet_core::api::models::Model;

pub(super) mod cancel;
mod changes;
mod controls;
mod direct;
pub(super) mod enhance;
mod fixed;
mod hints;
mod history;
mod info;
mod inline;
mod launch;
pub(super) mod maker;
pub(super) mod mentions;
mod motion;
mod panel;
pub(super) mod params;
mod presets;
pub(super) mod prompt;
mod recovery;
mod rename;
mod run;
pub(super) mod script;
pub(super) mod sources;
mod stale;
pub(super) mod stills;
pub(super) mod wiring;
mod writing;
pub(super) use launch::{Bypass, Launch};
pub(super) use motion::Source as MotionSource;

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

#[derive(Default)]
pub(super) struct Inspector {
    active: Option<Edit>,
    inline: Option<EntityId>,
    pub(super) typed: bool,
    mentions: mentions::Picker,
    closed_target: Option<(std::ops::Range<usize>, std::time::Instant)>,
    presets: presets::State,
    pub(super) pending_reveal: Option<(bool, Task<()>)>,
    enhance: enhance::Enhancement,
    extras: HashMap<String, direct::Extra>,
    motion_new: Option<String>,
    motion: Option<motion::Studio>,
    motion_requests: HashMap<String, Entity<TextareaState>>,
    sheet: Option<script::Sheet>,
    batch: Option<script::batch::Batch>,
    progress: script::Progress,
    pub(super) focus_new: Option<String>,
    timer: Option<Task<()>>,
    retry: Option<Task<()>>,
    retry_limit: Option<(std::time::Instant, Duration)>,
    failures: u8,
    pub(super) menu: Option<(Bounds<Pixels>, Entity<MenuView>, Subscription)>,
    /// 当前菜单的位置，未指定时在按钮下方右对齐
    pub(in crate::canvas) menu_place: Option<Place>,
    make: writing::Make,
    /// 本次打开期间手写过的文本节点，内容为空时显示占位文字
    handwritten: HashSet<String>,
    held: Vec<Edit>,
    pub(super) pending_wire: Option<(EntityId, Vec<Value>, Value)>,
    authors: HashMap<String, Option<String>>,
    cancellable: HashSet<String>,
    cancelling: Option<String>,
    fork: Option<(EntityId, String, Value)>,
    audio: Option<Vec<Value>>,
    voices: Option<fixed::Voices>,
    video: Option<Vec<Value>>,
    ranges: fixed::Ranges,
    history: history::History,
    info: info::Info,
    catalog: fixed::Catalog,
    run: run::RunState,
    maker: maker::Maker,
}

#[derive(Clone, Copy, PartialEq)]
enum SaveError {
    Conflict,
    Failed,
    Rechecking,
    Retrying,
}

struct Edit {
    key: String,
    kind: String,
    version: String,
    name: Entity<InputState>,
    rename: Option<rename::Rename>,
    editor: Entity<TextareaState>,
    story_prefill: Option<String>,
    video_notes: bool,
    audio_input: Entity<TextareaState>,
    base: Value,
    value: Value,
    sent: Option<Value>,
    save_error: Option<SaveError>,
    retrying_text: bool,
    saving: usize,
    hints: hints::Hints,
    portrait: Option<String>,
    // 在代码成片面板中编辑
    motion: bool,
    writing: Option<writing::Writing>,
}

pub(super) fn fields(node: &Value) -> Value {
    let name = node["cut"]["name"].as_str().unwrap_or_else(|| string(&node["name"]));
    let mut value = json!({"name":name,"text":string(&node["text"]),"inputs":array(&node["inputs"])});
    if node["kind"] == "script" && node["script"].is_object() {
        value["script"] = node["script"].clone();
    }
    if node["kind"] == "generation" {
        value["kind"] = node["kind"].clone();
        value["draft"] = params::from_record(&node["generation"]);
    } else if node["kind"] == "draft" {
        value["draft"] = node["draft"].clone();
    }
    value
}

fn display_prompt(value: &Value) -> InputContent {
    let draft = &value["draft"];
    if draft.is_null() {
        return InputContent::new(string(&value["text"]).to_owned());
    }
    let content = prompt::content(&draft["prompt"]);
    if presets::available(draft) { presets::slots(content) } else { content }
}

fn audio_key(value: &Value) -> &'static str {
    if value["draft"]["audio"]["operation"] == "music" { "lyrics" } else { "style" }
}

fn version_key(node: &Value) -> &str {
    if node["kind"] == "generation" { string(&node["generation"]["key"]) } else { string(&node["output"]) }
}

// 退出分镜表后，画布历史也只回放本次编辑改动的行和字段
pub(super) fn restored_script(expected: &Value, target: &Value, current: &Value) -> Option<Value> {
    let mut restored = target.clone();
    (!changes::merge_script(&mut expected.clone(), &mut restored, current, false, true)).then_some(restored)
}

// 草稿的撤销和重做与保存使用同一套参数及素材引用校验
pub(super) fn restore_draft(patch: &mut Value, node: &Value, retried: bool, models: &[Model]) -> bool {
    if node["kind"] != "draft" {
        return false;
    }
    if node["draft"] == patch["expect"]["draft"] && array(&node["inputs"]) == array(&patch["expect"]["inputs"]) {
        return !retried;
    }
    let current = json!({"draft":node["draft"],"inputs":array(&node["inputs"])});
    let mut restored = json!({"draft":patch["draft"],"inputs":patch["inputs"]});
    if Edit::combine("draft", &mut patch["expect"].clone(), &mut restored, &current, false, models)
        || (restored["draft"] == current["draft"] && restored["inputs"] == current["inputs"])
    {
        return false;
    }
    patch["draft"] = restored["draft"].take();
    patch["inputs"] = restored["inputs"].take();
    patch["expect"] = current;
    true
}

pub(super) fn copied_draft(kind: &str, fields: &Value) -> (Value, Value) {
    let mut draft = fields["draft"].clone();
    if let Some(spec) = draft.get_mut("videoEdit").and_then(Value::as_object_mut) {
        spec.remove("authorized");
    }
    let mut inputs = fields["inputs"].clone();
    if kind == "generation"
        && let Some(items) = inputs.as_array_mut()
    {
        items.retain(|i| i["role"] != "prompt");
    }
    (draft, inputs)
}

impl Edit {
    fn dirty(&self) -> bool {
        self.value["name"] != self.base["name"]
            || self.value["text"] != self.base["text"]
            || self.value["script"] != self.base["script"]
            || (self.kind == "draft" && self.value != self.base)
    }

    fn modified(&self) -> bool {
        self.kind == "generation" && (self.value["draft"] != self.base["draft"] || self.value["inputs"] != self.base["inputs"])
    }

    fn patch(&self) -> Value {
        let mut patch = json!({"key":self.key});
        if self.kind == "draft" && (self.value["draft"] != self.base["draft"] || self.value["inputs"] != self.base["inputs"]) {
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
        if self.base["name"] != self.value["name"] {
            patch["name"] = self.value["name"].clone();
            patch["expectName"] = self.base["name"].clone();
        }
        patch
    }

    fn begin_save(&mut self) -> (EntityId, Value) {
        let patch = self.patch();
        if patch["text"].is_string() {
            self.story_prefill = None;
        }
        if self.kind == "generation" {
            self.base["name"] = self.value["name"].clone();
        } else {
            self.base.clone_from(&self.value);
        }
        self.saving += 1;
        (self.editor.entity_id(), patch)
    }
}

impl Canvas {
    pub(super) fn card_draft<'a>(&'a self, node: &'a Value) -> &'a Value {
        if node["kind"] == "draft"
            && let Some(edit) = self.inspector.active.iter().chain(&self.inspector.held).find(|edit| {
                edit.matches(node) && edit.save_error.is_none() && (edit.saving > 0 || edit.value["draft"] != edit.base["draft"])
            })
        {
            return &edit.value["draft"];
        }
        &node["draft"]
    }

    pub(super) fn editing_body(&self, node: &Value) -> bool {
        self.inspector
            .inline
            .is_some_and(|id| self.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == id && edit.matches(node)))
    }

    fn generation_author(&mut self, node: &Value, cx: &mut Context<Self>) -> Option<String> {
        if self.guest || self.store.read(cx).account.workspace.is_none() {
            return None;
        }
        let record = &node["generation"];
        let key = cancel::generation_key(record)?;
        if let Some(name) = self.inspector.authors.get(key) {
            return Some(name.clone().unwrap_or_else(|| "—".to_owned()));
        }
        if let Some(author) = cancel::member_name(record) {
            self.inspector.authors.insert(key.to_owned(), Some(author.clone()));
            return Some(author);
        }
        if self.owner() && running(node) {
            return Some("—".to_owned());
        }
        let key = key.to_owned();
        let client = self.client(cx);
        let epoch = self.access_epoch;
        self.inspector.authors.insert(key.clone(), None);
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let selected = this.update(cx, |this, _| {
                if epoch != this.access_epoch {
                    return false;
                }
                let selected = !this.guest
                    && !this.denied
                    && this.selected.len() == 1
                    && this.node(&this.selected[0]).is_some_and(|n| n["generation"]["key"] == key);
                if !selected {
                    this.inspector.authors.remove(&key);
                }
                selected
            });
            if !matches!(selected, Ok(true)) {
                return;
            }
            let path = format!("/api/generations/{key}");
            let result = shotpoet_core::spawn(async move { client.get::<Value>(&path).await }).await;
            if let Ok(Ok(reply)) = result
                && reply["generation"]["key"] == key
            {
                let _ = this.update(cx, |this, cx| {
                    if epoch != this.access_epoch || this.denied || this.client(cx).workspace_gone() {
                        return;
                    }
                    this.inspector.authors.insert(key, cancel::member_name(&reply["generation"]));
                    cx.notify();
                });
            }
        })
        .detach();
        Some("—".to_owned())
    }

    pub(super) fn default_draft(&self, kind: &str, cx: &App) -> Value {
        let store = self.store.read(cx);
        params::defaults(kind, &store.last_choice(kind), &store.acct.models)
    }

    /// 在节点内书写时输入框的占位文字，生成器自行绘制占位
    fn editor_hint(&self, kind: &str, notes: bool) -> String {
        match kind {
            "text" => t("canvas.text.placeholder"),
            "script" if self.owner() => String::new(),
            "script" if notes => t("canvas.script.notesPlaceholder"),
            "script" => t("canvas.script.placeholder"),
            _ => String::new(),
        }
    }

    pub(super) fn inspector_focused(&self, window: &Window, cx: &App) -> bool {
        self.inspector.menu.is_some()
            || self.inspector.voices.is_some()
            || self.inspector.active.as_ref().is_some_and(|edit| {
                edit.editor.read(cx).focus_handle(cx).is_focused(window)
                    || edit.writing.as_ref().is_some_and(|writing| writing.focused(window, cx))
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
        if edit.value["script"].is_object() {
            return self.open_script(window, cx);
        }
        let drafting = edit.kind == "script" && self.owner() && self.makes(&node);
        if !drafting && matches!(edit.kind.as_str(), "text" | "script") {
            return self.begin_inline(&node, window, cx);
        }
        if edit.kind == "asset" || tool(&node) || (edit.kind == "generation" && !self.owner()) {
            edit.name.update(cx, |s, cx| s.focus(window, cx));
        } else {
            edit.editor.update(cx, |s, cx| s.focus(window, cx));
        }
    }

    /// 把选中的节点绑定到编辑状态：草稿与参数、剪辑方案、音色与片段范围
    pub(super) fn bind_selected(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(super::layout::media(node), "audio" | "video") && !self.read_only {
            self.fetch_fixed_models(cx);
        }
        self.bind_editor(node, window, cx);
        self.bind_cut(node, window, cx);
        self.open_waiting_history(cx);
        self.reconcile_voices(cx);
        self.bind_video_ranges(cx);
        if self.inspector.audio.is_some()
            && self.inspector.catalog.pending.is_none()
            && let Some((id, sources, before)) = self.inspector.pending_wire.take()
            && let Some(edit) = self.inspector.active.as_ref().filter(|edit| edit.editor.entity_id() == id)
        {
            if edit.value["inputs"] == before {
                self.connect(&sources, string(&node["key"]), window, cx);
            } else {
                toast::error(cx, t("canvas.history.changed"));
            }
        }
        if self.inspector.focus_new.as_ref().is_some_and(|id| node["key"] == *id) {
            self.inspector.focus_new = None;
            self.focus_inspector(window, cx);
        }
    }

    fn bind_editor(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(super::layout::media(node), "image" | "video") {
            self.load_enhancement(cx);
        }
        let key = string(&node["key"]);
        let kind = string(&node["kind"]);
        let version = version_key(node);
        let base = fields(node);
        let switched = self.inspector.active.as_ref().is_none_or(|e| !e.matches(node));
        if switched {
            self.inspector.typed = false;
            self.inspector.ranges.retry();
            self.inspector.inline = None;
            self.inspector.mentions = mentions::Picker::default();
            if let Some(edit) = &mut self.inspector.active {
                edit.capture_text(cx);
            }
            if let Some(old) = self.inspector.active.take().filter(Edit::keep) {
                self.inspector.held.push(old);
            }
            self.inspector.timer = None;
            self.inspector.menu = None;
            self.inspector.voices = None;
            if let Some(index) = self.inspector.held.iter().position(|e| e.matches(node)) {
                self.inspector.active = Some(self.inspector.held.swap_remove(index));
            }
        }
        self.check_portrait();
        let normal = self
            .inspector
            .active
            .as_ref()
            .filter(|edit| {
                kind == "draft"
                    && !self.read_only
                    && !self.failed
                    && !self.loading
                    && edit.base == base
                    && edit.saving == 0
                    && edit.save_error.is_none()
                    && string(&edit.value["draft"]["model"]).is_empty()
                    && !edit.composing(cx)
            })
            .and_then(|edit| {
                let mut value = edit.value.clone();
                self.normalize_draft(&mut value, cx);
                (!string(&value["draft"]["model"]).is_empty()).then_some(value)
            });
        let video_notes = self.script_video(node);
        let hint = self.editor_hint("script", video_notes);
        if let Some(edit) = self.inspector.active.as_mut() {
            if video_notes != edit.video_notes {
                edit.video_notes = video_notes;
                edit.editor.update(cx, |s, cx| s.set_placeholder(hint, window, cx));
            }
            if edit.version.is_empty() && !version.is_empty() {
                edit.version = version.to_owned();
            }
            let initialized = normal.is_some();
            if let Some(normal) = normal {
                edit.value = normal;
            }
            if edit.saving > 0
                || self.loading
                || self.failed
                || edit.composing(cx)
                || self.inspector.sheet.as_ref().is_some_and(|s| s.composing(cx))
            {
                return;
            }
            let changed = edit.base != base || edit.save_error == Some(SaveError::Conflict);
            if changed {
                let before = edit.value["draft"]["prompt"].clone();
                edit.reconcile(&base, false, self.inspector.sheet.as_mut(), &self.store, window, cx);
                if edit.value["draft"]["prompt"] != before
                    && let Some(extra) = self.inspector.extras.get_mut(&edit.key)
                {
                    extra.enhancement = None;
                }
            }
            if edit.save_error.is_some() {
                self.inspector.timer = None;
            } else if (switched || changed || initialized) && edit.dirty() && self.inspector.timer.is_none() && !self.read_only {
                self.schedule_save(cx);
            } else if kind == "script" && (switched || changed) {
                self.prefill_story(node, window, cx);
            }
            return;
        }
        let mut value = base.clone();
        if kind == "draft" && value["draft"]["model"].as_str().is_none_or(str::is_empty) {
            self.normalize_draft(&mut value, cx);
        }
        let is_cut = node["cut"].is_object();
        let limit = if is_cut { 80 } else { 40 };
        let name = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("canvas.node.name")).validate(move |text, _| text.chars().count() <= limit)
        });
        name.update(cx, |input, cx| input.set_value(string(&value["name"]).to_owned(), window, cx));
        let hint = self.editor_hint(kind, video_notes);
        let editor = cx.new(|cx| TextareaState::new(window, cx).placeholder(hint));
        editor.update(cx, |state, cx| state.set_value(display_prompt(&value), window, cx));
        if matches!(kind, "draft" | "generation") {
            self.watch_presets(&editor, window, cx);
        }
        let audio_input = cx.new(|cx| TextareaState::new(window, cx));
        audio_input.update(cx, |state, cx| state.set_value(string(&value["draft"]["audio"][audio_key(&value)]).to_owned(), window, cx));
        cx.subscribe_in(&name, window, move |this, input, event: &InputEvent, window, cx| {
            let Some(edit) = this.inspector.active.as_mut().filter(|edit| edit.name == *input) else { return };
            if let Some(rename) = &edit.rename {
                match event {
                    InputEvent::Change => edit.value["name"] = json!(rename.value(&input.read(cx).value())),
                    InputEvent::PressEnter { .. } if !input.read(cx).is_composing() => this.leave_node_name(false, window, cx),
                    InputEvent::Blur => this.finish_node_name(false, window, cx),
                    _ => {}
                }
                return;
            }
            match event {
                InputEvent::Change => {
                    let text = input.read(cx).value();
                    let name = rename::normalized(&text);
                    edit.value["name"] = if is_cut && name.is_empty() { edit.base["name"].clone() } else { json!(name) };
                    this.schedule_save(cx);
                }
                InputEvent::PressEnter { .. } => this.focus.focus(window, cx),
                InputEvent::Blur => {
                    let text = input.read(cx).value();
                    let name = rename::normalized(&text);
                    let name = if is_cut && name.is_empty() { string(&edit.base["name"]) } else { name };
                    if text.as_ref() != name && !input.read(cx).is_composing() {
                        input.update(cx, |state, cx| state.set_value(name.to_owned(), window, cx));
                    }
                    this.schedule_save(cx);
                }
                _ => {}
            }
        })
        .detach();
        for input in [&editor, &audio_input] {
            cx.subscribe_in(input, window, |this, input, event: &InputEvent, window, cx| {
                let inline = this.inspector.inline == Some(input.entity_id());
                if inline && matches!(event, InputEvent::Blur) {
                    if !input.read(cx).focus_handle(cx).is_focused(window) {
                        this.finish_inline(window, cx);
                    }
                    return;
                }
                let Some(edit) = this.inspector.active.as_mut().filter(|edit| edit.editor == *input || edit.audio_input == *input) else {
                    return;
                };
                match event {
                    InputEvent::Change => {
                        if !inline {
                            this.inspector.typed = true;
                        }
                        if edit.audio_input == *input {
                            let key = audio_key(&edit.value);
                            edit.value["draft"]["audio"][key] = json!(input.read(cx).value().to_string());
                        } else if edit.value["draft"].is_null() {
                            edit.capture_text(cx);
                        } else {
                            edit.value["draft"]["prompt"] = prompt::parts(&input.read(cx).content());
                            this.forget_enhancement();
                            this.sync_hints(cx);
                            this.update_prompt_picker(window, cx);
                        }
                        this.schedule_save(cx);
                    }
                    InputEvent::PressEnter { secondary: true, .. } if !inline && edit.kind == "script" && !edit.composing(cx) => {
                        this.generate_selected(cx)
                    }
                    InputEvent::Blur => {
                        if edit.editor == *input
                            && this.inspector.mentions.replace.is_none()
                            && !input.read(cx).focus_handle(cx).is_focused(window)
                        {
                            this.inspector.mentions = mentions::Picker::default();
                        }
                        this.schedule_save(cx);
                    }
                    _ => {}
                }
            })
            .detach();
        }
        let hints = hints::Hints::of(&value["draft"]["prompt"]);
        self.inspector.active = Some(Edit {
            key: key.to_owned(),
            kind: kind.to_owned(),
            version: version.to_owned(),
            name,
            rename: None,
            editor,
            story_prefill: None,
            video_notes,
            audio_input,
            base,
            value,
            sent: None,
            save_error: None,
            retrying_text: false,
            saving: 0,
            hints,
            portrait: None,
            motion: false,
            writing: None,
        });
        if kind == "script" {
            self.prefill_story(node, window, cx);
        }
    }

    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.read_only
            || self.inspector.inline.is_some()
            || !self.inspector.active.as_ref().is_some_and(|e| e.dirty() && e.save_error.is_none())
        {
            return;
        }
        let pause = if self.inspector.sheet.is_some() { 800 } else { 500 };
        self.inspector.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(pause)).await;
            let _ = this.update(cx, |this, cx| this.flush_inspector(cx));
        }));
    }

    pub(super) fn copy_fields(&self, node: &Value) -> Value {
        self.inspector
            .active
            .iter()
            .chain(&self.inspector.held)
            .find(|edit| edit.matches(node) && edit.keep())
            .map(|edit| edit.value.clone())
            .unwrap_or_else(|| fields(node))
    }

    pub(super) fn unsaved_edits(&self) -> bool {
        self.inspector.active.iter().chain(&self.inspector.held).any(|edit| edit.save_error.is_some() || edit.dirty() || edit.modified())
    }

    pub(super) fn collect_guest_edits(&self, notes: &mut super::guest::Notes, cx: &App) {
        // 输入法组合期间尚未触发 `InputEvent::Change`，原文只保留在本机
        if let Some(text) = self.inspector.sheet.as_ref().and_then(|sheet| sheet.composing_text(cx)) {
            notes.add("canvasGuest.script", &text);
        }
        for edit in self.inspector.active.iter().chain(&self.inspector.held) {
            if edit.name.read(cx).is_composing() {
                notes.add("canvasGuest.name", &edit.name.read(cx).value());
            }
            if edit.editor.read(cx).is_composing() {
                let label = if edit.value["draft"].is_null() { "canvasGuest.text" } else { "canvasGuest.prompt" };
                notes.add(label, &edit.editor.read(cx).value());
            }
            if edit.audio_input.read(cx).is_composing() {
                notes.add("canvasGuest.audio", &edit.audio_input.read(cx).value());
            }
            if !edit.keep() {
                continue;
            }
            // 权限变更时，分别核对最后收到的内容和已提交但尚未确认的内容
            notes.node(&edit.base, &edit.value);
            if edit.saving > 0
                && let Some(node) = self.node(&edit.key).filter(|node| edit.matches(node))
            {
                notes.node(&fields(node), &edit.value);
            }
            if let Some(sent) = &edit.sent {
                notes.node(&edit.submitted(sent), &edit.value);
            }
        }
    }

    pub(super) fn flush_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector.timer = None;
        if self.close_guard.confirming(cx) {
            return;
        }
        let Some(edit) = self.inspector.active.as_mut() else { return };
        edit.capture_text(cx);
        if edit.kind == "draft" {
            params::fixed_fields(&mut edit.value["draft"]);
        }
        if self.read_only
            || edit.rename.is_some()
            || !edit.dirty()
            || edit.too_long()
            || edit.broken()
            || edit.save_error.is_some()
            || edit.composing(cx)
            || self.inspector.sheet.as_ref().is_some_and(|s| s.composing(cx))
            || !self.nodes.iter().any(|node| edit.matches(node))
        {
            return;
        }
        let (id, patch) = edit.begin_save();
        self.send_edit(id, patch, cx);
    }

    pub(super) fn save_and_send(&mut self, method: Method, action: &str, body: Value, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if self.busy || self.working(&edit.key) || !self.owner() || edit.save_error.is_some() || edit.too_long() {
            return;
        }
        let path = format!("/api/canvas/nodes/{}/{action}", edit.key);
        if method == Method::POST && action != "version" {
            let review = Launch::capture(self, [edit.key.as_str()]);
            self.flush_inspector(cx);
            self.send_launch(path, body, review, None, cx);
        } else {
            self.flush_inspector(cx);
            self.send(method, path, body, cx);
        }
    }

    pub(super) fn generate_selected(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.owner() || self.selected.len() != 1 || self.in_run(&self.selected[0]) {
            return;
        }
        self.check_portrait();
        let Some(node) = self.node(&self.selected[0]) else { return };
        let Some(edit) = self.inspector.active.as_ref().filter(|edit| edit.matches(node) && edit.save_error.is_none()) else {
            return;
        };
        if edit.kind == "script" {
            if self.story_blocked(node, edit, cx) {
                return;
            }
            let video = self.script_video(node);
            let edit = self.inspector.active.as_mut().unwrap();
            edit.story_prefill = None;
            edit.capture_text(cx);
            if video {
                return self.prepare_watch(cx);
            }
            self.save_and_send(Method::POST, "breakdown", json!({"language":language().code(),"dialogue":false}), cx);
            return;
        }
        if !matches!(edit.kind.as_str(), "draft" | "generation") || node["bypass"] == true || running(node) || tool(node) {
            return;
        }
        let value = self.sending_fields(edit, cx);
        if let Some(problem) = self.blocked(&value, cx) {
            toast::error(cx, problem);
            return;
        }
        let price = self.price_of(&value, cx);
        let draft = &edit.value["draft"];
        let visual = draft["audio"].is_null() && draft["videoEdit"].is_null();
        let direct = self.sends_directly(edit, &value, cx);
        let launched = edit.key.clone();
        if !direct && !self.realtime() && edit.kind == "draft" {
            let mut member = json!({"node":edit.key});
            if let Some(price) = price {
                member["maxUnitCredits"] = json!(price);
            }
            let review = Launch::capture(self, [edit.key.as_str()]);
            self.flush_inspector(cx);
            self.send_launch(self.endpoint("runs"), json!({"members":[member]}), review, None, cx);
        } else if direct || (edit.kind == "generation" && (edit.modified() || (!self.realtime() && visual))) {
            let (path, body) = if visual {
                let Some(body) = self.generation_payload(node, edit, &value, price, cx) else {
                    toast::error(cx, t("canvas.run.blocked.source"));
                    return;
                };
                ("/api/generations".to_owned(), body)
            } else {
                let mut body = json!({"draft":draft});
                if let Some(price) = price {
                    body["maxUnitCredits"] = json!(price);
                }
                (format!("/api/canvas/nodes/{}/launch", edit.key), body)
            };
            let submission =
                (edit.kind == "generation").then(|| super::sync::Completion::Version(edit.editor.entity_id(), edit.value.clone()));
            let stills = if visual { self.stills(&value["inputs"], cx) } else { vec![] };
            let review = Launch::capture(self, [edit.key.as_str()]);
            self.flush_inspector(cx);
            self.send_generation(path, body, stills, review, submission, cx);
        } else {
            let mut body = json!({});
            if let Some(price) = price {
                body["maxUnitCredits"] = json!(price);
            }
            self.save_and_send(Method::POST, "launch", body, cx);
        }
        self.launched(&launched, cx);
    }

    fn blocked(&self, value: &Value, cx: &App) -> Option<String> {
        self.store
            .read(cx)
            .generation_notice()
            .or_else(|| self.blocked_draft(value, &[], cx))
            .or_else(|| self.reading_length(value, cx).map(|_| t("canvas.run.reading")))
            .or_else(|| self.credit_issue(std::iter::once(value), cx))
    }

    fn blocked_draft(&self, value: &Value, members: &[String], cx: &App) -> Option<String> {
        let draft = &value["draft"];
        let inputs = array(&value["inputs"]);
        let video_edit = string(&draft["videoEdit"]["operation"]);
        if draft["audio"].is_object() && fixed::oversized(&draft["audio"]) {
            return Some(t("canvasFixed.tooLong"));
        }
        if string(&draft["model"]).is_empty() || self.price_of(value, cx).is_none() {
            if draft["audio"].is_object() || draft["videoEdit"].is_object() {
                let loading = if draft["audio"].is_object() { self.inspector.audio.is_none() } else { self.inspector.video.is_none() };
                return Some(t(if loading && self.inspector.catalog.pending.is_some() {
                    "canvasFixed.loading"
                } else {
                    "errors.generation.modelUnavailable"
                }));
            }
            return Some(t("composer.references.unavailable"));
        }
        if !video_edit.is_empty()
            && let Some(issue) = self.video_edit_issue(value, members)
        {
            return Some(issue);
        }
        if matches!(video_edit, "motion" | "swap") && draft["videoEdit"]["authorized"] != true {
            return Some(t("canvas.videoEdit.needsConsent"));
        }
        if matches!(video_edit, "motion" | "swap") && !inputs.iter().any(|i| i["role"] == "ref") {
            return Some(t("canvas.videoEdit.needsPerson"));
        }
        if draft["audio"].is_object() {
            return self.source_issue(inputs, members).or_else(|| self.audio_issue(value, members));
        }
        if !video_edit.is_empty() && !inputs.iter().any(|i| i["role"] == "video") {
            return Some(t("canvas.audio.needsVideo"));
        }
        if video_edit == "erase" {
            let points = array(&draft["videoEdit"]["points"]);
            if (points.is_empty() && self.prompt_text(value).is_empty())
                || (!points.is_empty() && points.iter().all(|point| point["keep"] == true))
            {
                return Some(t("canvas.videoEdit.needsObject"));
            }
        } else if self.video_prompt_enabled(draft)
            && !matches!(video_edit, "swap" | "motion")
            && !inputs.iter().any(|i| i["role"] == "prompt")
            && array(&draft["prompt"]).iter().all(|p| string(p).trim().is_empty())
        {
            return Some(t("canvas.run.blocked.prompt"));
        }
        if inputs.iter().any(|i| i["role"] == "end") && !inputs.iter().any(|i| matches!(string(&i["role"]), "ref" | "start")) {
            return Some(t("composer.frames.missingStart"));
        }
        if let Some(problem) = self.source_issue(inputs, members) {
            return Some(problem);
        }
        if video_edit.is_empty() {
            return self
                .visual_issue(value, cx)
                .or_else(|| (self.reading_length(value, cx) == Some(false)).then(|| t("canvas.audio.unknownLength")));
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
