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
    tool: &'static str,
}

struct Pin {
    index: u64,
    chosen: Value,
    generation: Value,
}

#[derive(Clone)]
enum Editor {
    Marks(Entity<marks::Marks>),
    Paint(Entity<repaint::Repaint>),
    Camera(Entity<angle::Camera>),
}

#[derive(Default)]
pub(super) struct Studio {
    quote: Value,
    quoting: Option<Task<()>>,
    quote_failed: bool,
    review: Option<refine::Review>,
    camera_settings: Value,
    active: Option<Target>,
    pin: Option<Pin>,
    editors: HashMap<Target, Editor>,
    image: Option<Arc<Image>>,
    saving: bool,
    panel: Option<XY>,
    drag: Option<(XY, XY, bool)>,
    zoom: f32,
    pan: XY,
}

impl Studio {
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
                        for editor in this.studio.editors.values() {
                            if let Editor::Paint(paint) = editor {
                                paint.update(cx, |s, cx| s.update_quote(&quote, cx));
                            }
                        }
                        if let Some(form) = &mut this.studio.review {
                            form.select_defaults(&quote);
                        }
                        this.studio.quote = quote;
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => this.studio.quote_failed = true,
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn photo_tools(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let out = output(node);
        if !self.owner()
            || !matches!(media(node), "image" | "video")
            || !out["id"].is_string()
            || out["status"] != "succeeded"
            || !out["deletedAt"].is_null()
        {
            return None;
        }
        let mut tools = div().h_flex().flex_none().gap(px(6.)).px(px(16.)).pb(px(6.));
        if !self.locked(node) {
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
        let node = self.node(id)?;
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
        if let Some(pin) = &self.studio.pin
            && (node["generation"]["key"] != pin.generation || node["chosen"] != pin.chosen)
        {
            return None;
        }
        refine::selected(node, self.studio.pin.as_ref().map(|p| p.index)).filter(|out| out["id"] == target.file)
    }

    fn open_photo(&mut self, mode: &'static str, index: Option<u64>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.fetching || self.studio.saving || self.studio.active() || self.closing {
            return;
        }
        let Some(mut node) = self.selected.first().and_then(|id| self.node(id)).cloned() else { return };
        if refine::selected(&node, index).is_none() {
            return;
        }
        let pin = index.map(|index| Pin { index, chosen: node["chosen"].clone(), generation: node["generation"]["key"].clone() });
        // 卡片可以指定非主图。仅调整编辑器读取的副本，画布与队友的选用结果保持不变
        if let Some(index) = index
            && node["kind"] == "generation"
        {
            node["chosen"] = json!(index);
        }
        let out = output(&node);
        let Some(file) = out["id"].as_str() else { return };
        let Some(original) = Original::picture(&node) else {
            toast::error(cx, t("canvas.picture.failed"));
            return;
        };
        let target = Target { node: key(&node).to_owned(), file: file.to_owned(), tool: mode };
        self.flush_inspector(cx);
        self.pause_cut(cx);
        self.focus.focus(window, cx);
        self.panel = None;
        self.anchor = None;
        self.studio.reset();
        self.studio.pin = pin;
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
                cx.subscribe(&camera, |this, _, event: &angle::Reshoot, cx| this.reshoot(event, cx)).detach();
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
                    let index = this.studio.pin.as_ref().map(|p| p.index);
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
        if let Some(Editor::Marks(editor)) = self.studio.editor() {
            editor.update(cx, |s, cx| s.close(cx));
        }
        self.studio.review = None;
        self.studio.pin = None;
        if let Some(target) = self.studio.active.take()
            && done
        {
            self.studio.editors.remove(&target);
        }
        self.studio.image = None;
        self.studio.reset();
        cx.notify();
    }

    pub(super) fn sync_photo(&mut self) {
        if !self.owner() {
            self.studio.review = None;
        }
        if !self.owner() || self.studio.active.as_ref().is_some_and(|t| self.photo_output(t).is_none() || !self.boxes.contains_key(&t.node))
        {
            if let Some(active) = self.studio.active.as_ref().filter(|t| t.tool == "marks") {
                self.studio.editors.remove(active);
            }
            self.studio.active = None;
            self.studio.pin = None;
            self.studio.image = None;
            self.studio.reset();
        }
        let nodes = &self.nodes;
        let owner = self.owner();
        self.studio.editors.retain(|target, _| {
            owner
                && nodes.iter().any(|n| {
                    key(n) == target.node
                        && (output(n)["id"] == target.file
                            || array(&n["generation"]["outputs"])
                                .iter()
                                .any(|item| item["id"] == target.file && item["deletedAt"].is_null()))
                })
        });
    }

    fn receive_refinement(&mut self, reply: &Value, node: &str, cx: &mut Context<Self>) -> bool {
        if !self.record_media_result(reply, cx) {
            return false;
        }
        self.close_photo(true, cx);
        self.place_refinement(&reply["generation"], node, cx);
        true
    }

    fn refine(&mut self, paint: Entity<repaint::Repaint>, event: &repaint::Submit, cx: &mut Context<Self>) {
        let Some(target) = self.studio.active.clone() else { return };
        if self.studio.saving {
            return;
        }
        if !self.owner() || self.photo_output(&target).is_none() {
            paint.update(cx, |paint, cx| paint.reset_busy(cx));
            toast::error(cx, t("canvas.run.reason.changed"));
            return;
        }
        let Some(image) = self.studio.image.clone() else {
            paint.update(cx, |paint, cx| paint.reset_busy(cx));
            toast::error(cx, t("canvas.picture.failed"));
            return;
        };
        self.studio.saving = true;
        let mut body = event.body.clone();
        body["requestId"] = json!(format!("{}-{}", self.client_key, new_key()));
        let prepare = event.prepare.clone();
        let client = self.store.read(cx).client.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let files = tokio::task::spawn_blocking(move || prepare.files(&image.bytes))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or_else(|| Error::Server(t("canvas.picture.failed")))?;
                client.canvas_refine(&body, &files).await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.studio.saving = false;
                if !this.owner() {
                    return;
                }
                if let Ok(Ok(ref reply)) = result
                    && this.receive_refinement(reply, &target.node, cx)
                {
                    this.studio.editors.remove(&target);
                } else {
                    paint.update(cx, |paint, cx| paint.reset_busy(cx));
                    let message = match result {
                        Ok(Err(Error::Unauthorized)) => {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                            return;
                        }
                        Ok(Err(e)) if !e.to_string().is_empty() => translate_server(&e.to_string()),
                        _ => t("canvas.picture.failed"),
                    };
                    toast::error(cx, message);
                    this.fetch_refinement(cx);
                }
                cx.notify();
            });
        })
        .detach();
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
                .and_then(|target| self.node(&target.node).filter(|node| output(node)["id"] == target.file))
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
        self.fetching = true;
        self.studio.saving = paint.is_some();
        let image = paint.as_ref().and_then(|_| self.studio.image.clone());
        let source = original.clone();
        let workspace = self.store.read(cx).local.as_ref().map(|local| local.workspace.clone());
        let client = self.client(cx);
        let reader = client.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let files = shotpoet_core::spawn(async move {
                let image = match image {
                    Some(image) => image,
                    None => source.load(&reader, workspace).await?,
                };
                tokio::task::spawn_blocking(move || action.files(&image.bytes, &source.name)).await.ok()?.ok()
            })
            .await;
            let mut assets = vec![];
            let mut error = None;
            match files {
                Ok(Some(files)) if this.update(cx, |this, _| original.present(this)).unwrap_or(false) => {
                    let results = shotpoet_core::spawn(async move {
                        use futures::{StreamExt, stream};
                        stream::iter(files)
                            .map(|file| {
                                let client = client.clone();
                                async move { client.upload(&file).await }
                            })
                            .buffered(3)
                            .collect::<Vec<_>>()
                            .await
                    })
                    .await;
                    if let Ok(results) = results {
                        for result in results {
                            match result {
                                Ok(upload) => assets.push(upload),
                                Err(e) => {
                                    error.get_or_insert_with(|| translate_server(&e.to_string()));
                                }
                            }
                        }
                    } else {
                        error = Some(t("canvas.addTo.failed"));
                    }
                }
                Ok(Some(_)) => error = Some(t("canvas.history.conflict")),
                _ => error = Some(t("canvas.picture.failed")),
            }
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                this.studio.saving = false;
                if let Some(editor) = paint {
                    editor.update(cx, |paint, cx| paint.reset_busy(cx));
                    if !assets.is_empty() && matches!(this.studio.editor(), Some(Editor::Paint(current)) if current == editor) {
                        this.close_photo(true, cx);
                    }
                }
                if let Some(message) = error {
                    toast::error(cx, message);
                }
                this.add_extracted(original, assets, cx);
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
