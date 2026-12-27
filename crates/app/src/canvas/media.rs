//! 生成结果和上传素材的截取、收藏、下载与同类替换

use super::*;
use shotpoet_core::api::library::{Upload, UploadFile};

mod asset;
mod download;
mod extract;
mod tasks;
mod video;

pub(super) use asset::Asset;
pub(super) use extract::{Derivative, Placement};
pub(super) use tasks::{Scope, member_limit};
pub(super) use video::erase::EraseState;

fn ready(node: &Value) -> bool {
    let out = output(node);
    out["status"] == "succeeded" && out["deletedAt"].is_null() && out["id"].is_string()
}

fn replaceable(node: &Value) -> bool {
    match node["kind"].as_str() {
        Some("asset") => output(node)["pending"] != true && output(node)["id"].is_string(),
        Some("generation") => node["generation"]["sending"] != true && !inspector::running(node),
        _ => false,
    }
}

fn basename(node: &Value) -> String {
    let out = output(node);
    let name = out["title"].as_str().filter(|title| !title.is_empty()).map(str::to_owned).unwrap_or_else(|| edit::title(node));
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
    pub(super) fn media_tools(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if !self.owner() || !matches!(node["kind"].as_str(), Some("asset" | "generation")) {
            return None;
        }
        let mut tools = div().h_flex().flex_none().items_center().gap(px(6.)).px(px(16.)).pb(px(6.));
        let out = output(node);
        let video = ready(node) && out["video"].is_string();
        let replace = replaceable(node) && !self.in_run(key(node));
        if !ready(node) && !replace {
            return None;
        }
        if video {
            tools = tools.child(
                button::outline("video-extract", t("canvas.extract.title"))
                    .icon("agent-editing")
                    .small()
                    .on_click(cx.listener(|this, _, _, cx| this.open_extractor(false, cx))),
            );
        }
        if replace {
            tools = tools.child(
                tool("media-replace", "replace", "canvas.node.replace", false, p)
                    .on_click(cx.listener(|this, _, window, cx| this.start_replace(window, cx))),
            );
        }
        if ready(node) {
            let favorite = out["favorite"] == true;
            let id = out["id"].as_str()?.to_owned();
            tools = tools
                .child(
                    tool(
                        "media-star",
                        if favorite { "card-like-solid" } else { "card-like" },
                        if favorite { "detail.removeFavorite" } else { "common.favorite" },
                        favorite,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.favorite_output(id.clone(), !favorite, cx))),
                )
                .child(
                    tool("media-save", "download", "common.download", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.download_media(cx))),
                );
        }
        Some(
            div()
                .v_flex()
                .flex_none()
                .children(self.sample_button(node, cx))
                .children(self.erase_tools(node, cx))
                .child(tools)
                .into_any_element(),
        )
    }

    fn favorite_output(&mut self, id: String, favorite: bool, cx: &mut Context<Self>) {
        if !self.owner() || self.fetching {
            return;
        }
        let client = self.client(cx);
        let name = id.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.set_favorite(&name, favorite).await }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner() {
                    return;
                }
                if matches!(result, Ok(Ok(()))) {
                    for node in &mut this.nodes {
                        let item = if node["kind"] == "asset" {
                            Some(&mut node["upload"]["output"])
                        } else if node["kind"] == "generation" {
                            node["generation"]["outputs"].as_array_mut().and_then(|outputs| outputs.iter_mut().find(|o| o["id"] == id))
                        } else {
                            None
                        };
                        if let Some(item) = item
                            && item["id"] == id
                        {
                            item["favorite"] = json!(favorite);
                        }
                    }
                    cx.notify();
                } else {
                    toast::error(cx, t("library.favoriteFailed"));
                }
            });
        })
        .detach();
    }

    pub(super) fn replace_target(&self) -> Option<&Value> {
        if !self.owner() || self.selected.len() != 1 {
            return None;
        }
        let node = self.node(&self.selected[0])?;
        (replaceable(node) && !self.in_run(key(node))).then_some(node)
    }

    fn start_replace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.replace_target() else { return };
        if self.fetching || self.busy {
            return;
        }
        if media(node) == "audio" {
            self.replace_file(cx);
        } else {
            self.open_panel(Panel::Replace, window, cx);
        }
    }

    pub(super) fn replace_file(&mut self, cx: &mut Context<Self>) {
        let Some(node) = self.replace_target() else { return };
        let expected = node.clone();
        let kind = media(node).to_owned();
        self.panel = None;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("canvas.node.replace").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first() else { return };
            let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
            let valid = matches!(
                (kind.as_str(), ext.as_str()),
                ("image", "png" | "jpg" | "jpeg" | "webp") | ("video", "mp4" | "webm") | ("audio", "mp3" | "wav" | "ogg")
            );
            let Ok(Some(client)) = this.update(cx, |this, cx| {
                if !valid {
                    toast::error(cx, t(&format!("canvas.node.replaceFormats.{kind}")));
                    return None;
                }
                if this.fetching || !this.owner() {
                    return None;
                }
                this.fetching = true;
                cx.notify();
                Some(this.client(cx))
            }) else {
                return;
            };
            let file = UploadFile::path(path);
            let result = shotpoet_core::spawn(async move { client.upload(&file).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                match result {
                    Ok(Ok(item))
                        if this
                            .node(key(&expected))
                            .is_some_and(|n| output(n)["id"] == output(&expected)["id"] && media(n) == kind && replaceable(n)) =>
                    {
                        this.save_uploaded(&item, cx);
                        this.replace_content(key(&expected), item.output.id, cx);
                    }
                    Ok(Err(e)) => toast::error(cx, translate_server(&e.to_string())),
                    _ => toast::error(cx, t("canvas.node.replaceFailed")),
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn choose_replacement(&mut self, value: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.replace_target() else { return };
        let Some(asset) = value["id"].as_str() else { return };
        if value["media"] != media(node) {
            return;
        }
        let id = key(node).to_owned();
        if let Some(existing) = self.nodes.iter().find(|n| {
            key(n) != id
                && ((n["kind"] == "asset" && output(n)["id"] == asset)
                    || (n["kind"] == "generation" && array(&n["generation"]["outputs"]).iter().any(|o| o["id"] == asset)))
        }) {
            self.reveal(key(existing).to_owned(), window, cx);
            toast::show(cx, t("canvas.alreadyHere"), false);
            return;
        }
        let changed = output(node)["id"] != asset;
        self.panel = None;
        if changed {
            self.replace_content(&id, asset.to_owned(), cx);
        }
        cx.notify();
    }

    fn replace_content(&mut self, node: &str, asset: String, cx: &mut Context<Self>) {
        if !self.owner() || self.in_run(node) {
            return;
        }
        self.flush_inspector(cx);
        self.send(Method::PUT, format!("/api/canvas/nodes/{node}/content"), json!({"asset":asset}), cx);
    }

    pub(super) fn apply_replacement(&mut self, reply: &Value, cx: &mut Context<Self>) {
        let replaced = &reply["node"];
        let id = key(replaced);
        let Some(node) = self.nodes.iter_mut().find(|n| key(n) == id) else { return };
        *node = replaced.clone();
        let mut dropped = false;
        for patch in array(&reply["changed"]) {
            let Some(node) = self.nodes.iter_mut().find(|n| key(n) == key(patch)) else { continue };
            if patch["inputs"].is_array() {
                dropped |= node["kind"] == "draft"
                    && array(&node["inputs"]).iter().any(|i| {
                        i["node"] == id && !array(&patch["inputs"]).iter().any(|after| after["node"] == id && after["role"] == i["role"])
                    });
                node["inputs"] = patch["inputs"].clone();
            }
            if patch["draft"].is_object() {
                node["draft"] = patch["draft"].clone();
            }
        }
        if dropped {
            toast::show(cx, t("canvas.node.replaceDropped"), false);
        }
        self.relayout();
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
    node: String,
    output: String,
    index: usize,
    generation: Value,
    file: Value,
    pub(super) name: String,
    url: String,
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
        let Some(source) = self.node(&original.node) else { return vec![] };
        let role = if source["kind"] == "asset" && output(source)["video"].is_string() { "video" } else { "ref" };
        let frame = source["frame"]
            .as_str()
            .filter(|id| self.frames.iter().any(|f| key(f) == *id && f["locked"] != true && f["collapsed"] != true));
        let origin = self.boxes.get(&original.node).copied().unwrap_or_else(|| Rect::from_node(source));
        let mut placed: Vec<_> = self.boxes.values().copied().collect();
        let mut order = self.nodes.iter().filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        let mut nodes = Vec::with_capacity(assets.len());
        for asset in assets {
            order = order.saturating_add(1);
            let mut node = json!({"key":new_key(),"kind":"asset","asset":asset.output.id,"order":order,
                "inputs":[{"node":original.node,"role":role,"index":original.index}]});
            if let Some(frame) = frame {
                node["frame"] = json!(frame);
            }
            if !self.auto {
                let mut rect = Rect::from_node(&json!({"kind":"asset","upload":{"kind":asset.kind,"output":{
                    "width":asset.output.width,"height":asset.output.height
                }}}));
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
