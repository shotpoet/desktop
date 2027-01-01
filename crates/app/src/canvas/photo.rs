//! 画布原生图片编辑。选区按节点、源文件和工具保留，镜头和画笔共用原图视口

mod annotate;
pub(super) mod bar;
mod marks;
mod refine;
mod stage;
mod tools;

use super::*;
use crate::ui::{menu, popup::BoundsCell};
use media::{Op, Original};
use refine::Tool;
use repaint::Picture;
use std::{sync::Arc, time::Instant};

#[derive(Hash, PartialEq, Eq, Clone)]
struct Target {
    node: String,
    file: String,
    generation: String,
    path: String,
    size: (u64, u64),
    index: u64,
    tool: &'static str,
}

impl Target {
    fn size(out: &Value) -> (u64, u64) {
        (out["width"].as_u64().unwrap_or_default(), out["height"].as_u64().unwrap_or_default())
    }

    fn path(out: &Value) -> &str {
        out["video"].as_str().or_else(|| out["file"].as_str()).or_else(|| out["image"].as_str()).unwrap_or_default()
    }

    fn new(node: &Value, tool: &'static str) -> Self {
        let out = output(node);
        Self {
            node: key(node).to_owned(),
            file: out["id"].as_str().unwrap_or_default().to_owned(),
            generation: key(&node["generation"]).to_owned(),
            path: Self::path(out).to_owned(),
            size: Self::size(out),
            index: layout::output_index(node) as u64,
            tool,
        }
    }

    fn output<'a>(&self, node: &'a Value) -> Option<&'a Value> {
        let out = refine::selected(node, Some(self.index))?;
        (key(&node["generation"]) == self.generation
            && out["id"] == self.file
            && Self::path(out) == self.path
            && Self::size(out) == self.size)
            .then_some(out)
    }
}

#[derive(Clone)]
enum Editor {
    Marks(Entity<marks::Marks>),
    Paint(Entity<repaint::Repaint>),
    Camera(Entity<angle::Camera>),
    Note(Entity<annotate::Annotate>),
}

#[derive(Default)]
pub(super) struct Studio {
    linked_marks: Option<OpenCanvas>,
    quote: Value,
    quoting: Option<Task<()>>,
    quote_failed: bool,
    review: Option<refine::Review>,
    settings: HashMap<(String, Tool), refine::Settings>,
    last_focus: Option<FocusHandle>,
    sent: Option<(Value, Option<repaint::Prepare>, String)>,
    camera_settings: Value,
    active: Option<Target>,
    chosen: (Value, usize),
    editors: HashMap<Target, Editor>,
    image: Option<Arc<Image>>,
    saving: bool,
    drag: Option<(XY, XY)>,
    zoom: f32,
    pan: XY,
    /// 打开编辑的时刻，镜头由此推近
    opened: Option<Instant>,
    /// 当前编辑视角换算到画布的镜头，关闭时从这里退回
    view: Option<(XY, f32)>,
}

impl Studio {
    pub(super) fn for_target(target: &OpenCanvas) -> Self {
        Self { linked_marks: target.marks.then(|| target.clone()), ..Self::default() }
    }

    pub(super) fn editing(&self) -> bool {
        self.active.is_some()
    }
    pub(super) fn active(&self) -> bool {
        self.editing() || self.review.is_some()
    }
    /// 编辑中的节点由编辑视图绘制
    pub(super) fn covers(&self, id: &str) -> bool {
        self.active.as_ref().is_some_and(|target| target.node == id) || self.review.as_ref().is_some_and(|review| review.covers(id))
    }
    fn editor(&self) -> Option<Editor> {
        self.editors.get(self.active.as_ref()?).cloned()
    }
    fn reset(&mut self) {
        self.zoom = 1.;
        self.pan = (0., 0.);
        self.drag = None;
    }
}

fn label(mode: &str) -> &'static str {
    match mode {
        "marks" => "canvas.tools.marks",
        "annotate" => "desktop.canvas.photo.annotate",
        "crop" => "canvas.picture.crop",
        "split" => "canvas.picture.split",
        "angle" => "canvas.camera.angle",
        "light" => "canvas.camera.light",
        "erase" => "common.refine.erase",
        "outpaint" => "common.refine.outpaint",
        _ => "common.refine.inpaint",
    }
}

impl Canvas {
    pub(super) fn open_linked_marks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.is_empty() {
            return;
        }
        let Some(link) = self.studio.linked_marks.take() else { return };
        let [id] = self.selected.as_slice() else { return };
        if !self.owner() || self.failed || !self.boxes.contains_key(id) || ui::dialog::current(cx).is_some() {
            return;
        }
        let Some(node) = self.node(id) else { return };
        // 队友更换了当前结果时只定位节点，不把标注落到另一份素材上
        let out = output(node);
        let matches = link.asset.as_ref().map_or_else(|| link.selected.contains(id), |asset| out["id"] == *asset || out["slug"] == *asset);
        if matches {
            self.open_marks(window, cx);
        }
    }

    pub(super) fn fetch_refinement(&mut self, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let client = self.store.read(cx).client.clone();
        self.studio.quoting = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.get::<Value>("/api/refinement").await }).await;
            let _ = this.update(cx, |this, cx| {
                this.studio.quoting = None;
                if !this.owner() {
                    return;
                }
                this.studio.quote_failed = false;
                match result {
                    Ok(Ok(quote)) if quote.is_object() => {
                        this.apply_refinement_quote(quote, cx);
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => this.studio.quote_failed = true,
                }
                cx.notify();
            });
        }));
    }

    fn apply_refinement_quote(&mut self, quote: Value, cx: &mut Context<Self>) {
        self.studio.quote_failed = false;
        for editor in self.studio.editors.values() {
            if let Editor::Paint(paint) = editor {
                paint.update(cx, |s, cx| s.update_quote(&quote, cx));
            }
        }
        if let Some(form) = &mut self.studio.review {
            form.select_defaults(&quote);
        }
        self.studio.quote = quote;
    }

    /// 从空卡选了「图片高清」时，换成现有图片后打开高清
    pub(super) fn follow_upscale(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        if self.tools.upscale_next.as_deref() != Some(key(node)) || node["kind"] == "draft" {
            return;
        }
        self.tools.upscale_next = None;
        let id = json!(output(node)["id"]);
        if id.is_string() {
            self.open_output_tool(key(node), &id, Tool::Image, window, cx);
        }
    }

    fn open_output_tool(&mut self, id: &str, asset: &Value, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected.first().is_none_or(|key| key != id) || self.node(id).is_none_or(|node| &output(node)["id"] != asset) {
            toast::error(cx, t("canvas.history.changed"));
        } else if !self.open_refine_dialog(tool, None, window, cx) {
            toast::error(cx, t("canvas.chat.refine.unavailable"));
        }
    }

    pub(super) fn missing_agent_quote(&self) -> bool {
        self.studio.quote_failed && self.studio.quoting.is_none()
    }

    pub(super) fn agent_photo_source(&self, id: &str, tool: &str, index: Option<u64>) -> Option<Value> {
        if !self.owner() || self.closing || !self.boxes.contains_key(id) || self.studio.quote_failed {
            return None;
        }
        let node = self.node(id).filter(|n| !self.in_run(key(n)))?;
        let out = refine::selected(node, index)?;
        let quote = &self.studio.quote;
        let available = match tool {
            "inpaint" | "erase" | "outpaint" => media(node) == "image" && repaint::can_edit(tool, out, quote),
            "layers" => Tool::Layers.available(out, quote),
            "depth" => Tool::Depth.available(out, quote),
            "cutout" => Tool::Cutout.available(out, quote),
            "upscale" => Tool::Image.available(out, quote) || Tool::Video.available(out, quote),
            _ => false,
        };
        available.then(|| json!([node["generation"]["key"], node["chosen"], out["id"], out["video"], out["file"], out["image"]]))
    }

    pub(super) fn open_agent_photo(&mut self, tool: &str, index: Option<u64>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.studio.active() || self.selected.len() != 1 || self.agent_photo_source(&self.selected[0], tool, index).is_none() {
            return false;
        }
        let mode = match tool {
            "cutout" => return self.open_refine_dialog(Tool::Cutout, index, window, cx),
            "layers" => return self.open_refine_dialog(Tool::Layers, index, window, cx),
            "depth" => return self.open_refine_dialog(Tool::Depth, index, window, cx),
            "upscale" => {
                let video = self.node(&self.selected[0]).is_some_and(|n| media(n) == "video");
                return self.open_refine_dialog(if video { Tool::Video } else { Tool::Image }, index, window, cx);
            }
            "inpaint" => "inpaint",
            "erase" => "erase",
            "outpaint" => "outpaint",
            _ => return false,
        };
        self.open_photo(mode, index, window, cx);
        self.studio.editing()
    }

    fn photo_output(&self, target: &Target) -> Option<&Value> {
        let node = self.node(&target.node)?;
        if node["chosen"] != self.studio.chosen.0 || layout::output_index(node) != self.studio.chosen.1 {
            return None;
        }
        target.output(node)
    }

    fn open_photo(&mut self, mode: &'static str, index: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.studio.saving || self.studio.active() || self.closing {
            return;
        }
        let Some(mut node) = self.selected.first().and_then(|id| self.node(id)).cloned() else { return };
        if self.in_run(key(&node)) || refine::selected(&node, index).is_none() {
            return;
        }
        let chosen = (node["chosen"].clone(), layout::output_index(&node));
        // 卡片可以指定非主图。仅调整编辑器读取的副本，画布与队友的选用结果保持不变
        if let Some(index) = index
            && node["kind"] == "generation"
        {
            node["chosen"] = json!(index);
            if layout::output_index(&node) as u64 != index {
                return;
            }
        }
        let out = output(&node);
        let Some(original) = Original::picture(&node) else {
            toast::error(cx, t("canvas.picture.failed"));
            return;
        };
        let target = Target::new(&node, mode);
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.focus.focus(window, cx);
        self.panel = None;
        self.anchor = None;
        self.studio.reset();
        self.studio.chosen = chosen;
        self.studio.opened = Some(Instant::now());
        self.studio.active = Some(target.clone());
        let store = self.store.read(cx);
        let image = preview(&node).and_then(|path| store.image(path));
        self.studio.image = image.clone();
        let client = store.client.clone();
        let workspace = store.local.as_ref().map(|local| local.workspace.clone());
        if !self.studio.editors.contains_key(&target) {
            let editor = if matches!(mode, "angle" | "light") {
                let models = store.acct.models.clone();
                let icons = store.images.clone();
                let camera = cx.new(|cx| {
                    angle::Camera::new(mode == "light", &node, &models, &self.studio.camera_settings, image, window, cx).with_icons(icons)
                });
                cx.subscribe(&camera, |this, camera, event: &angle::Reshoot, cx| {
                    if let Some(active) = this.studio.active.as_ref()
                        && matches!(this.studio.editor(), Some(Editor::Camera(current)) if current == camera)
                        && this.photo_output(active).is_some()
                    {
                        this.reshoot(&active.node.clone(), event, cx);
                    }
                })
                .detach();
                cx.subscribe_in(&camera, window, |this, _, _: &bar::Leave, window, cx| {
                    this.close_photo(false, cx);
                    this.focus.focus(window, cx);
                })
                .detach();
                cx.observe(&camera, |this, camera, cx| {
                    let draft = &camera.read(cx).draft;
                    if draft != &this.studio.camera_settings {
                        this.studio.camera_settings = draft.clone();
                    }
                    cx.notify();
                })
                .detach();
                Editor::Camera(camera)
            } else if mode == "annotate" {
                let size = Target::size(out);
                let note = cx.new(|cx| annotate::Annotate::new((size.0.max(1) as u32, size.1.max(1) as u32), cx));
                cx.subscribe_in(&note, window, |this, _, _: &bar::Leave, window, cx| {
                    this.close_photo(false, cx);
                    this.focus.focus(window, cx);
                })
                .detach();
                cx.subscribe_in(&note, window, |this, _, event: &annotate::Save, window, cx| {
                    let Some(node) = this.studio.active.as_ref().map(|target| target.node.clone()) else { return };
                    this.transform_picture(Picture::Annotate(event.0.clone()), None, cx);
                    // 提交后退出编辑，处理进度显示在画布上
                    if this.slots.held(&node, Op::Picture) {
                        this.close_photo(true, cx);
                        this.focus.focus(window, cx);
                    }
                })
                .detach();
                cx.observe(&note, |_, _, cx| cx.notify()).detach();
                Editor::Note(note)
            } else {
                let paint = cx.new(|cx| repaint::Repaint::new(mode, out, &self.studio.quote, window, cx));
                cx.subscribe(&paint, |this, paint, event: &repaint::Submit, cx| this.refine(paint, event, cx)).detach();
                cx.subscribe(&paint, |this, paint, event: &Picture, cx| this.transform_picture(event.clone(), Some(paint), cx)).detach();
                cx.subscribe_in(&paint, window, |this, _, _: &bar::Leave, window, cx| {
                    this.close_photo(false, cx);
                    this.focus.focus(window, cx);
                })
                .detach();
                cx.subscribe_in(&paint, window, move |this, _, _: &repaint::Retry, window, cx| {
                    let index = this.studio.active.as_ref().map(|target| target.index);
                    this.close_photo(false, cx);
                    this.open_photo(mode, index, window, cx);
                })
                .detach();
                cx.observe(&paint, |_, _, cx| cx.notify()).detach();
                Editor::Paint(paint)
            };
            self.studio.editors.insert(target.clone(), editor);
        }
        if let Some(Editor::Paint(paint)) = self.studio.editor() {
            paint.update(cx, |s, cx| s.set_original(None, cx));
        }
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let image = original.load(&client, workspace).await?;
                if matches!(mode, "crop" | "split") {
                    let (image, info) = tokio::task::spawn_blocking(move || repaint::inspect(image, mode == "split")).await.ok()?.ok()?;
                    return Some((image, Some(info)));
                }
                Some((image, None))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.studio.active.as_ref() != Some(&target) {
                    return;
                }
                if let Ok(Some((image, info))) = result {
                    if let Some(Editor::Paint(paint)) = this.studio.editor() {
                        paint.update(cx, |s, cx| {
                            if let Some(info) = info {
                                s.set_picture(info);
                            }
                            s.set_original(Some(true), cx)
                        });
                    }
                    if let Some(Editor::Note(note)) = this.studio.editor() {
                        note.update(cx, |s, cx| s.set_ready(true, cx));
                    }
                    if let Some(Editor::Camera(camera)) = this.studio.editor()
                        && this.studio.image.is_none()
                    {
                        camera.update(cx, |s, cx| s.set_image(image.clone(), cx));
                    }
                    this.studio.image = Some(image);
                } else if let Some(Editor::Paint(paint)) = this.studio.editor() {
                    paint.update(cx, |s, cx| s.set_original(Some(false), cx));
                } else if this.studio.image.is_none() {
                    toast::error(cx, t("canvas.picture.failed"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// 正在提交图片编辑，或打开的编辑里已有标注、涂抹
    #[cfg(target_os = "macos")]
    pub(super) fn photo_unsaved(&self, cx: &App) -> bool {
        self.studio.saving
            || !self.reshoot_pending.is_empty()
            || match self.studio.editor() {
                Some(Editor::Marks(marks)) => marks.read(cx).edited(),
                Some(Editor::Paint(paint)) => paint.read(cx).edited(),
                Some(Editor::Note(note)) => note.read(cx).edited(),
                Some(Editor::Camera(_)) | None => false,
            }
    }

    pub(super) fn close_photo(&mut self, done: bool, cx: &mut Context<Self>) {
        if !done && (self.studio.saving || !self.reshoot_pending.is_empty()) {
            return;
        }
        self.exit_photo(done, cx);
        cx.notify();
    }

    fn exit_photo(&mut self, done: bool, cx: &mut Context<Self>) {
        if let Some(Editor::Marks(editor)) = self.studio.editor() {
            editor.update(cx, |s, cx| s.close(cx));
        }
        if let Some(review) = self.studio.review.take() {
            let (key, settings) = review.settings(cx);
            if done {
                self.studio.settings.remove(&key);
            } else {
                self.studio.settings.insert(key, settings);
            }
        }
        self.studio.chosen = Default::default();
        if let Some(target) = self.studio.active.take()
            && done
        {
            self.studio.editors.remove(&target);
        }
        self.studio.image = None;
        self.studio.reset();
        if let Some(view) = self.studio.view.take()
            && !cx.reduce_motion()
        {
            self.focus_glide = Some(surface::Glide::new(view, (self.camera, self.scale)));
        }
    }

    pub(super) fn sync_photo(&mut self, cx: &mut Context<Self>) {
        let owner = self.owner();
        if owner && self.studio.active.as_ref().is_some_and(|target| self.node(&target.node).is_none()) {
            toast::error(cx, t("canvas.draft.taken"));
        }
        // 隐藏节点或切换主图时停止播放并退出编辑，草稿只随原素材或编辑权限失效而清除
        if !owner || self.studio.active.as_ref().is_some_and(|t| self.photo_output(t).is_none() || !self.boxes.contains_key(&t.node)) {
            self.exit_photo(false, cx);
        }
        let nodes = &self.nodes;
        let indices = &self.node_index;
        self.studio
            .editors
            .retain(|target, _| owner && indices.get(&target.node).and_then(|i| nodes.get(*i)).and_then(|n| target.output(n)).is_some());
    }
}

impl Canvas {
    fn photo_zoom(&mut self, ratio: f32, point: XY, center: XY, cx: &mut Context<Self>) {
        let zoom = (self.studio.zoom * ratio).clamp(0.1, 12.);
        let k = zoom / self.studio.zoom;
        let (x, y) = self.studio.pan;
        self.studio.pan = (x * k + (point.0 - center.0) * (1. - k), y * k + (point.1 - center.1) * (1. - k));
        self.studio.zoom = zoom;
        cx.notify();
    }

    pub(super) fn photo_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke.key;
        if self.studio.review.is_some() {
            if key == "escape" {
                self.close_photo(false, cx);
                self.focus.focus(window, cx);
            }
            return;
        }
        if key == "escape" {
            self.close_photo(false, cx);
            self.focus.focus(window, cx);
            return;
        }
        if let Some(Editor::Marks(editor)) = self.studio.editor()
            && editor.update(cx, |s, cx| s.keyboard(event, window, cx))
        {
            return;
        }
        if let Some(Editor::Camera(camera)) = self.studio.editor()
            && camera.read(cx).typing(window, cx)
        {
            return;
        }
        if let Some(Editor::Note(note)) = self.studio.editor() {
            if note.read(cx).typing(window, cx) {
                return;
            }
            let m = event.keystroke.modifiers;
            if key == "z" && (m.platform || m.control) && !m.alt {
                note.update(cx, |editor, cx| editor.undo(m.shift, cx));
            }
        }
        if let Some(Editor::Paint(paint)) = self.studio.editor() {
            if paint.read(cx).focused(window, cx) {
                return;
            }
            let m = event.keystroke.modifiers;
            if key == "z" && (m.platform || m.control) && !m.alt {
                paint.update(cx, |editor, cx| editor.undo(m.shift, cx));
            }
        }
        match key.as_str() {
            "0" => self.studio.reset(),
            "space" => self.space = true,
            "=" | "+" => self.photo_zoom(1.2, (0., 0.), (0., 0.), cx),
            "-" => self.photo_zoom(1. / 1.2, (0., 0.), (0., 0.), cx),
            _ => return,
        }
        cx.notify();
    }
}

impl Canvas {
    fn transform_picture(&mut self, action: Picture, paint: Option<Entity<repaint::Repaint>>, cx: &mut Context<Self>) {
        let original = if let Some(editor) = paint.as_ref() {
            self.studio
                .active
                .as_ref()
                .filter(|_| matches!(self.studio.editor(), Some(Editor::Paint(current)) if current == *editor))
                .filter(|target| self.photo_output(target).is_some())
                .and_then(|target| self.node(&target.node).filter(|node| layout::output_index(node) as u64 == target.index))
        } else {
            self.selected.first().and_then(|id| self.node(id))
        }
        .and_then(Original::picture);
        let Some(mut original) = original.filter(|image| self.owner() && !self.studio.saving && !self.slots.held(&image.node, Op::Picture))
        else {
            if let Some(editor) = paint {
                editor.update(cx, |paint, cx| paint.reset_busy(cx));
            }
            toast::error(cx, t("canvas.history.conflict"));
            return;
        };
        if let Picture::Split(columns, _) = &action {
            original.columns = *columns;
        }
        self.flush_inspector(cx);
        self.studio.saving = paint.is_some();
        let image = paint.as_ref().and_then(|_| self.studio.image.clone());
        let source = original.clone();
        let workspace = self.store.read(cx).local.as_ref().map(|local| local.workspace.clone());
        let client = self.client(cx);
        let work = async move {
            use futures::{StreamExt, stream};
            let image = match image {
                Some(image) => Some(image),
                None => source.load(&client, workspace).await,
            };
            let failed = || (vec![], Some(Error::Server(t("canvas.picture.failed"))));
            let Some(image) = image else { return failed() };
            let Ok(Ok(files)) = tokio::task::spawn_blocking(move || action.files(&image.bytes, &source.name)).await else {
                return failed();
            };
            let mut assets = vec![];
            let mut error = None;
            let mut uploads = stream::iter(files)
                .map(|(index, file)| {
                    let client = client.clone();
                    async move { client.upload(&file).await.map(|upload| (index, upload)) }
                })
                .buffered(3);
            while let Some(result) = uploads.next().await {
                match result {
                    Ok(upload) => assets.push(upload),
                    Err(e @ (Error::Unauthorized | Error::WorkspaceGone)) => return (assets, Some(e)),
                    Err(e) => {
                        error.get_or_insert(e);
                    }
                }
            }
            (assets, error)
        };
        self.derive_media(
            original,
            Op::Picture,
            work,
            move |this, done, saved, cx| {
                if let Some(editor) = paint {
                    this.studio.saving = false;
                    editor.update(cx, |paint, cx| {
                        if !done {
                            paint.skip_uploaded(saved);
                        }
                        paint.reset_busy(cx);
                    });
                    if done && matches!(this.studio.editor(), Some(Editor::Paint(current)) if current == editor) {
                        this.close_photo(true, cx);
                    }
                }
            },
            cx,
        );
    }
}
