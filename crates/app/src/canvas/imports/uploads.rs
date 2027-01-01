//! 上传中的文件在本机占位。占位不进入 `nodes`，同步、撤销与复制都不包含它，放好后由沿用同一标识的素材节点接替

use super::*;
use image::{DynamicImage, ImageDecoder as _, ImageReader, metadata::Orientation};
use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Cursor, Seek},
    sync::Arc,
};

/// 每批同时上传的文件数
const PARALLEL: usize = 4;
const PREVIEW: u32 = 640;

/// 宽与高的像素数
type Size = (u32, u32);

enum State {
    Queued,
    Sending(watch::Receiver<u64>),
    Placing,
    Failed(String),
}

struct Placeholder {
    // 与正式节点同形，标识、次序与坐标在放入画布时沿用
    node: Value,
    file: Arc<UploadFile>,
    batch: u64,
    index: usize,
    asset: Option<String>,
    refused: Option<String>,
    state: State,
}

struct Batch {
    id: u64,
    target: Option<Target>,
    cast: bool,
    // 已在画布上的结果，按文件顺序
    links: BTreeMap<usize, Value>,
}

#[derive(Default)]
pub(super) struct Uploads {
    items: Vec<Placeholder>,
    batches: Vec<Batch>,
    boxes: HashMap<String, Rect>,
    previews: HashMap<String, Arc<RenderImage>>,
    next: u64,
}

impl Uploads {
    fn position(&self, id: &str) -> Option<usize> {
        self.items.iter().position(|item| key(&item.node) == id)
    }

    fn drop_preview(&mut self, id: &str, cx: &mut App) {
        if let Some(image) = self.previews.remove(id) {
            cx.drop_image(image, None);
        }
    }
}

trait Input: BufRead + Seek {}

impl<T: BufRead + Seek> Input for T {}

fn open(file: &UploadFile) -> std::io::Result<ImageReader<Box<dyn Input + '_>>> {
    let input: Box<dyn Input + '_> = match &file.source {
        UploadSource::Path(path) => Box::new(BufReader::new(std::fs::File::open(path)?)),
        UploadSource::Bytes(data) => Box::new(Cursor::new(data)),
    };
    ImageReader::new(input).with_guessed_format()
}

fn kind_of(file: &UploadFile) -> Option<&'static str> {
    match FileKind::of(&file.name, "")? {
        FileKind::Image => Some("image"),
        FileKind::Video => Some("video"),
        FileKind::Audio => Some("audio"),
        FileKind::Text => None,
    }
}

fn key_of(link: &Value) -> &str {
    link["node"].as_str().unwrap_or_default()
}

/// 画面按显示方向的宽高，读不出时占位按默认比例显示
fn dimensions(file: &UploadFile) -> Option<Size> {
    let size = match (kind_of(file)?, &file.source) {
        ("image", _) => {
            let mut decoder = open(file).ok()?.into_decoder().ok()?;
            let (w, h) = decoder.dimensions();
            match decoder.orientation().unwrap_or(Orientation::NoTransforms) {
                Orientation::Rotate90 | Orientation::Rotate270 | Orientation::Rotate90FlipH | Orientation::Rotate270FlipH => (h, w),
                _ => (w, h),
            }
        }
        ("video", UploadSource::Path(path)) => {
            let info = shotpoet_player::probe(&shotpoet_player::Source::path(path)).ok()?;
            (info.width, info.height)
        }
        _ => return None,
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

fn preview_of(file: &UploadFile) -> Option<Arc<RenderImage>> {
    let mut decoder = open(file).ok()?.into_decoder().ok()?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder).ok()?.thumbnail(PREVIEW, PREVIEW);
    image.apply_orientation(orientation);
    let mut image = image.into_rgba8();
    for pixel in image.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(image)])))
}

impl Imports {
    /// 占位参与自动排版，标识已在画布上的不重复计入
    pub(in crate::canvas) fn placeholders(&self, placed: &HashMap<String, usize>) -> Vec<Value> {
        self.uploads.items.iter().filter(|item| !placed.contains_key(key(&item.node))).map(|item| item.node.clone()).collect()
    }

    /// 从排版结果中取出占位的位置，画布上的节点不受影响
    pub(in crate::canvas) fn take_boxes(&mut self, waiting: &[Value], boxes: &mut HashMap<String, Rect>) {
        self.uploads.boxes = waiting.iter().filter_map(|node| boxes.remove_entry(key(node))).collect();
    }

    pub(in crate::canvas) fn occupied(&self) -> impl Iterator<Item = Rect> {
        self.uploads.boxes.values().copied()
    }

    /// 文件还在上传，离开画布前等它们结束
    pub(in crate::canvas) fn uploading(&self) -> bool {
        self.uploads.items.iter().any(|item| matches!(item.state, State::Queued | State::Sending(_)))
    }

    pub(in crate::canvas) fn holding(&self, id: &str) -> bool {
        self.uploads.items.iter().any(|item| key(&item.node) == id && !matches!(item.state, State::Failed(_)))
    }

    pub(in crate::canvas) fn preview(&self, id: &str) -> Option<Arc<RenderImage>> {
        self.uploads.previews.get(id).cloned()
    }

    /// 服务端拒绝放入画布时，把原因留给对应的占位
    pub(in crate::canvas) fn refuse(&mut self, id: &str, reason: &str) {
        if let Some(index) = self.uploads.position(id) {
            self.uploads.items[index].refused = Some(reason.to_owned());
        }
    }

    pub(in crate::canvas) fn clear(&mut self, cx: &mut App) {
        for (_, image) in self.uploads.previews.drain() {
            cx.drop_image(image, None);
        }
        *self = Self::default();
    }
}

impl Canvas {
    pub(super) fn upload_at(
        &mut self,
        mut files: Vec<UploadFile>,
        origin: XY,
        target: Option<Target>,
        wire: Option<edit::Landing>,
        cx: &mut Context<Self>,
    ) {
        if !self.can_import(cx) {
            return;
        }
        let count = files.len();
        files.retain(|file| kind_of(file).is_some());
        if files.len() < count {
            toast::error(cx, t("errors.library.uploadFormats"));
        }
        if files.is_empty() {
            return;
        }
        let epoch = self.access_epoch;
        self.panel = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = async move { files.into_iter().map(|file| (dimensions(&file), Arc::new(file))).collect::<Vec<_>>() };
            let files = cx.background_executor().spawn(read).await;
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch == epoch && this.can_import(cx) {
                    this.hold_places(files, origin, target, wire, cx);
                }
            });
        })
        .detach();
    }

    fn hold_places(
        &mut self,
        files: Vec<(Option<Size>, Arc<UploadFile>)>,
        origin: XY,
        target: Option<Target>,
        wire: Option<edit::Landing>,
        cx: &mut Context<Self>,
    ) {
        let parent = target.as_ref().and_then(|target| self.boxes.get(&target.key)).copied();
        let mut occupied = self.occupied_nodes();
        let held = self.imports.uploads.items.iter().map(|item| &item.node);
        let mut order = self.nodes.iter().chain(self.pending_nodes()).chain(held).filter_map(|n| n["order"].as_i64()).max().unwrap_or(0);
        let batch = self.imports.uploads.next;
        let cast = std::mem::take(&mut self.imports.cast);
        let mut items = vec![];
        let mut pictures = vec![];
        for (index, (size, file)) in files.into_iter().enumerate() {
            let Some(kind) = kind_of(&file) else { continue };
            order = order.saturating_add(1);
            let mut output = json!({"kind":kind});
            if let Some((w, h)) = size {
                output["width"] = json!(w);
                output["height"] = json!(h);
            }
            let mut node = json!({"key":new_key(),"kind":"asset","order":order,"inputs":[],"upload":{"kind":kind,"output":output}});
            if cast {
                node["name"] = json!(file.name.rsplit_once('.').map_or(file.name.as_str(), |(name, _)| name));
                node["category"] = json!("character");
            }
            if !self.auto {
                let spot = self.import_spot(Rect::from_node(&node), origin, parent, wire, index == 0, &occupied);
                node["x"] = json!(spot.x);
                node["y"] = json!(spot.y);
                occupied.push(spot);
            }
            if kind == "image" {
                pictures.push((key(&node).to_owned(), file.clone()));
            }
            items.push(Placeholder { node, file, batch, index, asset: None, refused: None, state: State::Queued });
        }
        let quiet = self.scripting();
        if let (Some((script, part)), Some(first)) = (self.imports.part.take(), items.first()) {
            self.inspector.record_part(&script, part, key(&first.node).to_owned());
        }
        let last = items.last().filter(|_| !quiet).map(|item| key(&item.node).to_owned());
        if target.is_none() && !quiet {
            self.select(vec![], cx);
        }
        let uploads = &mut self.imports.uploads;
        uploads.next += 1;
        uploads.batches.push(Batch { id: batch, target, cast, links: BTreeMap::new() });
        uploads.items.append(&mut items);
        self.relayout();
        if let Some(rect) = last.and_then(|id| self.imports.uploads.boxes.get(&id)).copied() {
            let before = (self.camera, self.scale);
            self.locate_node(rect);
            if before != (self.camera, self.scale) {
                self.viewport_changed(cx);
            }
        }
        self.read_previews(pictures, cx);
        self.pump_uploads(cx);
        cx.notify();
    }

    // 逐张读取，避免同时解码多张大图
    fn read_previews(&self, pictures: Vec<(String, Arc<UploadFile>)>, cx: &mut Context<Self>) {
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            for (id, file) in pictures {
                let image = cx.background_executor().spawn(async move { preview_of(&file) }).await;
                let kept = this.update(cx, |this, cx| {
                    if this.access_epoch != epoch {
                        return false;
                    }
                    if let Some(image) = image
                        && this.imports.uploads.position(&id).is_some()
                    {
                        this.imports.uploads.previews.insert(id, image);
                        cx.notify();
                    }
                    true
                });
                if !matches!(kept, Ok(true)) {
                    return;
                }
            }
        })
        .detach();
    }

    fn pump_uploads(&mut self, cx: &mut Context<Self>) {
        let mut sending: HashMap<u64, usize> = HashMap::new();
        for item in self.imports.uploads.items.iter().filter(|item| matches!(item.state, State::Sending(_))) {
            *sending.entry(item.batch).or_default() += 1;
        }
        let mut next = vec![];
        for item in &mut self.imports.uploads.items {
            let count = sending.entry(item.batch).or_default();
            if matches!(item.state, State::Queued) && *count < PARALLEL {
                *count += 1;
                let (progress, changes) = watch::channel(0);
                item.state = State::Sending(changes.clone());
                next.push((key(&item.node).to_owned(), item.file.clone(), progress, changes));
            }
        }
        let epoch = self.access_epoch;
        for (id, file, progress, mut changes) in next {
            cx.spawn(async move |this, cx| {
                while changes.changed().await.is_ok() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                    cx.background_executor().timer(Duration::from_millis(80)).await;
                }
            })
            .detach();
            let client = self.client(cx);
            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move {
                    check_media(&file).await?;
                    client
                        .upload_with_progress(&file, move |sent, size| {
                            let percent = (sent.saturating_mul(100) / size.max(1)).min(100);
                            progress.send_if_modified(|p| std::mem::replace(p, percent) != percent);
                        })
                        .await
                })
                .await;
                let _ = this.update(cx, |this, cx| {
                    if this.access_epoch != epoch {
                        return;
                    }
                    if !this.owner() || this.denied || this.client(cx).workspace_gone() {
                        this.imports.clear(cx);
                    } else {
                        let result = match result {
                            Ok(Ok(item)) => Ok(item),
                            Ok(Err(error)) => Err(translate_server(&error.to_string())),
                            Err(_) => Err(t("canvas.addTo.failed")),
                        };
                        this.upload_sent(&id, result, cx);
                    }
                    this.run_next(cx);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    fn upload_sent(&mut self, id: &str, result: Result<shotpoet_core::api::library::Upload, String>, cx: &mut Context<Self>) {
        let Some(index) = self.imports.uploads.position(id) else { return self.pump_uploads(cx) };
        match result {
            Ok(saved) => {
                self.save_uploaded(&saved, cx);
                self.imports.uploads.items[index].asset = Some(saved.output.id);
                self.place_upload(id, cx);
            }
            Err(reason) => {
                let item = &mut self.imports.uploads.items[index];
                let params = [("name", item.file.name.clone()), ("reason", reason.clone())];
                item.state = State::Failed(reason);
                toast::error(cx, t_with("library.upload.failedFile", &params));
            }
        }
        self.pump_uploads(cx);
    }

    fn place_upload(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(index) = self.imports.uploads.position(id) else { return };
        let Some(asset) = self.imports.uploads.items[index].asset.clone() else { return };
        // 同一文件在画布上只有一个素材节点
        if let Some(link) = self.placed_asset(&asset) {
            self.inspector.follow_part(id, key_of(&link));
            let uploads = &mut self.imports.uploads;
            let item = uploads.items.remove(index);
            if let Some(batch) = uploads.batches.iter_mut().find(|batch| batch.id == item.batch) {
                batch.links.insert(item.index, link);
            }
            uploads.drop_preview(id, cx);
            self.relayout();
            return;
        }
        let spot = self.imports.uploads.boxes.get(id).copied().filter(|_| !self.auto);
        let item = &mut self.imports.uploads.items[index];
        item.state = State::Placing;
        item.refused = None;
        let batch = item.batch;
        let mut node = json!({"key":id,"kind":"asset","asset":asset,"order":item.node["order"],"inputs":[]});
        for field in ["name", "category"] {
            if item.node[field].is_string() {
                node[field] = item.node[field].clone();
            }
        }
        if let Some(spot) = spot {
            node["x"] = json!(snap(spot.x));
            node["y"] = json!(snap(spot.y));
            if self.realtime()
                && let Some(frame) = self.frame_at(spot)
            {
                node["frame"] = json!(frame);
            }
        }
        self.send_upload(node, batch, cx);
    }

    /// 核对占位的去向：节点已在画布上时由它接替，写入失败时占位显示原因。整批结束后接入目标，没有目标且没有选择时选中新节点
    pub(super) fn settle_uploads(&mut self, cx: &mut Context<Self>) {
        if self.imports.uploads.batches.is_empty() {
            return;
        }
        let steady = !self.busy && !self.loading && !self.refresh_pending && !self.failed && self.pending_history.is_none();
        let saving: HashSet<String> = self.pending_nodes().map(|node| key(node).to_owned()).collect();
        let mut items = std::mem::take(&mut self.imports.uploads.items);
        let mut batches = std::mem::take(&mut self.imports.uploads.batches);
        let mut changed = false;
        items.retain_mut(|item| {
            let id = key(&item.node);
            if self.node(id).is_some() {
                if let Some(batch) = batches.iter_mut().find(|batch| batch.id == item.batch) {
                    batch.links.insert(item.index, json!({"node":id,"index":0}));
                }
                changed = true;
                return false;
            }
            if steady && matches!(item.state, State::Placing) && !saving.contains(id) {
                item.state = State::Failed(item.refused.take().unwrap_or_else(|| t("canvas.addTo.failed")));
                changed = true;
            }
            true
        });
        let mut added = vec![];
        for batch in &mut batches {
            if items.iter().any(|item| item.batch == batch.id && !matches!(item.state, State::Failed(_))) {
                continue;
            }
            let mut links: Vec<_> = std::mem::take(&mut batch.links).into_values().collect();
            if batch.cast {
                links.iter_mut().for_each(|link| link["role"] = json!("ref"));
            }
            if links.is_empty() {
                continue;
            }
            if let Some(target) = &batch.target {
                self.imports.ready.push(Attachment { target: target.clone(), links, mention: None, tries: 0 });
            } else {
                added.extend(links.iter().filter_map(|link| link["node"].as_str().map(str::to_owned)));
            }
            changed = true;
        }
        batches.retain(|batch| items.iter().any(|item| item.batch == batch.id));
        self.imports.uploads.items = items;
        self.imports.uploads.batches = batches;
        if !changed {
            return;
        }
        if self.drag.is_none() {
            self.relayout();
        }
        if self.selected.is_empty() && self.drag.is_none() {
            added.retain(|id| self.boxes.contains_key(id));
            self.selected = added;
        }
        cx.notify();
    }

    // 正式节点的图片读到之前沿用本机预览
    pub(in crate::canvas) fn trim_previews(&mut self, cx: &mut Context<Self>) {
        let done: Vec<_> = self
            .imports
            .uploads
            .previews
            .keys()
            .filter(|id| self.imports.uploads.position(id).is_none())
            .filter(|id| self.node(id).and_then(preview).is_none_or(|path| self.store.read(cx).image(path).is_some()))
            .cloned()
            .collect();
        for id in done {
            self.imports.uploads.drop_preview(&id, cx);
        }
    }

    fn retry_upload(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.can_import(cx) {
            return;
        }
        let Some(index) = self.imports.uploads.position(id) else { return };
        let item = &mut self.imports.uploads.items[index];
        if !matches!(item.state, State::Failed(_)) {
            return;
        }
        if item.asset.is_some() {
            self.place_upload(id, cx);
        } else {
            item.state = State::Queued;
        }
        self.pump_uploads(cx);
        self.run_next(cx);
        cx.notify();
    }

    fn remove_upload(&mut self, id: &str, cx: &mut Context<Self>) {
        let uploads = &mut self.imports.uploads;
        uploads.items.retain(|item| key(&item.node) != id);
        uploads.drop_preview(id, cx);
        self.relayout();
        self.run_next(cx);
        cx.notify();
    }

    pub(in crate::canvas) fn upload_cards(&self, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        self.imports.uploads.items.iter().filter_map(|item| self.upload_card(item, p, cx)).collect()
    }

    fn upload_card(&self, item: &Placeholder, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let id = key(&item.node);
        let rect = self.imports.uploads.boxes.get(id).filter(|_| self.node(id).is_none())?;
        let (x, y) = self.screen(rect.x, rect.y);
        let (mut w, mut h) = (rect.w * self.scale, rect.h * self.scale);
        let reason = if let State::Failed(reason) = &item.state { Some(reason) } else { None };
        // 缩小画布后仍能看清原因和按钮
        if reason.is_some() {
            (w, h) = (w.max(220.), h.max(132.));
        }
        if x + w < 0. || y + h < 0. || x > self.size.0 || y > self.size.1 + HEAD {
            return None;
        }
        let name = item.file.name.clone();
        let glyph = surface::node_icon(&item.node);
        let radius = px(self.card_radius((w, h)));
        let preview = self.imports.preview(id);
        let face = if let Some(reason) = reason {
            let (retry, remove) = (id.to_owned(), id.to_owned());
            div()
                .size_full()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(12.))
                .p(px(12.))
                .occlude()
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(div().w_full().text_center().t_small().text_color(p.warning).line_clamp(4).child(reason.clone()))
                .child(
                    div()
                        .h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .child(
                            button::outline(SharedString::from(format!("upload-retry-{id}")), t("common.retry"))
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| this.retry_upload(&retry, cx))),
                        )
                        .child(
                            button::outline(SharedString::from(format!("upload-remove-{id}")), t("canvas.remove.ok"))
                                .small()
                                .on_click(cx.listener(move |this, _, _, cx| this.remove_upload(&remove, cx))),
                        ),
                )
                .into_any_element()
        } else {
            let percent = match &item.state {
                State::Sending(progress) => Some(*progress.borrow()),
                State::Placing => Some(100),
                _ => None,
            };
            let dark = preview.is_some();
            div()
                .size_full()
                .relative()
                .children(preview.map(|image| img(image).object_fit(ObjectFit::Contain).size_full().rounded(radius)))
                .when(w >= 44. && h >= 28., |face| {
                    face.child(
                        div().absolute().inset_0().flex().items_center().justify_center().child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap(px(6.))
                                .rounded(px(8.))
                                .py(px(4.))
                                .px(px(8.))
                                .t_caption_strong()
                                .tabular()
                                .when(dark, |d| d.bg(p.overlay_image).text_color(p.on_image))
                                .when(!dark, |d| d.text_color(p.secondary))
                                .when(w >= 88., |d| d.child(icon("upload", 14, if dark { p.on_image } else { p.accent })))
                                .children(percent.map(|percent| format!("{percent}%"))),
                        ),
                    )
                })
                .into_any_element()
        };
        let failed = reason.is_some();
        let label = if failed { name } else { t_with("library.tile.uploading", &[("name", name)]) };
        Some(
            div()
                .id(SharedString::from(format!("upload-{id}")))
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(w))
                .h(px(h))
                .child(
                    div()
                        .size_full()
                        .rounded(radius)
                        .overflow_hidden()
                        .bg(p.surface)
                        .shadow(p.tile())
                        .when(failed, |d| d.border_2().border_color(p.warning))
                        .child(face),
                )
                .when(w > 52., |card| {
                    card.child(
                        div()
                            .absolute()
                            .top(px(-HEAD))
                            .w_full()
                            .h(px(HEAD))
                            .h_flex()
                            .px(px(2.))
                            .gap(px(6.))
                            .items_center()
                            .text_color(p.primary)
                            .t_caption_strong()
                            .child(icon(glyph, 16, p.tertiary))
                            .child(div().flex_1().min_w_0().truncate().child(label)),
                    )
                })
                .into_any_element(),
        )
    }
}
