//! 生成结果和上传素材的截取、收藏、下载与同类替换

use super::*;
use shotpoet_core::api::library::{Upload, UploadFile};

mod asset;
mod download;
mod extract;
mod replacement;
mod slots;
mod tasks;
mod video;

pub(super) use asset::Asset;
pub(super) use extract::{Derivative, Placement};
pub(super) use replacement::{Redirect, Replacement};
pub(super) use slots::{Op, Slots};
pub(super) use tasks::{Scope, member_limit};
pub(super) use video::erase::EraseState;

fn ready(node: &Value) -> bool {
    let out = output(node);
    out["status"] == "succeeded" && out["deletedAt"].is_null() && out["id"].is_string()
}

fn replaceable(node: &Value) -> bool {
    match node["kind"].as_str() {
        Some("draft") => {
            matches!(node["draft"]["kind"].as_str(), Some("image" | "video"))
                && node["draft"]["videoEdit"].is_null()
                && node["draft"]["audio"].is_null()
        }
        Some("asset") => output(node)["pending"] != true && ready(node),
        Some("generation") => !key(&node["generation"]).is_empty() && node["generation"]["sending"] != true && !inspector::running(node),
        _ => false,
    }
}

fn basename(node: &Value) -> String {
    let out = output(node);
    let name = out["title"].as_str().filter(|title| !title.is_empty()).unwrap_or_else(|| out["id"].as_str().unwrap_or_default());
    let name = name.replace(['/', '\\', ':'], " ");
    let name = name
        .rsplit_once('.')
        .filter(|(_, ext)| {
            matches!(ext.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "webp" | "mp4" | "webm" | "mov" | "mp3" | "ogg" | "wav")
        })
        .map_or(name.as_str(), |(stem, _)| stem);
    name.trim().chars().take(120).collect()
}

impl Canvas {
    pub(super) fn existing_label(&self, node: &Value, cx: &App) -> Option<&'static str> {
        if node["kind"] != "draft" || !self.realtime() || !self.can_import(cx) || !replaceable(node) {
            return None;
        }
        Some(if media(node) == "video" { "canvas.draft.existing.video" } else { "canvas.draft.existing.image" })
    }

    pub(super) fn media_tools(&self, node: &Value, window: &Window, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(label) = self.existing_label(node, cx) {
            return Some(
                div()
                    .px(px(16.))
                    .pb(px(6.))
                    .flex_none()
                    .child(
                        button::outline("draft-existing", t(label))
                            .small()
                            .icon("replace")
                            .busy(self.slots.held(key(node), Op::Replace))
                            .disabled(self.busy || self.in_run(key(node)))
                            .on_click(cx.listener(|this, _, window, cx| this.start_replace(window, cx))),
                    )
                    .into_any_element(),
            );
        }
        if !self.owner() || !matches!(node["kind"].as_str(), Some("asset" | "generation")) {
            return None;
        }
        if let Some(asset) = Asset::selected(self).filter(|asset| asset.node == key(node)) {
            return Some(self.output_tools(node, asset, window, cx));
        }
        if !self.can_import(cx) || !self.replace_target().is_some_and(|target| key(target) == key(node)) {
            return None;
        }
        Some(
            div()
                .px(px(16.))
                .pb(px(6.))
                .flex_none()
                .child(
                    tool("media-replace", "replace", "canvas.node.replace", false, p)
                        .on_click(cx.listener(|this, _, window, cx| this.start_replace(window, cx))),
                )
                .into_any_element(),
        )
    }

    pub(super) fn can_replace(&self, node: &Value) -> bool {
        replaceable(node)
            && !self.denied
            && !self.failed
            && (node["kind"] != "draft" || self.realtime())
            && !self.in_run(key(node))
            && !self.slots.on(key(node))
    }

    pub(super) fn replace_target(&self) -> Option<&Value> {
        if !self.owner() || self.denied || self.failed || self.selected.len() != 1 {
            return None;
        }
        let node = self.node(&self.selected[0])?;
        (replaceable(node) && (node["kind"] != "draft" || self.realtime()) && self.boxes.contains_key(key(node)) && !self.in_run(key(node)))
            .then_some(node)
    }
}

/// 本机原件或按需下载的视频，临时文件随最后一个引用释放
pub(super) struct VideoFile {
    dir: std::path::PathBuf,
    pub(super) path: std::path::PathBuf,
}

/// 对来源的引用固定到所选输出。异步处理期间节点可能换过版本或被替换
#[derive(Clone)]
pub(super) struct Original {
    pub(super) node: String,
    output: String,
    index: usize,
    generation: Value,
    file: Value,
    pub(super) name: String,
    url: String,
    /// 宫格切分的列数，其他处理为 0
    pub(super) columns: usize,
}

fn asset_rect(asset: &Upload) -> Rect {
    let output = json!({"width":asset.output.width,"height":asset.output.height});
    Rect::from_node(&json!({"kind":"asset","upload":{"kind":asset.kind,"output":output}}))
}

impl Original {
    pub(super) fn video(node: &Value) -> Option<Self> {
        let out = output(node);
        let url = out["video"].as_str().or_else(|| if media(node) == "video" { out["file"].as_str() } else { None })?;
        Self::new(node, url)
    }

    pub(super) fn picture(node: &Value) -> Option<Self> {
        let out = output(node);
        if media(node) != "image" {
            return None;
        }
        Self::new(node, out["file"].as_str().or_else(|| out["image"].as_str())?)
    }

    fn new(node: &Value, url: &str) -> Option<Self> {
        if !layout::output_ready(output(node)) || !url.starts_with("/api/") {
            return None;
        }
        let out = output(node);
        let index = layout::output_index(node);
        Some(Self {
            node: key(node).to_owned(),
            output: out["id"].as_str()?.to_owned(),
            index,
            generation: node["generation"]["key"].clone(),
            file: out["file"].clone(),
            name: basename(node),
            url: url.to_owned(),
            columns: 0,
        })
    }

    pub(super) fn matches(&self, node: &Value) -> bool {
        let out = output(node);
        let url = match media(node) {
            "video" => out["video"].as_str().or_else(|| out["file"].as_str()),
            "image" => out["file"].as_str().or_else(|| out["image"].as_str()),
            _ => None,
        };
        key(node) == self.node
            && node["generation"]["key"] == self.generation
            && layout::output_index(node) == self.index
            && layout::output_ready(out)
            && out["id"] == self.output
            && out["file"] == self.file
            && url == Some(self.url.as_str())
    }

    fn present(&self, canvas: &Canvas) -> bool {
        canvas.owner()
            && !canvas.in_run(&self.node)
            && canvas.boxes.contains_key(&self.node)
            && canvas.node(&self.node).is_some_and(|node| self.matches(node))
    }

    pub(super) async fn load(
        &self,
        client: &shotpoet_core::api::Client,
        workspace: Option<std::sync::Arc<shotpoet_local::Workspace>>,
    ) -> Option<std::sync::Arc<Image>> {
        if client.is_canvas_guest() || client.workspace_gone() {
            return None;
        }
        if let Some(workspace) = workspace
            && let Ok(Some(path)) = workspace.locate(&self.output, None).await
            && let Ok(data) = tokio::fs::read(path).await
            && let Some(image) = crate::images::decode(data, None)
        {
            return Some(image);
        }
        let (data, kind) = client.bytes(&self.url).await.ok()?;
        crate::images::decode(data, kind.as_deref())
    }
}

impl Canvas {
    pub(super) fn save_uploaded(&self, upload: &Upload, cx: &App) {
        use shotpoet_core::api::library::MediaKind;
        if !self.owner() {
            return;
        }
        let store = self.store.read(cx);
        if let (Some(local), Some(root), Some(file)) = (&store.local, &store.root, &upload.output.file) {
            let kind = match upload.kind {
                MediaKind::Audio => "audio",
                MediaKind::Video => "video",
                MediaKind::Image => "image",
            };
            local.saver.save_copy(root.clone(), self.name.clone(), upload.output.id.clone(), kind.to_owned(), file.clone());
        }
    }

    pub(super) fn extracted_nodes(&self, original: &Original, assets: Vec<Upload>, reference: bool, cx: &mut Context<Self>) -> Vec<Value> {
        if !self.owner() || assets.is_empty() {
            return vec![];
        }
        for asset in &assets {
            self.save_uploaded(asset, cx);
        }
        if !original.present(self) {
            toast::error(cx, t("canvas.extract.detached"));
            return vec![];
        }
        self.derived_nodes(&original.node, original.index, assets, reference, cx)
    }

    /// 切分出的图片按原来的行列放进一个新画框，画框在来源右侧的空位
    pub(super) fn sheet_nodes(
        &self,
        original: &Original,
        cells: &[usize],
        assets: Vec<Upload>,
        cx: &mut Context<Self>,
    ) -> (Vec<Value>, Vec<Value>) {
        let sizes: Vec<_> = assets.iter().map(asset_rect).map(|r| (r.w, r.h)).collect();
        let mut nodes = self.extracted_nodes(original, assets, false, cx);
        if nodes.len() < 2 || nodes.len() != cells.len() {
            return (nodes, vec![]);
        }
        let Some(source) = self.node(&original.node) else { return (vec![], vec![]) };
        const GAP: f32 = 24.;
        let (w, h) = sizes.iter().fold((0_f32, 0_f32), |(w, h), size| (w.max(size.0), h.max(size.1)));
        let places: Vec<_> = cells.iter().map(|cell| (cell % original.columns, cell / original.columns)).collect();
        let left = places.iter().map(|place| place.0).min().unwrap_or_default();
        let top = places.iter().map(|place| place.1).min().unwrap_or_default();
        let boxes: Vec<_> = places
            .iter()
            .zip(&sizes)
            .map(|(&(column, row), &(w0, h0))| Rect {
                x: (column - left) as f32 * (w + GAP),
                y: (row - top) as f32 * (h + HEAD + GAP * 2.),
                w: w0,
                h: h0,
            })
            .collect();
        let area = boxes.iter().copied().reduce(Rect::union).unwrap_or_default().around();
        let home = source["frame"].as_str().and_then(|id| self.frame_boxes.get(id));
        let origin = home.or_else(|| self.boxes.get(&original.node)).copied().unwrap_or_else(|| Rect::from_node(source));
        // 画框上方留出标题的位置
        const TITLE: f32 = 80.;
        let start = Rect { x: origin.x + origin.w + 160., y: origin.y - TITLE, w: area.w, h: area.h + TITLE };
        let taken = self
            .occupied_nodes()
            .into_iter()
            .chain(self.frame_boxes.values().copied())
            .chain(self.pending_frames().map(manage::frames::bounds));
        let spot = layout::free_spot(start, taken);
        let spot = Rect { y: spot.y + TITLE, ..spot };
        let id = new_key();
        for (node, cell) in nodes.iter_mut().zip(&boxes) {
            node["frame"] = json!(id);
            if !self.auto {
                node["x"] = json!((spot.x + cell.x - area.x).round());
                node["y"] = json!((spot.y + cell.y - area.y).round());
            }
        }
        let number = self.frames.len() + self.pending_frames().count();
        let frame = json!({"key":id,"title":t_with("canvas.frames.sheetTitle", &[("name", edit::title(source))]),"color":number % 7,
            "collapsed":false,"locked":false,"x":spot.x,"y":spot.y,"w":area.w.round(),"h":area.h.round()});
        (nodes, vec![frame])
    }

    fn derived_nodes(&self, id: &str, index: usize, assets: Vec<Upload>, reference: bool, cx: &mut Context<Self>) -> Vec<Value> {
        let Some(source) = self.node(id) else { return vec![] };
        let role = if source["kind"] == "text" {
            "prompt"
        } else if source["kind"] == "asset" && output(source)["video"].is_string() {
            "video"
        } else {
            "ref"
        };
        let frame = source["frame"]
            .as_str()
            .filter(|id| self.frames.iter().any(|f| key(f) == *id && f["locked"] != true && f["collapsed"] != true));
        let origin = self.boxes.get(id).copied().unwrap_or_else(|| Rect::from_node(source));
        let mut placed = self.occupied_nodes();
        let mut order = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        let mut nodes = Vec::with_capacity(assets.len());
        for asset in assets {
            order = order.saturating_add(1);
            let mut node = json!({"key":new_key(),"kind":"asset","asset":asset.output.id,"order":order,
                "inputs":[{"node":id,"role":role,"index":index}]});
            if let Some(frame) = frame {
                node["frame"] = json!(frame);
            }
            if !self.auto {
                let mut rect = asset_rect(&asset);
                rect.x = snap(origin.x + origin.w + 160.);
                rect.y = snap(origin.y);
                while let Some(previous) = placed.iter().find(|r| r.overlaps(rect.around())) {
                    rect.y = snap(previous.y + previous.h + 100.);
                }
                node["x"] = json!(rect.x);
                node["y"] = json!(rect.y);
                placed.push(rect);
            }
            nodes.push(node);
        }
        if reference && nodes.len() == 1 {
            let mut draft = json!({"key":new_key(),"kind":"draft","order":order.saturating_add(1),"draft":self.default_draft("image",cx),
                "inputs":[{"node":nodes[0]["key"],"role":"ref","index":0}]});
            self.normalize_draft(&mut draft, cx);
            if let Some(frame) = frame {
                draft["frame"] = json!(frame);
            }
            if !self.auto
                && let Some(last) = placed.last()
            {
                let start = Rect { x: snap(last.x + last.w + 160.), y: last.y, ..Rect::from_node(&draft) };
                let rect = layout::free_spot(start, placed.into_iter());
                draft["x"] = json!(rect.x);
                draft["y"] = json!(rect.y);
            }
            nodes.push(draft);
        }
        nodes
    }
}
