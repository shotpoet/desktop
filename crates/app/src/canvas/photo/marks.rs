//! 各输出的标注草稿只保留在当前画布。标注编号对应提示词中的行内引用

mod change;
mod controls;
mod history;
mod layer;
mod request;
mod video;

use super::*;
use crate::canvas::inspector::{enhance::Prompt, params, prompt};
use crate::stages::storyboard::player::ShotPlayer;
use gpui_kit::component::input::{InlineTokenClickEvent, TextareaState};
use history::Step;
use shotpoet_core::api::models::{InputMode, Kind, Model};
use shotpoet_player::Source;
use video::Video;

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
struct Region {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Mark {
    id: u32,
    point: bool,
    region: Region,
    frame: Option<u32>,
}

#[derive(Clone, Debug, PartialEq)]
struct Asset {
    node: String,
    generation: Value,
    index: usize,
    id: String,
    path: String,
    kind: String,
    size: (u64, u64),
    rate: f64,
    seconds: f64,
}

impl Asset {
    fn from(node: &Value) -> Option<Self> {
        let out = output(node);
        let kind = media(node);
        if !layout::output_ready(out) || !matches!(kind, "image" | "video" | "audio") {
            return None;
        }
        let file = out["file"].as_str();
        let alt = out[kind].as_str();
        let path = if kind == "video" { alt.or(file) } else { file.or(alt) }?;
        if !path.starts_with("/api/files/") {
            return None;
        }
        Some(Self {
            node: key(node).to_owned(),
            generation: node["generation"]["key"].clone(),
            index: layout::output_index(node),
            id: out["id"].as_str()?.to_owned(),
            path: path.to_owned(),
            kind: kind.to_owned(),
            size: (out["width"].as_u64().unwrap_or_default(), out["height"].as_u64().unwrap_or_default()),
            rate: out["fps"].as_f64().unwrap_or_default(),
            seconds: layout::output_seconds(out).unwrap_or_default(),
        })
    }

    fn matches(&self, nodes: &[Value]) -> bool {
        nodes.iter().find(|n| key(n) == self.node).and_then(Self::from).as_ref() == Some(self)
    }
}

/// 在画面上标记对象的方式。点击为标记点，拖动为选区，画笔取笔迹的外接范围
#[derive(Clone, Copy, PartialEq)]
enum Pick {
    Point,
    Rect,
    Brush,
}

pub(super) struct Marks {
    source: Asset,
    store: Entity<AppStore>,
    pub(super) size: XY,
    overlay: Option<Entity<layer::Overlay>>,
    pending: Option<Mark>,
    models: Vec<Model>,
    draft: Value,
    prompt: Entity<TextareaState>,
    focus: FocusHandle,
    items: Vec<Mark>,
    removed: HashMap<u32, Mark>,
    last: u32,
    previous: Rc<Value>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    assets: Vec<Asset>,
    choices: Vec<(String, Asset)>,
    video: Option<Video>,
    bounds: BoundsCell,
    drag: Option<layer::Gesture>,
    menu: bar::Opened,
    pick: Pick,
    /// 画笔经过的位置
    trail: Vec<XY>,
    /// 显示操作条的标记
    chosen: Option<u32>,
    /// 正在拖向新位置的标记
    moving: bool,
    change: Option<change::Change>,
    /// 指针在画面上
    hovered: bool,
    image: Option<Arc<Image>>,
    busy: bool,
    ready: bool,
    error: Option<String>,
    enhanced: Option<(Value, String)>,
    enhancing: bool,
    quote: Option<(i64, i64)>,
    sent: Option<(request::Order, String)>,
    loading: Option<Task<()>>,
}

#[derive(Clone, Copy)]
enum Submit {
    Generate,
    Current,
    First,
    Last,
    Reference,
}
impl EventEmitter<Submit> for Marks {}
impl EventEmitter<bar::Leave> for Marks {}

struct PromptActionsChanged;
impl EventEmitter<PromptActionsChanged> for Marks {}

struct PromptToken(InlineTokenClickEvent);
impl EventEmitter<PromptToken> for Marks {}

fn mark_id(part: &Value) -> Option<u32> {
    part["mark"].as_u64().and_then(|id| id.try_into().ok())
}

impl Marks {
    #[cfg(target_os = "macos")]
    pub(super) fn edited(&self) -> bool {
        !self.items.is_empty()
    }

    fn new(source: Asset, node: &Value, store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let models = store.read(cx).acct.models.clone();
        let size = if source.size.0 > 0 && source.size.1 > 0 {
            (source.size.0 as f32, source.size.1 as f32)
        } else {
            let r = Rect::from_node(node);
            (r.w, r.h)
        };
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.drag = None;
                this.pending = None;
                this.pause(cx);
            }
        })
        .detach();
        cx.observe(&store, |this, _, cx| {
            if this.ready {
                cx.notify();
            }
        })
        .detach();
        cx.on_release(|this, cx| {
            if let Some(video) = &mut this.video {
                video.stop(cx)
            }
        })
        .detach();
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("canvasMarks.placeholder")));
        let mut has_text = false;
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) && !this.busy && !input.read(cx).is_composing() {
                let parts = this.parts(cx);
                let text = array(&parts).iter().any(|p| p.as_str().is_some_and(|s| !s.trim().is_empty()));
                let changed = this.enhanced.as_ref().is_some_and(|(expected, _)| *expected != parts);
                if changed {
                    this.enhanced = None;
                }
                if has_text != text || changed {
                    has_text = text;
                    cx.emit(PromptActionsChanged);
                }
                this.reconcile(&parts);
                this.previous = Rc::new(parts);
                this.error = None;
                cx.notify();
            }
        })
        .detach();
        let record = if node["kind"] == "asset" { &node["upload"]["generation"] } else { &node["generation"] };
        let mut draft = json!({"kind":source.kind,"outputs":1});
        for field in ["model", "ratio", "resolution", "quality", "duration", "sound", "transparent"] {
            if !record[field].is_null() {
                draft[field] = record[field].clone();
            }
        }
        let video = (source.kind == "video").then(|| Video::new(&source));
        let mut this = Self {
            source,
            store,
            size,
            overlay: None,
            pending: None,
            models,
            draft,
            prompt: input,
            focus: cx.focus_handle(),
            items: vec![],
            removed: HashMap::new(),
            last: 0,
            previous: Rc::default(),
            undo: vec![],
            redo: vec![],
            assets: vec![],
            choices: vec![],
            video,
            bounds: BoundsCell::default(),
            drag: None,
            menu: None,
            pick: Pick::Point,
            trail: vec![],
            chosen: None,
            moving: false,
            change: None,
            hovered: false,
            image: None,
            busy: false,
            ready: false,
            error: None,
            enhanced: None,
            enhancing: false,
            quote: None,
            sent: None,
            loading: None,
        };
        this.normalize();
        this
    }

    fn parts(&self, cx: &App) -> Value {
        prompt::parts(&self.prompt.read(cx).content())
    }

    fn set_parts(&mut self, parts: Value, window: &mut Window, cx: &mut Context<Self>) {
        let content = prompt::with_slots(&parts);
        if self.prompt.read(cx).content() != content {
            self.previous = Rc::new(prompt::parts(&content));
            self.prompt.update(cx, |s, cx| s.set_value(content, window, cx));
        }
    }

    // 输入框里删除或撤销标注令牌时同步画面，区域移动不改变原文
    fn reconcile(&mut self, parts: &Value) {
        let ids: HashSet<_> = array(parts).iter().filter_map(mark_id).collect();
        let mut next: Vec<_> = self.items.iter().copied().filter(|m| ids.contains(&m.id)).collect();
        for id in ids {
            if !next.iter().any(|m| m.id == id)
                && let Some(item) = self.removed.get(&id)
            {
                next.push(*item);
            }
        }
        next.sort_by_key(|m| m.id);
        if next != self.items {
            self.remember();
            self.replace(next);
        }
    }

    fn remember(&mut self) {
        if self.undo.len() >= 100 {
            self.undo.remove(0);
        }
        self.undo.push(Step { marks: self.items.clone(), positions: self.previous.clone() });
        self.redo.clear();
    }

    fn replace(&mut self, mut next: Vec<Mark>) {
        next.sort_by_key(|m| m.id);
        for item in &self.items {
            if !next.iter().any(|m| m.id == item.id) {
                self.removed.insert(item.id, *item);
            }
        }
        self.items = next;
        if self.chosen.is_some_and(|id| !self.items.iter().any(|m| m.id == id)) {
            self.release();
        }
        self.normalize();
        self.error = None;
    }

    fn apply(&mut self, next: Vec<Mark>, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_step(next, &[], window, cx);
    }

    fn apply_step(&mut self, next: Vec<Mark>, positions: &[Value], window: &mut Window, cx: &mut Context<Self>) {
        let mut parts = self.parts(cx);
        let items = parts.as_array_mut().unwrap();
        // 原文后仅追加了标注及其分隔空格时，两者一起撤销
        let appended = match items.strip_prefix(positions) {
            Some([part, space]) if space.as_str() == Some(" ") => mark_id(part),
            _ => None,
        };
        let mut trim = false;
        let mut space = true;
        items.retain_mut(|p| {
            if let Some(id) = mark_id(p)
                && !next.iter().any(|m| m.id == id)
            {
                trim = space || appended == Some(id);
                return false;
            }
            if trim && let Some(text) = p.as_str().and_then(|s| s.strip_prefix(' ')) {
                *p = json!(text);
            }
            trim = false;
            if p.as_str() == Some("") {
                return false;
            }
            space = p.as_str().is_some_and(|s| s.ends_with(char::is_whitespace));
            true
        });
        history::restore(items, positions, &next);
        for mark in &next {
            if !items.iter().any(|p| mark_id(p) == Some(mark.id)) {
                items.push(json!({"mark":mark.id}));
                items.push(json!(" "));
            }
        }
        self.replace(next);
        self.set_parts(parts, window, cx);
        cx.notify();
    }

    fn remove(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.remember();
        self.apply(self.items.iter().copied().filter(|m| m.id != id).collect(), window, cx);
    }

    fn undo(&mut self, redo: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let (from, to) = if redo { (&mut self.redo, &mut self.undo) } else { (&mut self.undo, &mut self.redo) };
        if let Some(next) = from.pop() {
            to.push(Step { marks: self.items.clone(), positions: self.previous.clone() });
            self.drag = None;
            self.apply_step(next.marks, array(&next.positions), window, cx);
        }
    }

    pub(super) fn keyboard(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.busy || self.prompt.read(cx).focus_handle(cx).is_focused(window) || self.changing(window, cx) {
            return true;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "z" && (mods.platform || mods.control) && !mods.alt {
            self.undo(mods.shift, window, cx);
        } else if key == "backspace" || key == "delete" {
            if let Some(id) = self.chosen.or_else(|| self.visible().last().map(|m| m.id)) {
                self.remove(id, window, cx);
            }
        } else if self.video.is_some() && !mods.platform && !mods.control && !mods.alt && self.menu.is_none() {
            return self.video_key(key, mods.shift, event.is_held, cx);
        } else {
            return false;
        }
        true
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.enhancing = false;
        self.loading = None;
        self.pending = None;
        self.drag = None;
        self.menu = None;
        self.error = None;
        self.choices.clear();
        self.release();
        if let Some(v) = self.video.as_mut() {
            v.stop(cx);
        }
        self.ready = false;
    }

    pub(super) fn height(&self) -> f32 {
        if self.video.is_some() { 262. } else { 182. }
    }
}

impl Canvas {
    pub(in crate::canvas) fn marked_preset_input(&self, cx: &App) -> Option<(Entity<TextareaState>, bool)> {
        let Editor::Marks(editor) = self.studio.editor()? else { return None };
        let state = editor.read(cx);
        (state.ready
            && !state.busy
            && !state.enhancing
            && self.node(&state.source.node).and_then(Asset::from).as_ref() == Some(&state.source))
        .then(|| (state.prompt.clone(), state.draft["kind"] == "video"))
    }

    pub(in crate::canvas) fn marked_prompt(&self, cx: &App) -> Option<Prompt> {
        let Editor::Marks(editor) = self.studio.editor()? else { return None };
        let state = editor.read(cx);
        if state.busy
            || state.prompt.read(cx).is_composing()
            || self.node(&state.source.node).and_then(Asset::from).as_ref() != Some(&state.source)
        {
            return None;
        }
        Some(Prompt {
            id: state.prompt.entity_id(),
            node: state.source.node.clone(),
            parts: state.parts(cx),
            draft: state.draft.clone(),
            inputs: state.inputs(),
        })
    }

    pub(in crate::canvas) fn apply_marked_prompt(
        &mut self,
        parts: Value,
        record: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(Editor::Marks(editor)) = self.studio.editor() {
            editor.update(cx, |s, cx| {
                s.enhanced = record.filter(|id| !id.is_empty()).map(|id| (parts.clone(), id));
                s.set_parts(parts, window, cx);
                s.error = None;
                cx.notify();
            });
        }
    }

    pub(in crate::canvas) fn mark_enhancing(&mut self, field: Option<EntityId>, cx: &mut Context<Self>) {
        if let Some(Editor::Marks(editor)) = self.studio.editor() {
            editor.update(cx, |s, cx| {
                s.enhancing = field == Some(s.prompt.entity_id());
                cx.notify();
            });
        }
    }

    pub(in crate::canvas) fn open_marks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.studio.saving || self.studio.active() || self.closing || self.selected.len() != 1 {
            return;
        }
        let Some(node) = self.node(&self.selected[0]).cloned() else { return };
        if self.in_run(key(&node)) {
            return;
        }
        let Some(source) = Asset::from(&node).filter(|a| a.kind != "audio") else { return };
        let target = Target::new(&node, "marks");
        let store = self.store.clone();
        let models = store.read(cx).acct.models.clone();
        let poster = preview(&node).and_then(|path| store.read(cx).image(path));
        let editor = match self.studio.editors.get(&target) {
            Some(Editor::Marks(editor)) if editor.read(cx).source == source => editor.clone(),
            _ => {
                let editor = cx.new(|cx| Marks::new(source.clone(), &node, store.clone(), window, cx));
                self.watch_presets(&editor.read(cx).prompt.clone(), window, cx);
                cx.subscribe_in(&editor, window, |this, _, event: &PromptToken, window, cx| this.click_preset_slot(&event.0, window, cx))
                    .detach();
                cx.subscribe_in(&editor, window, |this, _, _: &bar::Leave, window, cx| {
                    this.close_photo(false, cx);
                    this.focus.focus(window, cx);
                })
                .detach();
                cx.subscribe(&editor, |this, editor, action: &Submit, cx| this.submit_marks(editor, *action, cx)).detach();
                cx.subscribe(&editor, |_, _, _: &PromptActionsChanged, cx| cx.notify()).detach();
                self.studio.editors.insert(target.clone(), Editor::Marks(editor.clone()));
                editor
            }
        };
        let choices = self
            .nodes
            .iter()
            .filter(|n| self.boxes.contains_key(key(n)))
            .filter_map(|n| {
                let asset = Asset::from(n)?;
                (asset.id != source.id).then(|| (edit::title(n), asset))
            })
            .collect();
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.panel = None;
        self.anchor = None;
        self.studio.reset();
        self.studio.chosen = (node["chosen"].clone(), layout::output_index(&node));
        self.studio.opened = Some(Instant::now());
        self.studio.active = Some(target.clone());
        self.studio.image = poster.clone();
        editor.update(cx, |s, cx| {
            s.image = self.studio.image.clone();
            s.choices = choices;
            s.models = models;
            s.normalize();
            s.busy = false;
            s.error = None;
            if s.video.is_some() {
                s.focus.focus(window, cx);
            } else {
                s.prompt.update(cx, |input, cx| input.focus(window, cx));
            }
            cx.notify();
        });
        if source.kind == "video" {
            let Some(input) = self.playback_input(&source.path, cx) else {
                self.close_photo(false, cx);
                toast::error(cx, t("detail.frameUnreadable"));
                return;
            };
            let start = self.playback.take_position(&source.node, &source.id, &source.path, cx);
            let handle = editor.downgrade();
            let task = cx.spawn(async move |this, cx| {
                let Ok(_permit) = input.gate.clone().acquire_owned().await else { return };
                let media = input.resolve(source.id).await;
                let info = shotpoet_player::probe_async(media.clone())
                    .await
                    .ok()
                    .filter(|m| m.has_video && m.duration.is_finite() && m.duration > 0.);
                let _ = this.update(cx, |this, cx| {
                    if this.studio.active.as_ref() != Some(&target) || !this.owner() {
                        return;
                    }
                    let _ = handle.update(cx, |s, cx| {
                        if let Some(info) = info {
                            if let Some(v) = s.video.as_mut()
                                && v.frames == 0
                            {
                                v.cursor = (start * info.fps).round() as u32;
                            }
                            s.load_video(media, info, poster.map(ImageSource::from), cx);
                        } else {
                            s.error = Some(t("detail.frameUnreadable"));
                            cx.notify();
                        }
                    });
                    cx.notify();
                });
            });
            editor.update(cx, |s, _| s.loading = Some(task));
        } else if let Some(original) = Original::picture(&node) {
            let client = self.client(cx);
            let workspace = store.read(cx).local.as_ref().map(|l| l.workspace.clone());
            let handle = editor.downgrade();
            let task = cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move {
                    let image = original.load(&client, workspace).await?;
                    tokio::task::spawn_blocking(move || repaint::inspect(image, false)).await.ok()?.ok().map(|(image, _)| image)
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    if this.studio.active.as_ref() != Some(&target) || !this.owner() {
                        return;
                    }
                    if let Ok(Some(image)) = result {
                        this.studio.image = Some(image);
                    }
                    let _ = handle.update(cx, |s, cx| {
                        s.image = this.studio.image.clone();
                        s.ready = s.image.is_some();
                        if !s.ready {
                            s.error = Some(t("canvas.picture.failed"));
                        }
                        cx.notify();
                    });
                    cx.notify();
                });
            });
            editor.update(cx, |s, _| s.loading = Some(task));
        }
        store.update(cx, |s, cx| s.load_profile(cx));
        cx.notify();
    }
}
