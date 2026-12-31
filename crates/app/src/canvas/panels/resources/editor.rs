//! 角色表单保留原造型标识、缺失文件与加载时的修改时间

use super::*;
use gpui_kit::component::input::{Input, Textarea, TextareaState};
use shotpoet_core::api::library::UploadFile;

mod form;
mod voices;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Pick {
    Look,
    Sample,
}

#[derive(Clone, Copy, PartialEq)]
enum Choices {
    Models,
    Voices,
}

struct Look {
    key: String,
    name: Entity<InputState>,
    file: Option<Item>,
}

pub(super) struct Editor {
    pub key: String,
    pub version: Value,
    pub name: Entity<InputState>,
    pub picking: Option<Pick>,
    pub conflict: bool,
    pub origin: Option<media::Asset>,
    original: Value,
    description: Entity<TextareaState>,
    looks: Vec<Look>,
    sample: Option<Item>,
    old_sample: String,
    voice: Value,
    style: Entity<TextareaState>,
    choices: Option<Choices>,
    voice_search: Option<voices::Search>,
    previous_search: String,
    previous_source: Source,
    scroll: ScrollHandle,
}

fn field(initial: &str, label: &str, max: usize, window: &mut Window, cx: &mut Context<Canvas>) -> Entity<InputState> {
    let input = cx.new(|cx| {
        InputState::new(window, cx)
            .default_value(initial.to_owned())
            .placeholder(t(label))
            .validate(move |text, _| text.chars().count() <= max)
    });
    cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()).detach();
    input
}

fn area(initial: &str, label: &str, window: &mut Window, cx: &mut Context<Canvas>) -> Entity<TextareaState> {
    let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 5).default_value(initial.to_owned()).placeholder(t(label)));
    cx.subscribe(&input, |_, _, _: &InputEvent, cx| cx.notify()).detach();
    input
}

impl Editor {
    pub(super) fn new(role: Option<&Value>, window: &mut Window, cx: &mut Context<Canvas>) -> Self {
        let role = role.unwrap_or(&Value::Null);
        let looks = array(&role["looks"])
            .iter()
            .map(|look| Look {
                key: key(look).to_owned(),
                name: field(text(&look["name"]), "canvasLibrary.lookName", 40, window, cx),
                file: Item::from_character(&look["media"], text(&look["name"]).to_owned()),
            })
            .collect();
        let sample = Item::from_character(&role["sample"], t("canvasLibrary.sample"));
        let mut edit = Self {
            key: key(role).to_owned(),
            version: role["updatedAt"].clone(),
            name: field(text(&role["name"]), "canvasLibrary.name", 80, window, cx),
            description: area(text(&role["description"]), "canvasLibrary.descriptionPlaceholder", window, cx),
            original: Value::Null,
            looks,
            voice: role["voice"].clone(),
            style: area(text(&role["voice"]["spec"]["style"]), "canvasLibrary.stylePlaceholder", window, cx),
            old_sample: sample.as_ref().map(|file| file.id().to_owned()).unwrap_or_default(),
            sample,
            picking: None,
            conflict: false,
            origin: None,
            choices: None,
            voice_search: None,
            previous_search: String::new(),
            previous_source: Source::default(),
            scroll: ScrollHandle::new(),
        };
        edit.original = edit.body(cx);
        if !edit.existing() {
            edit.name.update(cx, |s, cx| s.focus(window, cx));
        }
        edit
    }

    pub(super) fn existing(&self) -> bool {
        !self.key.is_empty()
    }

    pub(super) fn with_picture(picture: look::Picture, window: &mut Window, cx: &mut Context<Canvas>) -> Self {
        let mut edit = Self::new(None, window, cx);
        edit.name.update(cx, |name, cx| name.set_value(picture.name, window, cx));
        edit.origin = Some(picture.origin);
        edit.looks.push(Look { key: String::new(), name: field("", "canvasLibrary.lookName", 40, window, cx), file: Some(picture.item) });
        edit
    }

    pub(super) fn set_conflict(&mut self, conflict: bool) {
        if conflict && !self.conflict {
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        self.conflict = conflict;
    }

    pub(super) fn dirty(&self, cx: &App) -> bool {
        self.original != self.body(cx)
    }

    pub(super) fn collect_text(&self, notes: &mut guest::Notes, cx: &App) {
        notes.add("canvasLibrary.name", &self.name.read(cx).value());
        notes.add("canvasLibrary.description", &self.description.read(cx).value());
        notes.add("canvasLibrary.stylePlaceholder", &self.style.read(cx).value());
    }

    pub(super) fn valid(&self, cx: &App) -> bool {
        !self.conflict
            && !self.name.read(cx).value().trim().is_empty()
            && self.description.read(cx).value().chars().count() <= 2000
            && self.style.read(cx).value().chars().count() <= 500
    }

    pub(super) fn body(&self, cx: &App) -> Value {
        let mut voice = self.voice.clone();
        if voice.is_object() {
            let style = self.style.read(cx).value();
            if style.trim().is_empty() {
                if let Some(spec) = voice["spec"].as_object_mut() {
                    spec.remove("style");
                }
            } else {
                voice["spec"]["style"] = json!(style.trim());
            }
        }
        let looks: Vec<_> = self
            .looks
            .iter()
            .map(|look| {
                let mut input = json!({"name":look.name.read(cx).value().trim()});
                if !look.key.is_empty() {
                    input["key"] = json!(look.key);
                }
                if let Some(file) = &look.file {
                    input["asset"] = json!(file.id());
                }
                input
            })
            .collect();
        let mut body = json!({"name":self.name.read(cx).value().trim(),"description":self.description.read(cx).value().trim(),"looks":looks,"voice":voice});
        if self.existing() {
            body["updatedAt"] = self.version.clone();
        }
        let sample = self.sample.as_ref().map(Item::id).unwrap_or_default();
        if sample != self.old_sample {
            body["sample"] = json!(sample);
        }
        body
    }

    fn duplicate(&mut self) {
        self.key.clear();
        self.version = Value::Null;
        self.original = Value::Null;
        self.conflict = false;
        self.looks.retain(|look| look.file.is_some());
        for look in &mut self.looks {
            look.key.clear();
        }
        self.old_sample.clear();
    }
}

impl Canvas {
    fn open_picker(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let lib = &mut self.library;
        let Some(edit) = &mut lib.editor else { return };
        if lib.saving.is_some() || edit.picking.is_some() {
            return;
        }
        edit.picking = Some(pick);
        edit.previous_search = lib.search.as_ref().map(|s| s.read(cx).value().to_string()).unwrap_or_default();
        edit.previous_source = lib.source;
        let kind = if pick == Pick::Look { "image" } else { "audio" };
        if let Some(first) = lib.files.iter().find(|item| item.kind == kind) {
            lib.source = if first.generation.is_empty() { Source::Uploaded } else { Source::Generated };
        }
        if let Some(search) = &lib.search {
            search.update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.reset_resources(cx);
    }

    pub(super) fn leave_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lib = &mut self.library;
        let Some(edit) = &mut lib.editor else { return };
        if edit.picking.take().is_none() {
            return;
        }
        lib.source = edit.previous_source;
        if let Some(search) = &lib.search {
            search.update(cx, |s, cx| s.set_value(std::mem::take(&mut edit.previous_search), window, cx));
        }
        self.focus.focus(window, cx);
        self.reset_resources(cx);
    }

    pub(super) fn pick_character_file(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if self.library.saving() || !self.owner() {
            return;
        }
        let Some(edit) = &mut self.library.editor else { return };
        match edit.picking {
            Some(Pick::Look) if item.kind == "image" && edit.looks.len() < 20 => {
                if edit.looks.iter().any(|look| look.file.as_ref().is_some_and(|file| file.id() == item.id())) {
                    toast::error(cx, t("canvasLibrary.duplicate"));
                    return;
                }
                edit.looks.push(Look {
                    key: String::new(),
                    name: field("", "canvasLibrary.lookName", 40, window, cx),
                    file: Some(item.clone()),
                });
            }
            Some(Pick::Sample) if item.kind == "audio" => edit.sample = Some(item.clone()),
            _ => return,
        }
        self.leave_picker(window, cx);
    }

    pub(super) fn upload_character_file(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.library.editor else { return };
        let Some(pick) = edit.picking else { return };
        if !self.owner() || self.denied || self.library.saving() {
            return;
        }
        let id = edit.name.entity_id();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("common.upload").into()),
        });
        self.library.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let path = picked.await.ok().and_then(Result::ok).flatten().and_then(|files| files.into_iter().next());
            let client = this
                .update(cx, |this, cx| {
                    (this.owner()
                        && !this.denied
                        && this.library.editor.as_ref().is_some_and(|edit| edit.name.entity_id() == id && edit.picking == Some(pick)))
                    .then(|| this.client(cx))
                })
                .ok()
                .flatten();
            let mut failure = None;
            let mut added = None;
            if let (Some(path), Some(client)) = (path, client) {
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_lowercase();
                let valid = match pick {
                    Pick::Look => matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp"),
                    Pick::Sample => matches!(ext.as_str(), "mp3" | "wav" | "ogg"),
                };
                if valid {
                    match shotpoet_core::spawn(async move { client.upload(&UploadFile::path(path)).await }).await {
                        Ok(Ok(file)) => added = Some(file),
                        _ => failure = Some("library.upload.failed"),
                    }
                } else {
                    failure =
                        Some(if pick == Pick::Look { "canvas.node.replaceFormats.image" } else { "canvas.node.replaceFormats.audio" });
                }
            }
            let _ = this.update_in(cx, |this, window, cx| {
                this.library.saving = None;
                if !this.owner() || this.denied {
                    return;
                }
                if let Some(up) = added {
                    this.save_uploaded(&up, cx);
                    let out = &up.output;
                    let owner = json!({"title":up.title,"createdAt":up.created_at});
                    let output = json!({"kind":up.kind,"id":out.id,"file":out.file,"image":out.image,"duration":out.duration,
                        "height":out.height,"width":out.width});
                    if let Some(item) = Item::from_output(&owner, &output, 0, false) {
                        this.library.reading = None;
                        this.library.files.insert(0, item.clone());
                        if let Some(path) = item.cover() {
                            this.store.update(cx, |s, cx| s.ensure_images(vec![path], cx));
                        }
                        if this.library.editor.as_ref().is_some_and(|edit| edit.name.entity_id() == id && edit.picking == Some(pick)) {
                            this.pick_character_file(&item, window, cx);
                        }
                        this.fetch_resources(cx);
                    }
                } else if let Some(message) = failure {
                    toast::error(cx, t(message));
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
