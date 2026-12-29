//! 画布原生图片编辑。选区按节点、源文件和工具保留，镜头和画笔共用原图视口

mod marks;
mod refine;

use super::*;
use crate::ui::{menu, popup::BoundsCell};
use media::Original;
use refine::Tool;
use repaint::Picture;
use std::sync::Arc;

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
}

#[derive(Default)]
pub(super) struct Studio {
    linked_marks: Option<OpenCanvas>,
    quote: Value,
    quoting: Option<Task<()>>,
    quote_failed: bool,
    review: Option<refine::Review>,
    last_focus: Option<FocusHandle>,
    sent: Option<(Value, Option<repaint::Prepare>, String)>,
    camera_settings: Value,
    active: Option<Target>,
    chosen: (Value, usize),
    editors: HashMap<Target, Editor>,
    image: Option<Arc<Image>>,
    saving: bool,
    panel: Option<XY>,
    drag: Option<(XY, XY, bool)>,
    zoom: f32,
    pan: XY,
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
    fn editor(&self) -> Option<Editor> {
        self.editors.get(self.active.as_ref()?).cloned()
    }
    fn reset(&mut self) {
        self.zoom = 1.;
        self.pan = (0., 0.);
        self.panel = None;
        self.drag = None;
    }
}

fn label(mode: &str) -> &'static str {
    match mode {
        "marks" => "canvas.tools.marks",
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

    pub(super) fn photo_tools(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let out = output(node);
        if !self.owner()
            || self.in_run(key(node))
            || !matches!(media(node), "image" | "video")
            || !out["id"].is_string()
            || out["status"] != "succeeded"
            || !out["deletedAt"].is_null()
        {
            return None;
        }
        let mut tools = div().h_flex().flex_none().gap(px(6.)).px(px(16.)).pb(px(6.));
        {
            let selected = key(node).to_owned();
            let result = out["id"].clone();
            tools = tools.child(tool("picture-marks", "editing", "canvas.tools.marks", false, p).on_click(cx.listener(
                move |this, _, window, cx| {
                    if this.selected.first() == Some(&selected) && this.node(&selected).is_some_and(|n| output(n)["id"] == result) {
                        this.open_marks(window, cx);
                    }
                },
            )));
        }
        if self.studio.quote_failed && self.studio.quoting.is_none() {
            tools = tools.child(
                tool("refine-retry-quote", "retry", "canvasRefine.retry", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.fetch_refinement(cx))),
            );
        }
        if media(node) == "video" {
            if !Tool::Video.available(out, &self.studio.quote) {
                return Some(tools.into_any_element());
            }
            let asset = out["id"].clone();
            let id = key(node).to_owned();
            return Some(
                tools
                    .child(button::outline("upscale-video", t(Tool::Video.title())).icon("enlarge").small().on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.open_output_tool(&id, &asset, Tool::Video, window, cx);
                        },
                    )))
                    .into_any_element(),
            );
        }
        let camera = angle::can_reshoot(&self.store.read(cx).acct.models);
        for (mode, glyph) in
            [("inpaint", "inpaint"), ("erase", "eraser"), ("outpaint", "outpaint"), ("angle", "cube"), ("light", "theme-light")]
        {
            let enabled = if matches!(mode, "angle" | "light") { camera } else { repaint::can_edit(mode, out, &self.studio.quote) };
            if !enabled {
                continue;
            }
            tools = tools.child(
                tool(mode, glyph, label(mode), false, p)
                    .on_click(cx.listener(move |this, _, window, cx| this.open_photo(mode, None, window, cx))),
            );
        }
        let anchor = BoundsCell::default();
        let id = key(node).to_owned();
        let asset = out["id"].clone();
        Some(
            tools
                .child(tool("picture-more", "more", "common.more", false, p).child(anchor.track()).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !this.owner() || this.fetching {
                            return;
                        }
                        let mut entries = vec![];
                        let Some(item) = this.node(&id).filter(|node| output(node)["id"] == asset) else { return };
                        for operation in [Tool::Cutout, Tool::Image, Tool::Layers] {
                            if !operation.available(output(item), &this.studio.quote) {
                                continue;
                            }
                            let target = cx.weak_entity();
                            let id = id.clone();
                            let asset = asset.clone();
                            entries.push(menu::Entry::Item(menu::Item::new(t(operation.title()), move |window, cx| {
                                let _ = target.update(cx, |this, cx| this.open_output_tool(&id, &asset, operation, window, cx));
                            })));
                        }
                        if !entries.is_empty() {
                            entries.push(menu::Entry::Separator);
                        }
                        for (op, action) in [
                            ("crop", None),
                            ("split", None),
                            ("turnLeft", Some(Picture::Left)),
                            ("turnRight", Some(Picture::Right)),
                            ("flipHorizontal", Some(Picture::Horizontal)),
                            ("flipVertical", Some(Picture::Vertical)),
                        ] {
                            if op == "turnLeft" {
                                entries.push(menu::Entry::Separator);
                            }
                            let target = cx.entity().downgrade();
                            let id = id.clone();
                            let asset = asset.clone();
                            entries.push(menu::Entry::Item(menu::Item::new(t(&format!("canvas.picture.{op}")), move |window, cx| {
                                let _ = target.update(cx, |this, cx| {
                                    let Some(node) = this.selected.first().filter(|key| **key == id).and_then(|key| this.node(key)) else {
                                        return;
                                    };
                                    if !this.owner() || output(node)["id"] != asset {
                                        toast::error(cx, t("canvas.history.conflict"));
                                        return;
                                    }
                                    if let Some(action) = &action {
                                        this.focus.focus(window, cx);
                                        this.transform_picture(action.clone(), None, cx);
                                    } else {
                                        this.open_photo(op, None, window, cx);
                                    }
                                });
                            })));
                        }
                        let menu = cx.new(|_| menu::MenuView::new(entries, 210.));
                        let sub = cx.subscribe(&menu, |this, _, _, cx| {
                            this.inspector.menu = None;
                            cx.notify();
                        });
                        this.inspector.menu = Some((anchor.get(), menu, sub));
                        cx.notify();
                    },
                )))
                .into_any_element(),
        )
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
        if !self.owner() || self.fetching || self.studio.saving || self.studio.active() || self.closing {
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
                cx.observe(&camera, |this, camera, cx| {
                    let draft = &camera.read(cx).draft;
                    if draft != &this.studio.camera_settings {
                        this.studio.camera_settings = draft.clone();
                    }
                    cx.notify();
                })
                .detach();
                Editor::Camera(camera)
            } else {
                let paint = cx.new(|cx| repaint::Repaint::new(mode, out, &self.studio.quote, window, cx));
                cx.subscribe(&paint, |this, paint, event: &repaint::Submit, cx| this.refine(paint, event, cx)).detach();
                cx.subscribe(&paint, |this, paint, event: &Picture, cx| this.transform_picture(event.clone(), Some(paint), cx)).detach();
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
        self.studio.review = None;
        self.studio.chosen = Default::default();
        if let Some(target) = self.studio.active.take()
            && done
        {
            self.studio.editors.remove(&target);
        }
        self.studio.image = None;
        self.studio.reset();
    }

    pub(super) fn sync_photo(&mut self, cx: &mut Context<Self>) {
        let owner = self.owner();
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
            && camera.read(cx).searching(window, cx)
        {
            return;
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

    pub(super) fn photo_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.studio.active() || self.viewer.is_some() {
            self.studio.last_focus = window.focused(cx);
        } else if self.studio.last_focus.take().is_some_and(|last| last.is_focused(window))
            && !self.focus.is_focused(window)
            && ui::dialog::current(cx).is_none()
        {
            self.focus.focus(window, cx);
        }
        if self.studio.review.is_some() {
            return self.refinement_dialog(window, cx);
        }
        let target = self.studio.active.as_ref()?;
        let editor = self.studio.editor()?;
        let out = self.photo_output(target)?;
        let (mut w, mut h) = (num(&out["width"]).max(1.), num(&out["height"]).max(1.));
        let p = cx.theme();
        let (layer, content, body_height, frame) = match editor {
            Editor::Marks(editor) => {
                let layer = editor.update(cx, |s, cx| s.overlay(cx));
                let state = editor.read(cx);
                (w, h) = state.size;
                (Some(layer), div().px(px(16.)).child(editor.clone()), state.height(), (0., 0., 1., 1.))
            }
            Editor::Paint(paint) => {
                let layer = paint.update(cx, |editor, cx| editor.layer(cx));
                let state = paint.read(cx);
                let frame = if target.tool == "outpaint" { state.frame() } else { (0., 0., 1., 1.) };
                if matches!(target.tool, "crop" | "split") {
                    let size = state.canvas_size();
                    (w, h) = (size.0.max(1) as f32, size.1.max(1) as f32);
                }
                (Some(layer), div().px(px(16.)).child(paint.clone()), state.height(), frame)
            }
            Editor::Camera(camera) => (None, div().child(camera.clone()), camera.read(cx).height(), (0., 0., 1., 1.)),
        };
        let size = window.viewport_size();
        let (width, height) = (f32::from(size.width), f32::from(size.height));
        let (pw, ph) = (520_f32.min(width - 24.), (body_height + 44.).min(height - 24.));
        let side = height - ph < 220. && width >= 1024.;
        let limits = if side { (width - pw - 48., height - 80.) } else { (width - 64., (height - ph - 76.).max(100.)) };
        let center = if side { (limits.0 / 2. + 16., height / 2.) } else { (width / 2., limits.1 / 2. + 44.) };
        let room = if target.tool == "outpaint" { 1.5 } else { 1. };
        let fit = (limits.0 / w / frame.2.max(room)).min(limits.1 / h / frame.3.max(room));
        let scale = fit * self.studio.zoom;
        let (iw, ih) = (w * scale, h * scale);
        let (x, y) =
            (center.0 - iw * (frame.0 + frame.2 / 2.) + self.studio.pan.0, center.1 - ih * (frame.1 + frame.3 / 2.) + self.studio.pan.1);
        let base = if side {
            (width - pw - 16., (height - ph) / 2.)
        } else {
            (x + iw * (frame.0 + frame.2 / 2.) - pw / 2., y + ih * (frame.1 + frame.3) + 12.)
        };
        let base = (base.0.clamp(12., width - pw - 12.), base.1.clamp(12., height - ph - 12.));
        let offset = self.studio.panel.unwrap_or_default();
        let pos = ((base.0 + offset.0).clamp(12., width - pw - 12.), (base.1 + offset.1).clamp(12., height - ph - 12.));
        let panel = div()
            .id("photo-panel")
            .absolute()
            .left(px(pos.0))
            .top(px(pos.1))
            .w(px(pw))
            .max_h(px(ph))
            .v_flex()
            .occlude()
            .bg(p.surface)
            .rounded(px(16.))
            .shadow(p.popover())
            .child(
                div()
                    .h_flex()
                    .h(px(44.))
                    .px(px(8.))
                    .items_center()
                    .flex_none()
                    .child(
                        div()
                            .id("photo-grip")
                            .cursor(CursorStyle::OpenHand)
                            .h_full()
                            .flex_1()
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .pl(px(8.))
                            .child(icon("grip", 16, p.secondary))
                            .child(div().t_body_strong().child(t(label(target.tool))))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                                    this.focus.focus(window, cx);
                                    this.studio.drag =
                                        Some(((e.position.x.into(), e.position.y.into()), (pos.0 - base.0, pos.1 - base.1), false));
                                    cx.stop_propagation();
                                }),
                            ),
                    )
                    .when(target.tool == "marks", |d| d.children(self.enhancement_controls(cx)))
                    .child(tool("close-photo", "close", "common.close", false, p).on_click(cx.listener(|this, _, window, cx| {
                        this.close_photo(false, cx);
                        this.focus.focus(window, cx);
                    }))),
            )
            .child(div().id("photo-content").max_h(px(ph - 44.)).overflow_y_scroll().child(content));
        let zoom = div()
            .absolute()
            .top(px(10.))
            .right(px(16.))
            .h_flex()
            .items_center()
            .rounded(px(12.))
            .bg(p.surface)
            .shadow(p.tile())
            .child(tool("photo-fit", "fit", "canvas.hud.fitAll", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.studio.reset();
                cx.notify();
            })))
            .child(
                tool("photo-minus", "minus", "canvas.hud.zoomOut", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.photo_zoom(1. / 1.2, (0., 0.), (0., 0.), cx))),
            )
            .child(div().id("photo-actual").t_caption().cursor_pointer().child(format!("{:.0}%", scale * 100.)).on_click(cx.listener(
                move |this, _, _, cx| {
                    this.studio.zoom = 1. / fit;
                    this.studio.pan = (0., 0.);
                    cx.notify();
                },
            )))
            .child(
                tool("photo-plus", "plus", "canvas.hud.zoomIn", false, p)
                    .on_click(cx.listener(|this, _, _, cx| this.photo_zoom(1.2, (0., 0.), (0., 0.), cx))),
            );
        let photo = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(iw))
            .h(px(ih))
            .rounded(px(16.))
            .shadow(p.tile())
            .children(self.studio.image.clone().map(|image| img(image).size_full().rounded(px(16.)).object_fit(ObjectFit::Fill)))
            .when(!self.space, |d| d.children(layer));
        let rect = *self.boxes.get(&target.node)?;
        let original = (self.camera, self.scale, self.size);
        self.scale = iw / rect.w;
        self.camera = (x - rect.x * self.scale, y - rect.y * self.scale);
        self.size = (width, height);
        let scene = self.surface(p, cx);
        (self.camera, self.scale, self.size) = original;
        let blocked = self.studio.saving || !self.reshoot_pending.is_empty();
        let canvas = div()
            .id("photo-surface")
            .absolute()
            .inset_0()
            .occlude()
            .bg(p.background.opacity(0.69))
            .when(self.space, |d| d.cursor(CursorStyle::OpenHand))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.studio.drag = Some(((e.position.x.into(), e.position.y.into()), this.studio.pan, true));
                }),
            )
            .on_scroll(cx.listener(move |this, e: &ScrollEvent, window, cx| {
                let delta = e.delta.pixel_delta(window.line_height());
                if e.modifiers.control || e.modifiers.platform || matches!(e.delta, ScrollDelta::Lines(_)) {
                    this.photo_zoom((f32::from(delta.y) * 0.006).exp(), (e.position.x.into(), e.position.y.into()), center, cx);
                } else {
                    this.studio.pan.0 += f32::from(delta.x);
                    this.studio.pan.1 += f32::from(delta.y);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(move |this, e: &PinchEvent, _, cx| {
                this.photo_zoom(1. + e.delta, (e.position.x.into(), e.position.y.into()), center, cx)
            }))
            .child(photo);
        Some(
            div()
                .id("photo-studio")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .occlude()
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if let Some((start, origin, pan)) = this.studio.drag {
                        let next = (origin.0 + f32::from(e.position.x) - start.0, origin.1 + f32::from(e.position.y) - start.1);
                        if pan {
                            this.studio.pan = next;
                        } else {
                            this.studio.panel = Some(next);
                        }
                        cx.notify();
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.studio.drag = None))
                .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| this.studio.drag = None))
                .child(scene)
                .child(canvas)
                .child(zoom)
                .child(panel)
                .when(blocked, |d| d.child(div().absolute().inset_0().occlude().cursor(CursorStyle::Arrow)))
                .into_any_element(),
        )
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
        let Some(original) = original.filter(|_| self.owner() && !self.fetching && !self.studio.saving) else {
            if let Some(editor) = paint {
                editor.update(cx, |paint, cx| paint.reset_busy(cx));
            }
            toast::error(cx, t("canvas.history.conflict"));
            return;
        };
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
            work,
            move |this, done, saved, cx| {
                this.studio.saving = false;
                if let Some(editor) = paint {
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
