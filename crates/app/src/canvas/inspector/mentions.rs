//! 图像和视频提示词的引用菜单。输入框、版本或选区变化后取消原位置的插入

use super::*;
use crate::store::SessionExpired;
use shotpoet_core::api::Error;
use std::sync::Arc;

mod catalog;
mod replace;
mod view;

const PAGE: usize = 4;

#[derive(Default)]
pub(super) struct Picker {
    open: bool,
    dismissed: Option<usize>,
    attempt: Arc<()>,
    active: usize,
    page: usize,
    kind: &'static str,
    catalog: catalog::Catalog,
    loading: Option<Task<()>>,
    checking: Option<Task<()>>,
    shortcuts: Option<Subscription>,
    pub(super) replace: Option<replace::Target>,
}

#[derive(Clone, PartialEq)]
struct Choice {
    id: String,
    label: String,
    name: String,
    file: String,
    entry: Value,
    cover: Option<String>,
}

#[derive(Clone)]
pub(in crate::canvas) struct Pending {
    editor: EntityId,
    attempt: Arc<()>,
    state: Value,
    range: std::ops::Range<usize>,
    project: Option<String>,
    item: Choice,
}

impl Pending {
    pub(in crate::canvas) fn existing_input(&self, canvas: &Canvas) -> Option<&Value> {
        array(&self.state["inputs"]).iter().find(|link| canvas.input_source(link).is_some_and(|(_, output)| output["id"] == self.item.file))
    }

    fn valid(&self, canvas: &Canvas, cx: &App) -> bool {
        let Some(edit) = &canvas.inspector.active else { return false };
        canvas.inspector.mentions.open
            && Arc::ptr_eq(&self.attempt, &canvas.inspector.mentions.attempt)
            && self.editor == edit.editor.entity_id()
            && self.state == edit.value
            && canvas.prompt_query(cx).is_some_and(|(range, _)| range == self.range)
            && (self.item.id.starts_with("node:") || canvas.can_import(cx))
            && (!self.item.id.starts_with("asset:") || (self.project.is_some() && self.project == canvas.mention_project(cx)))
    }
}

impl Canvas {
    fn mention_project(&self, cx: &App) -> Option<String> {
        self.title.linked.as_ref().filter(|_| self.agent_enabled(cx)).map(|project| project.key.clone())
    }

    fn prompt_query(&self, cx: &App) -> Option<(std::ops::Range<usize>, String)> {
        let edit = self.inspector.active.as_ref()?;
        let node = self.node(&edit.key)?;
        if self.closing
            || self.denied
            || self.client(cx).workspace_gone()
            || self.panel.is_some()
            || self.inspector.menu.is_some()
            || self.selected != [edit.key.as_str()]
            || !edit.matches(node)
            || !self.accepts_inputs(node)
            || !matches!(edit.value["draft"]["kind"].as_str(), Some("image" | "video"))
            || edit.save_error.is_some()
            || edit.rename.is_some()
            || edit.value["draft"]["audio"].is_object()
            || edit.value["draft"]["videoEdit"].is_object()
            || params::counts(&edit.value["inputs"]).end_frame
            || edit.composing(cx)
            || self.enhancing(edit.editor.entity_id())
        {
            return None;
        }
        let editor = edit.editor.read(cx);
        if let Some(target) = &self.inspector.mentions.replace {
            editor.tokens().iter().find(|span| span.range() == target.range && *span.token() == prompt::as_token(&target.part))?;
            target.input(array(&edit.value["inputs"]))?;
            return Some((target.range.clone(), target.search.read(cx).value().trim().to_lowercase()));
        }
        let text = editor.value();
        let before = text.get(..editor.cursor())?;
        let (at, symbol) = before.rmatch_indices(['@', '＠']).next()?;
        let query = &before[at + symbol.len()..];
        if !editor.selected_range().is_empty()
            || query.chars().count() > 40
            || query.contains(char::is_whitespace)
            || before[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
            || editor.tokens().iter().any(|span| span.range().contains(&at))
        {
            return None;
        }
        Some((at..editor.cursor(), query.to_lowercase()))
    }

    pub(super) fn prompt_picker_active(&self, cx: &App) -> bool {
        self.preset_picker_active(cx) || (self.inspector.mentions.open && self.prompt_query(cx).is_some())
    }

    pub(super) fn update_prompt_picker(&mut self, window: &Window, cx: &mut Context<Self>) {
        // 正文有变化时结束替换
        if self.inspector.mentions.replace.is_some() {
            self.inspector.mentions = Picker::default();
        }
        let focused = self.inspector.active.as_ref().is_some_and(|edit| edit.editor.read(cx).focus_handle(cx).is_focused(window));
        let Some((range, _)) = self.prompt_query(cx).filter(|_| focused) else {
            self.inspector.mentions = Picker::default();
            return;
        };
        let picker = &mut self.inspector.mentions;
        if picker.dismissed == Some(range.start) {
            return;
        }
        picker.dismissed = None;
        picker.attempt = Arc::default();
        picker.page = 0;
        picker.active = 0;
        picker.checking = None;
        if !picker.open {
            self.open_prompt_picker(window, cx);
        }
        self.load_prompt_images(cx);
    }

    fn open_prompt_picker(&mut self, window: &Window, cx: &mut Context<Self>) {
        let picker = &mut self.inspector.mentions;
        picker.open = true;
        let this = cx.weak_entity();
        let handle = window.window_handle();
        picker.shortcuts = Some(cx.intercept_keystrokes(move |event, window, app| {
            let key = &event.keystroke;
            if window.window_handle() != handle
                || key.modifiers != Modifiers::default()
                || !matches!(key.key.as_str(), "enter" | "tab" | "escape" | "up" | "down")
            {
                return;
            }
            if this.update(app, |this, cx| this.prompt_key(&key.key, window, cx)).unwrap_or(false) {
                app.stop_propagation();
            }
        }));
        self.load_prompt_catalog(cx);
    }

    fn load_prompt_catalog(&mut self, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.inspector.mentions.loading.is_some() {
            return;
        }
        let client = self.client(cx);
        let project = self.mention_project(cx);
        let path = self.endpoint("assets");
        let epoch = self.access_epoch;
        self.inspector.mentions.loading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { catalog::load(&client, project, path).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.inspector.mentions.loading = None;
                if this.access_epoch != epoch || !this.can_import(cx) {
                    return;
                }
                match result {
                    Ok(Ok(catalog)) => this.inspector.mentions.catalog = catalog,
                    Ok(Err(Error::Unauthorized)) => {
                        this.inspector.mentions = Picker::default();
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    _ => this.inspector.mentions.catalog = catalog::Catalog { failed: true, ..Default::default() },
                }
                this.load_prompt_images(cx);
                cx.notify();
            });
        }));
    }

    pub(in crate::canvas) fn load_prompt_images(&self, cx: &mut Context<Self>) {
        if !self.inspector.mentions.open {
            return;
        }
        let Some((_, query)) = self.prompt_query(cx) else { return };
        let paths = self.prompt_choices(&query, cx).into_iter().take(PAGE).filter_map(|item| item.cover).collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
    }

    fn choose_prompt_item(&mut self, item: &Choice, window: &mut Window, cx: &mut Context<Self>) {
        if !self.inspector.mentions.open || self.inspector.mentions.checking.is_some() || self.busy || self.fetching {
            return;
        }
        let Some((range, query)) = self.prompt_query(cx) else { return };
        if !self.prompt_choices(&query, cx).contains(item) {
            return toast::error(cx, t("canvas.history.changed"));
        }
        let Some(edit) = &self.inspector.active else { return };
        let pending = Pending {
            editor: edit.editor.entity_id(),
            attempt: self.inspector.mentions.attempt.clone(),
            state: edit.value.clone(),
            range,
            project: self.mention_project(cx),
            item: item.clone(),
        };
        if item.id.starts_with("node:") {
            return self.finish_prompt_link(pending, &item.entry, window, cx);
        }
        if !self.can_import(cx) {
            return;
        }
        let key = edit.key.clone();
        if item.id.starts_with("file:") {
            self.import_prompt_item(&key, &item.entry, pending, cx);
            return;
        }

        // 放置前重新核对关联关系和所选版本，不采用队友刚替换的同名素材
        let path = if item.id.starts_with("asset:") { self.endpoint("assets") } else { "/api/characters".to_owned() };
        let client = self.client(cx);
        let epoch = self.access_epoch;
        self.inspector.mentions.checking = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.get::<Value>(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.inspector.mentions.checking = None;
                cx.notify();
                if epoch != this.access_epoch || !pending.valid(this, cx) || this.busy || this.fetching {
                    return;
                }
                match result {
                    Ok(Ok(data)) if catalog::current(&data, pending.project.as_deref(), &pending.item) => {
                        let entry = pending.item.entry.clone();
                        this.import_prompt_item(&key, &entry, pending, cx);
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    result => {
                        let issue = if matches!(result, Ok(Ok(_))) { "canvas.history.changed" } else { "canvasAgent.composer.loadFailed" };
                        toast::error(cx, t(issue));
                        this.load_prompt_catalog(cx);
                    }
                }
            });
        }));
        cx.notify();
    }

    pub(in crate::canvas) fn finish_prompt_link(&mut self, pending: Pending, link: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if !pending.valid(self, cx) || self.input_source(link).is_none_or(|(_, output)| output["id"] != pending.item.file) {
            return toast::error(cx, t("canvas.wire.detached"));
        }
        if self.inspector.mentions.replace.is_some() {
            return self.replace_reference(link, &pending.item.name, window, cx);
        }
        let Some(edit) = &self.inspector.active else { return };
        let mut value = edit.value.clone();
        let part = match self.prompt_reference(&mut value, link, &pending.item.entry, &pending.item.name, cx) {
            Ok(part) => part,
            Err(error) => return toast::error(cx, error),
        };
        let editor = edit.editor.clone();
        let content = editor.update(cx, |state, cx| {
            state.replace_range_with_token(pending.range, prompt::as_token(&part), window, cx).ok()?;
            state.focus(window, cx);
            Some(prompt::parts(&state.content()))
        });
        let Some(content) = content else { return toast::error(cx, t("canvas.history.changed")) };
        value["draft"]["prompt"] = content;
        self.inspector.mentions = Picker::default();
        self.set_parameters(value, false, false, window, cx);
        self.flush_inspector(cx);
    }

    pub(super) fn prompt_reference(&self, value: &mut Value, link: &Value, entry: &Value, name: &str, cx: &App) -> Result<Value, String> {
        let edit = self.inspector.active.as_ref().ok_or_else(|| t("canvas.history.changed"))?;
        if self.creates_cycle(string(&link["node"]), &edit.key) {
            return Err(t("canvas.wire.loop"));
        }
        let video = entry["media"] == "video"
            || (entry["role"] == "video" && self.node(string(&link["node"])).is_some_and(|source| source["kind"] == "asset"));
        let same =
            |other: &Value| other["node"] == link["node"] && other["index"].as_u64().unwrap_or(0) == link["index"].as_u64().unwrap_or(0);
        if !array(&value["inputs"]).iter().any(same) {
            // 视频按首图生成时，第一张参考图占用首帧，后加的图片不改变原有编号
            if value["draft"]["kind"] == "video"
                && value["draft"]["subjects"] != true
                && !video
                && entry["role"] != "audio"
                && entry["media"] != "audio"
                && !array(&value["inputs"]).iter().any(|input| input["role"] == "start")
                && let Some(first) = value["inputs"].as_array_mut().and_then(|items| items.iter_mut().find(|input| input["role"] == "ref"))
            {
                first["role"] = json!("start");
            }
            self.append_source(value, link.clone(), edit.kind == "draft", video, cx)?;
        }
        let inputs = array(&value["inputs"]);
        let index = inputs.iter().position(same).ok_or_else(|| t("canvas.wire.refused"))?;
        if let Some(issue) = self.source_issue(std::slice::from_ref(&inputs[index]), &[]) {
            return Err(issue);
        }
        prompt::mention(inputs, index, name).ok_or_else(|| t("canvas.wire.refused"))
    }
}
