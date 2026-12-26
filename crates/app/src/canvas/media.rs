//! 生成结果和上传素材的截取、收藏、下载与同类替换

use super::*;
use shotpoet_core::api::library::{Upload, UploadFile};

mod download;
mod video;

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
        Some(tools.into_any_element())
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
