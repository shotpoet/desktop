//! 拖放、粘贴和资源库共用素材摆放规则。上传结束后核对目标节点，再接入指定的结果

mod uploads;

use super::inspector::{mentions::Pending, wiring::Link};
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
    tries: u8,
}

impl Attachment {
    /// 队友先改动了目标，或没有收到回执时，按最新内容再接一次
    pub(super) fn again(&self) -> Option<Self> {
        (self.tries < 3).then(|| Self { tries: self.tries + 1, ..self.clone() })
    }
}

#[derive(Default)]
pub(super) struct Imports {
    picker: Option<Target>,
    /// 下一批上传的第一张图片作为脚本里某个角色或场景的设定图
    part: Option<(String, String)>,
    /// 下一批上传为官方角色：以文件名命名，只作参考图
    cast: bool,
    pub(super) ready: Vec<Attachment>,
    uploads: uploads::Uploads,
}

impl Imports {
    pub(super) fn keep_for(&mut self, script: String, part: String) {
        self.part = Some((script, part));
    }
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
        self.tools.framing = None;
        let Some(target) = self.selected.first().and_then(|id| self.input_target(id, version)) else { return };
        self.imports.picker = Some(target);
        self.open_panel(Panel::Inputs, window, cx);
        if self.panel == Some(Panel::Inputs) {
            self.anchor = Some(((self.size.0 - self.inspector_width() - 334.).max(8.), 14.));
        }
    }

    /// 新建上游节点并接到选中的草稿
    pub(super) fn feed(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        let drop = self.wire_drop.take();
        let Some(target) = self.selected.first().and_then(|id| self.input_target(id, false)) else { return };
        let mut body = match kind {
            "text" => json!({"kind":"text","text":"","inputs":[]}),
            _ => self.continuation_draft(&[], kind, (kind == "audio").then(|| self.new_audio_operation()).flatten(), cx),
        };
        body["key"] = json!(new_key());
        if let Some(rect) = self.boxes.get(&target.key).copied() {
            let size = layout::NodeSizes::new(&self.nodes).rect(&body);
            let at = drop.unwrap_or(edit::Landing { point: (rect.x - 160., rect.y + rect.h / 2.), left: true }).place(size);
            self.anchor = Some(self.screen(at.x + at.w / 2., at.y + at.h / 2.));
        }
        let links = vec![edit::input(&body)];
        self.place(body, cx);
        self.imports.ready.push(Attachment { target, links, mention: None, tries: 0 });
    }

    /// 选择文件并作为选中节点的输入
    pub(super) fn upload_input(&mut self, cx: &mut Context<Self>) {
        self.wire_drop = None;
        let Some(target) = self.selected.first().and_then(|id| self.input_target(id, false)) else { return };
        self.imports.picker = Some(target);
        self.pick_files(true, cx);
    }

    /// 上传官方角色的图片，放在选中的草稿旁并接为参考图
    pub(super) fn cast_files(&mut self, files: Vec<UploadFile>, cx: &mut Context<Self>) {
        let Some(target) = self.selected.first().and_then(|id| self.input_target(id, false)) else { return };
        let (x, y) = self.center();
        self.imports.cast = true;
        self.upload_at(files, self.world(x, y), Some(target), None, cx);
    }

    pub(super) fn finish_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Inputs) {
            self.imports.picker = None;
        }
        for link in std::mem::take(&mut self.imports.ready) {
            if let Some(waiting) = self.attach(link, Some(&mut *window), cx) {
                self.imports.ready.push(waiting);
            }
        }
        self.trim_previews(cx);
    }

    /// 每次读写结束后核对占位，并接入不在检查器中的草稿。离开画布前全部接完，写不进的素材保留为独立节点
    pub(super) fn settle_imports(&mut self, cx: &mut Context<Self>) {
        self.settle_uploads(cx);
        for link in std::mem::take(&mut self.imports.ready) {
            let direct = self.closing || self.saves_directly(&link);
            if self.busy || !self.writes.is_empty() || !direct {
                self.imports.ready.push(link);
            } else if let Some(waiting) = self.attach(link, None, cx) {
                if self.closing {
                    toast::error(cx, t("canvas.wire.detached"));
                } else {
                    self.imports.ready.push(waiting);
                }
            }
        }
    }

    fn saves_directly(&self, link: &Attachment) -> bool {
        link.mention.is_none()
            && !link.target.version
            && self.selected != [link.target.key.as_str()]
            && self.node(&link.target.key).is_none_or(|node| node["kind"] == "draft")
    }

    // 目标仍被选中时写入检查器，选中了别的节点时按标识写入，不改变选择。目标还有未保存的编辑时返回原请求，稍后再接
    fn attach(&mut self, link: Attachment, window: Option<&mut Window>, cx: &mut Context<Self>) -> Option<Attachment> {
        let target = &link.target;
        let selected = self.selected == [target.key.as_str()];
        // 新建的上游节点还在保存时稍后再接
        if !self.closing
            && (self.busy || !self.writes.is_empty())
            && link.links.iter().any(|input| self.node(input["node"].as_str().unwrap_or_default()).is_none())
        {
            return Some(link);
        }
        if link.mention.is_some() || target.version {
            let current = selected && !self.closing && self.input_target(&target.key, target.version).as_ref() == Some(target);
            let (Some(window), Some(first)) = (window.filter(|_| current), link.links.first()) else {
                toast::error(cx, t("canvas.wire.detached"));
                return None;
            };
            if let Some(pending) = link.mention {
                self.finish_prompt_link(*pending, first, window, cx);
            } else {
                self.version_from(&target.key, first.clone(), cx);
            }
            return None;
        }
        if !self.owner() || !self.node(&target.key).is_some_and(|node| self.accepts_inputs(node)) {
            toast::error(cx, t("canvas.wire.detached"));
            return None;
        }
        if selected
            && !self.closing
            && let Some(window) = window
        {
            if self.input_blocked(&target.key, cx) {
                return Some(link);
            }
            self.connect(&link.links, &target.key, window, cx);
            return None;
        }
        if self.busy || !self.writes.is_empty() || (!self.closing && (self.loading || self.refresh_pending || self.failed)) {
            return Some(link);
        }
        match self.link_unselected(&link.links, &target.key, window, cx) {
            Ok(Link::Wait) => return Some(link),
            Ok(Link::Kept) => {}
            Ok(Link::Save(patch)) => self.send_link(patch, link, cx),
            Err(message) => toast::error(cx, message),
        }
        None
    }

    pub(super) fn pick_files(&mut self, for_input: bool, cx: &mut Context<Self>) {
        if !self.can_import(cx) {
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
        if !self.can_import(cx) {
            if !self.owner() {
                toast::error(cx, t("canvas.share.ownerOnly"));
            }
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
            self.imports.ready.push(Attachment { target, links: vec![link.clone()], mention: Some(Box::new(mention)), tries: 0 });
            cx.notify();
            return;
        }
        let (x, y) = self.center();
        self.import_media(vec![value.clone()], self.world(x, y), Some(target), None, Some(Box::new(mention)), cx);
        cx.notify();
    }

    // 本次会话里已在画布上或正在放入画布的同一项
    fn placed_asset(&self, asset: &str) -> Option<Value> {
        self.nodes
            .iter()
            .find_map(|node| {
                if node["kind"] == "asset" && output(node)["id"] == asset {
                    return Some(json!({"node":key(node),"index":0}));
                }
                let index = array(&node["generation"]["outputs"]).iter().position(|o| o["id"] == asset)?;
                Some(json!({"node":key(node),"index":index}))
            })
            .or_else(|| {
                let node = self.pending_nodes().find(|node| node["kind"] == "asset" && node["asset"] == asset)?;
                Some(json!({"node":key(node),"index":0}))
            })
    }

    // 有目标时放在它左侧，从连线拖出时放在松手处，其余以指定位置为中心，并避开已占用的位置
    fn import_spot(
        &self,
        size: Rect,
        origin: XY,
        parent: Option<Rect>,
        wire: Option<edit::Landing>,
        first: bool,
        occupied: &[Rect],
    ) -> Rect {
        let rect = if let Some(wire) = wire {
            wire.place(size)
        } else if let Some(parent) = parent {
            Rect { x: parent.x - size.w - 160., y: parent.y + (parent.h - size.h) * 0.5, ..size }
        } else {
            Rect { x: origin.0 - size.w * 0.5, y: origin.1 - size.h * 0.5, ..size }
        };
        if wire.is_some() && first {
            return rect;
        }
        let gap = (HEAD / self.scale).clamp(64., 160.);
        layout::free_spot(rect, occupied.iter().map(|rect| Rect { h: rect.h + gap, ..*rect }))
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
            if let Some(link) = self.placed_asset(asset) {
                links.push(link);
                continue;
            }
            let mut item = entry["entry"].clone();
            order = order.saturating_add(1);
            item["key"] = json!(new_key());
            item["order"] = json!(order);
            item["inputs"] = json!([]);
            if !self.auto {
                let size = Rect::from_node(&json!({"kind":"asset","upload":{"kind":entry["media"],
                    "output":{"aspect":entry["aspect"],"width":entry["width"],"height":entry["height"]}}}));
                let pos = self.import_spot(size, origin, parent, wire, nodes.is_empty(), &occupied);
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
                self.imports.ready.push(Attachment { target, links, mention, tries: 0 });
            } else if self.selected.is_empty() {
                self.select(links.iter().filter_map(|i| i["node"].as_str().map(str::to_owned)).collect(), cx);
                self.bring_into_view();
            }
        } else {
            let attachment = target.map(|target| Attachment { target, links, mention, tries: 0 });
            self.send_import(nodes, attachment, cx);
        }
    }
}
