//! 拖放、粘贴和资源库共用素材摆放规则。上传结束后核对目标节点，再接入指定的结果

use super::inspector::mentions::Pending;
use super::*;
use crate::store::chat::FileKind;
use shotpoet_core::api::library::{UploadFile, UploadSource};
use tokio::sync::watch;

pub(super) async fn check_media(file: &UploadFile) -> Result<(), Error> {
    let size = match &file.source {
        UploadSource::Path(path) => {
            let metadata = tokio::fs::metadata(path).await?;
            if !metadata.is_file() {
                return Err(Error::Server(t("errors.library.uploadFormats")));
            }
            metadata.len()
        }
        UploadSource::Bytes(data) => data.len() as u64,
    };
    let limit = if FileKind::of(&file.name, "") == Some(FileKind::Image) { FileKind::Image.limit() as u64 } else { 100 << 20 };
    if size == 0 {
        return Err(Error::Server(t("errors.agent.fileEmpty")));
    }
    if size > limit {
        return Err(Error::Server(t("errors.library.uploadSize")));
    }
    Ok(())
}

struct Progress {
    name: String,
    current: usize,
    total: usize,
    percent: u64,
}

#[derive(Clone, PartialEq)]
struct Target {
    key: String,
    state: Value,
    version: bool,
}

#[derive(Clone)]
pub(super) struct Attachment {
    target: Target,
    links: Vec<Value>,
    mention: Option<Box<Pending>>,
}

#[derive(Default)]
pub(super) struct Imports {
    picker: Option<Target>,
    pub(super) ready: Option<Attachment>,
    progress: Option<watch::Receiver<Progress>>,
}

impl Canvas {
    pub(super) fn can_import(&self, cx: &App) -> bool {
        self.owner() && !self.denied && !self.closing && !self.client(cx).workspace_gone()
    }

    /// 只有图片与文件交给附件入口，普通文本留给当前编辑器
    pub(super) fn pasted_files(&self, item: &ClipboardItem, cx: &mut App) -> Option<Vec<UploadFile>> {
        if !item.entries().iter().any(|entry| matches!(entry, ClipboardEntry::Image(_) | ClipboardEntry::ExternalPaths(_))) {
            return None;
        }
        if !self.can_import(cx) {
            if !self.owner() {
                toast::error(cx, t("canvas.share.ownerOnly"));
            }
            return Some(Vec::new());
        }
        let mut files = vec![];
        let mut error = None;
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let ext = match image.format() {
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Png => "png",
                        _ => {
                            error = Some("errors.library.uploadFormats");
                            continue;
                        }
                    };
                    if image.bytes().len() > FileKind::Image.limit() {
                        error = Some("errors.agent.imageTooLarge");
                        continue;
                    }
                    files.push(UploadFile::bytes(format!("canvas.{ext}"), image.bytes().to_vec()));
                }
                ClipboardEntry::ExternalPaths(paths) => files.extend(paths.paths().iter().map(UploadFile::path)),
                ClipboardEntry::String(_) => {}
            }
        }
        if let Some(message) = error {
            toast::error(cx, t(message));
        }
        Some(files)
    }

    pub(super) fn upload_progress(&self, p: Palette) -> Option<Div> {
        let progress = self.imports.progress.as_ref()?.borrow();
        let label = t_with("library.tile.uploading", &[("name", progress.name.clone())]);
        let width = self.visible_size().0;
        Some(
            div()
                .absolute()
                .left(px((width / 2. - 158.).max(72.)))
                .bottom(px(72.))
                .w(px(316.))
                .h_flex()
                .gap(px(10.))
                .items_center()
                .rounded(px(12.))
                .bg(p.surface)
                .shadow(p.popover())
                .py(px(10.))
                .px(px(12.))
                .t_small()
                .text_color(p.primary)
                .child(icon("upload", 16, p.accent))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(progress.total > 1, |d| d.child(format!("{}/{}", progress.current, progress.total)))
                .child(format!("{}%", progress.percent)),
        )
    }

    fn import_target(&self, id: &str) -> Option<Target> {
        self.input_target(id, false)
    }

    fn input_target(&self, id: &str, version: bool) -> Option<Target> {
        let node =
            self.node(id).filter(|node| if version { self.can_fork_version(node) } else { self.owner() && self.accepts_inputs(node) })?;
        let fields = self.copy_fields(node);
        let draft = &fields["draft"];
        let state = json!([
            node["kind"],
            node["generation"]["key"],
            fields["inputs"],
            draft["kind"],
            draft["model"],
            draft["audio"]["operation"],
            draft["videoEdit"]["operation"]
        ]);
        Some(Target { key: id.to_owned(), state, version })
    }

    pub(super) fn choosing_version_source(&self) -> bool {
        self.imports.picker.as_ref().is_some_and(|target| target.version)
    }

    pub(super) fn open_inputs(&mut self, version: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.wire_drop = None;
        let Some(target) = self.selected.first().and_then(|id| self.input_target(id, version)) else { return };
        self.imports.picker = Some(target);
        self.open_panel(Panel::Inputs, window, cx);
        if self.panel == Some(Panel::Inputs) {
            self.anchor = Some(((self.size.0 - self.inspector_width() - 334.).max(8.), 14.));
        }
    }

    pub(super) fn finish_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Inputs) {
            self.imports.picker = None;
        }
        let Some(Attachment { target, links, mention }) = self.imports.ready.take() else { return };
        if self.selected != [target.key.as_str()]
            || self.input_target(&target.key, target.version).as_ref() != Some(&target)
            || self.closing
        {
            toast::error(cx, t("canvas.wire.detached"));
            return;
        }
        if let Some(pending) = mention {
            let Some(link) = links.first() else { return toast::error(cx, t("canvas.wire.detached")) };
            self.finish_prompt_link(*pending, link, window, cx);
        } else if target.version {
            if let Some(link) = links.into_iter().next() {
                self.version_from(&target.key, link, cx);
            }
        } else {
            self.connect(&links, &target.key, window, cx);
        }
    }

    pub(super) fn pick_files(&mut self, for_input: bool, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.fetching {
            return;
        }
        let target = self.imports.picker.take().filter(|_| for_input);
        let wire = self.wire_drop.take().filter(|_| for_input);
        if for_input && target.is_none() {
            return;
        }
        let (x, y) = self.anchor.take().unwrap_or_else(|| self.center());
        let origin = self.world(x, y);
        let epoch = self.access_epoch;
        self.panel = None;
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: !target.as_ref().is_some_and(|t| t.version),
            prompt: Some(t("common.upload").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| {
                    if this.access_epoch == epoch {
                        this.upload_at(paths.into_iter().map(UploadFile::path).collect(), origin, target, wire, cx);
                    }
                });
            }
        })
        .detach();
    }

    pub(super) fn drop_files(&mut self, paths: &ExternalPaths, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.fetching {
            return;
        }
        let (x, y) = self.local(window.mouse_position());
        let point = self.world(x, y);
        let target = if x >= self.size.0 - self.inspector_width() && self.inspector_width() > 0. {
            self.selected.first().and_then(|id| self.import_target(id))
        } else {
            match (self.hit(point, false), self.selected.as_slice()) {
                (Some(id), _) => self.import_target(&id),
                (None, [id]) => self.import_target(id),
                _ => None,
            }
        };
        if let Some(target) = &target {
            self.select(vec![target.key.clone()], cx);
        }
        self.upload_at(paths.paths().iter().map(UploadFile::path).collect(), point, target, None, cx);
        cx.stop_propagation();
    }

    pub(super) fn upload_files(&mut self, files: Vec<UploadFile>, (x, y): XY, cx: &mut Context<Self>) {
        self.upload_at(files, self.world(x, y), None, None, cx);
    }

    pub(super) fn paste_input(&mut self, key: &str, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let Some(files) = self.pasted_files(item, cx) else { return false };
        if files.is_empty() {
            return true;
        }
        let Some(target) = self.import_target(key).filter(|_| self.selected == [key]) else {
            toast::error(cx, t("canvas.history.changed"));
            return true;
        };
        let (x, y) = self.center();
        self.upload_at(files, self.world(x, y), Some(target), None, cx);
        true
    }

    fn upload_at(
        &mut self,
        mut files: Vec<UploadFile>,
        origin: XY,
        target: Option<Target>,
        wire: Option<edit::Landing>,
        cx: &mut Context<Self>,
    ) {
        if self.fetching || !self.can_import(cx) {
            return;
        }
        let count = files.len();
        files.retain(|file| matches!(FileKind::of(&file.name, ""), Some(FileKind::Image | FileKind::Video | FileKind::Audio)));
        if files.len() < count {
            toast::error(cx, t("errors.library.uploadFormats"));
        }
        if files.is_empty() {
            return;
        }
        let epoch = self.access_epoch;
        self.fetching = true;
        self.panel = None;
        cx.notify();
        let total = files.len();
        let (progress, mut changes) = watch::channel(Progress { name: files[0].name.clone(), current: 1, total, percent: 0 });
        self.imports.progress = Some(changes.clone());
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
            let mut entries = vec![];
            for (index, file) in files.into_iter().enumerate() {
                let client = client.clone();
                let progress = progress.clone();
                let name = file.name.clone();
                progress.send_replace(Progress { name: name.clone(), current: index + 1, total, percent: 0 });
                let result = shotpoet_core::spawn(async move {
                    check_media(&file).await?;
                    client
                        .upload_with_progress(&file, move |sent, size| {
                            let percent = (sent.saturating_mul(100) / size.max(1)).min(100);
                            progress.send_if_modified(|p| std::mem::replace(&mut p.percent, percent) != percent);
                        })
                        .await
                })
                .await;
                if this
                    .update(cx, |this, cx| {
                        if !this.owner() || this.denied || this.access_epoch != epoch || this.client(cx).workspace_gone() {
                            return false;
                        }
                        match result {
                            Ok(Ok(item)) => {
                                this.save_uploaded(&item, cx);
                                entries.push(json!({"entry":{"kind":"asset","asset":item.output.id},"id":item.output.id,
                                "media":item.kind,"width":item.output.width,"height":item.output.height}));
                            }
                            Ok(Err(e)) => toast::error(
                                cx,
                                t_with("library.upload.failedFile", &[("name", name), ("reason", translate_server(&e.to_string()))]),
                            ),
                            Err(_) => toast::error(cx, t("canvas.addTo.failed")),
                        }
                        true
                    })
                    .ok()
                    != Some(true)
                {
                    break;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                this.fetching = false;
                this.imports.progress = None;
                if this.owner() && !this.denied && !this.client(cx).workspace_gone() {
                    this.import_media(entries, origin, target, wire, None, cx);
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn add_library_input(&mut self, value: &Value, cx: &mut Context<Self>) {
        let Some(target) = self.imports.picker.take() else { return };
        self.panel = None;
        self.anchor = None;
        if self.input_target(&target.key, target.version).as_ref() != Some(&target) {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        let (x, y) = self.center();
        let wire = self.wire_drop.take();
        self.import_media(vec![value.clone()], self.world(x, y), Some(target), wire, None, cx);
        cx.notify();
    }

    pub(super) fn import_prompt_item(&mut self, key: &str, value: &Value, mention: Pending, cx: &mut Context<Self>) {
        let Some(target) = self.import_target(key) else { return toast::error(cx, t("canvas.wire.detached")) };
        if let Some(link) = mention.existing_input(self) {
            self.imports.ready = Some(Attachment { target, links: vec![link.clone()], mention: Some(Box::new(mention)) });
            cx.notify();
            return;
        }
        let (x, y) = self.center();
        self.import_media(vec![value.clone()], self.world(x, y), Some(target), None, Some(Box::new(mention)), cx);
        cx.notify();
    }

    fn import_media(
        &mut self,
        entries: Vec<Value>,
        origin: XY,
        target: Option<Target>,
        wire: Option<edit::Landing>,
        mention: Option<Box<Pending>>,
        cx: &mut Context<Self>,
    ) {
        if !self.owner() || self.denied || entries.is_empty() {
            return;
        }
        let parent = target.as_ref().and_then(|t| self.boxes.get(&t.key)).copied();
        let mut occupied = self.occupied_nodes();
        let mut order = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        let mut nodes = vec![];
        let mut links = vec![];
        let mut seen = HashSet::new();
        for entry in entries {
            let Some(asset) = entry["id"].as_str().filter(|s| !s.is_empty()) else { continue };
            if !seen.insert(asset.to_owned()) {
                continue;
            }
            let existing = self.nodes.iter().find_map(|node| {
                if node["kind"] == "asset" && output(node)["id"] == asset {
                    Some((key(node), 0))
                } else {
                    array(&node["generation"]["outputs"]).iter().position(|o| o["id"] == asset).map(|i| (key(node), i))
                }
            });
            if let Some((node, index)) = existing {
                links.push(json!({"node":node,"index":index}));
                continue;
            }
            let mut item = entry["entry"].clone();
            order = order.saturating_add(1);
            item["key"] = json!(new_key());
            item["order"] = json!(order);
            item["inputs"] = json!([]);
            if !self.auto {
                let mut r = Rect::from_node(&json!({"kind":"asset","upload":{"kind":entry["media"],
                    "output":{"aspect":entry["aspect"],"width":entry["width"],"height":entry["height"]}}}));
                if let Some(wire) = wire {
                    r = wire.place(r);
                } else if let Some(parent) = parent {
                    (r.x, r.y) = (parent.x - r.w - 160., parent.y + (parent.h - r.h) * 0.5);
                } else {
                    (r.x, r.y) = (origin.0 - r.w * 0.5, origin.1 - r.h * 0.5);
                }
                let gap = (HEAD / self.scale).clamp(64., 160.);
                let pos = if wire.is_some() && nodes.is_empty() {
                    r
                } else {
                    layout::free_spot(r, occupied.iter().map(|rect| Rect { h: rect.h + gap, ..*rect }))
                };
                item["x"] = json!(pos.x);
                item["y"] = json!(pos.y);
                if self.realtime()
                    && let Some(frame) = self.frame_at(pos)
                {
                    item["frame"] = json!(frame);
                }
                occupied.push(pos);
            }
            links.push(json!({"node":item["key"],"index":item["chosen"].as_u64().unwrap_or(0)}));
            nodes.push(item);
        }
        self.flush_inspector(cx);
        if nodes.is_empty() {
            if let Some(target) = target {
                self.imports.ready = Some(Attachment { target, links, mention });
            } else if self.selected.is_empty() {
                self.select(links.iter().filter_map(|i| i["node"].as_str().map(str::to_owned)).collect(), cx);
                self.bring_into_view();
            }
        } else {
            let attachment = target.map(|target| Attachment { target, links, mention });
            self.send_import(nodes, attachment, cx);
        }
    }
}
