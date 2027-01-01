//! 按媒体类型排列可用工具，菜单中的操作固定到打开菜单时的输出

use super::*;
use crate::canvas::{
    media::Asset,
    toolbar::{arrange::face, node::BarButton},
};

fn kind(node: &Value) -> &'static str {
    match media(node) {
        "audio" => "audio",
        "video" => "video",
        _ => "image",
    }
}

fn refinement(key: &str, kind: &str) -> Option<Tool> {
    match key {
        "upscale" if kind == "video" => Some(Tool::Video),
        "upscale" => Some(Tool::Image),
        "cutout" => Some(Tool::Cutout),
        "layers" => Some(Tool::Layers),
        "depth" => Some(Tool::Depth),
        _ => None,
    }
}

fn identify(key: &'static str, kind: &str) -> &'static str {
    match key {
        "marks" => "picture-marks",
        "more" => "picture-more",
        "cutout" => "picture-cutout",
        "upscale" if kind == "video" => "upscale-video",
        "upscale" => "upscale-image",
        "replace" => "media-replace",
        "source" => "media-replace-source",
        "download" => "media-save",
        "extract" => "video-extract",
        "fullscreen" => "canvas-fullscreen",
        "info" => "canvas-node-info",
        "finalize" => "finalize-sample",
        "subtitles" => "video-erase",
        "precise" => "video-precise",
        _ => key,
    }
}

fn item_face(key: &'static str, node: &Value) -> (&'static str, &'static str) {
    match key {
        "erase" => ("eraser", label(key)),
        "outpaint" => ("outpaint", label(key)),
        "light" => ("theme-light", label(key)),
        "annotate" => ("paint-brush", label(key)),
        "crop" => ("crop", label(key)),
        "turnLeft" => ("rotate-left", "canvas.picture.turnLeft"),
        "turnRight" => ("rotate-right", "canvas.picture.turnRight"),
        "flipHorizontal" => ("flip-horizontal", "canvas.picture.flipHorizontal"),
        "flipVertical" => ("flip-vertical", "canvas.picture.flipVertical"),
        "depth" => ("depth", "common.refine.depth"),
        "current" => ("marquee", "detail.frame.current"),
        "first" => ("chevron-left", "detail.frame.first"),
        "last" => ("chevron-right", "detail.frame.last"),
        "clip" => ("range", "canvas.extract.clip"),
        "audio" => ("sound", "canvas.extract.audio"),
        "favorite" if output(node)["favorite"] == true => ("card-like-solid", "detail.removeFavorite"),
        "favorite" => ("card-like", "common.favorite"),
        "retry" => ("retry", "canvasRefine.retry"),
        "retryErase" => ("retry", "canvasErase.retryQuote"),
        "arrange" => ("sliders", "canvas.tools.arrange"),
        _ => face(key, kind(node)),
    }
}

impl Canvas {
    fn output_tool_available(&self, node: &Value, key: &str, cx: &App) -> bool {
        let out = output(node);
        if let Some(tool) = refinement(key, kind(node)) {
            return tool.available(out, &self.studio.quote);
        }
        match key {
            "animate" => self.can_animate(node, cx),
            "finalize" => self.can_finalize(node),
            "subtitles" | "precise" => self.can_erase(node, key == "precise"),
            "edit" => self.realtime() && Self::VIDEO_EDITS.iter().any(|op| self.operation_available(op, true)),
            "dub" | "separate" => self.realtime() && self.operation_available(key, false),
            "source" => self.replaceable_source(node).is_some(),
            "replace" => self.can_import(cx) && self.replace_target().is_some(),
            "history" => node["kind"] == "generation",
            "describe" | "breakdown" => self.realtime(),
            "extract" | "current" | "first" | "last" | "clip" | "audio" => Original::video(node).is_some(),
            "inpaint" | "erase" | "outpaint" => repaint::can_edit(key, out, &self.studio.quote),
            "angle" | "light" => angle::can_reshoot(&self.store.read(cx).acct.models),
            "retry" => kind(node) != "audio" && self.missing_agent_quote(),
            "retryErase" => kind(node) == "video" && self.missing_erase_quote(),
            _ => true,
        }
    }

    fn output_tool_disabled(&self, node: &Value, key: &str) -> bool {
        if self.closing || self.failed {
            return true;
        }
        let id = crate::canvas::key(node);
        let busy = |op| self.slots.held(id, op);
        match key {
            "history" => array(&node["versions"]).len() < 2 || !array(&node["versions"]).contains(&node["generation"]["key"]),
            "download" => !self.can_download_selection(),
            "timeline" => self.clips().is_empty(),
            "more" | "arrange" | "info" | "fullscreen" => false,
            "finalize" => busy(Op::Finalize) || self.busy || self.loading,
            "replace" => self.slots.on(id) || self.busy || self.loading,
            "source" => self.replaceable_source(node).is_some_and(|n| self.slots.on(crate::canvas::key(n))) || self.busy || self.loading,
            _ if busy(Op::Replace) => true,
            "audio" => busy(Op::Audio),
            "crop" | "split" | "annotate" | "turnLeft" | "turnRight" | "flipHorizontal" | "flipVertical" => busy(Op::Picture),
            _ => false,
        }
    }

    fn output_action(&mut self, asset: &Asset, key: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        if Asset::selected(self).as_ref() != Some(asset) {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        let Some(node) = self.node(&asset.node) else { return };
        if !self.output_tool_available(node, key, cx) || self.output_tool_disabled(node, key) {
            return;
        }
        if let Some(tool) = refinement(key, kind(node)) {
            return self.open_output_tool(&asset.node, &json!(asset.id), tool, window, cx);
        }
        match key {
            "animate" => self.animate_selection(cx),
            "marks" => self.open_marks(window, cx),
            "inpaint" | "erase" | "outpaint" | "crop" | "split" | "angle" | "light" | "annotate" => self.open_photo(key, None, window, cx),
            "turnLeft" | "turnRight" | "flipHorizontal" | "flipVertical" => {
                let action = match key {
                    "turnLeft" => Picture::Left,
                    "turnRight" => Picture::Right,
                    "flipHorizontal" => Picture::Horizontal,
                    _ => Picture::Vertical,
                };
                self.focus.focus(window, cx);
                self.transform_picture(action, None, cx);
            }
            "breakdown" => self.prepare_watch(cx),
            "describe" | "dub" | "separate" => {
                self.sources = self.selected.clone();
                self.anchor = None;
                if key == "describe" {
                    self.create("text", None, cx);
                } else {
                    self.create("audio", Some(key), cx);
                }
            }
            "current" | "first" | "last" => self.capture_still(asset.node.clone(), key, cx),
            "clip" => self.open_extractor(true, cx),
            "audio" => self.extract_audio(cx),
            "replace" => self.start_replace(window, cx),
            "source" => self.replace_source(cx),
            "favorite" => self.favorite_output(asset.clone(), output(node)["favorite"] != true, cx),
            "info" => self.show_details(cx),
            "history" => self.open_node_history(&asset.node, self.history_anchor(), cx),
            "fullscreen" => {
                self.focus.focus(window, cx);
                self.preview_results(&asset.node, cx);
            }
            "timeline" => self.toggle_cut(true, window, cx),
            "download" => self.download_media(cx),
            "finalize" => self.confirm_sample(cx),
            "subtitles" | "precise" => self.open_erase(key == "precise", window, cx),
            "retry" => self.fetch_refinement(cx),
            "retryErase" => self.fetch_erase_quote(cx),
            "arrange" => self.arrange_node_tools(kind(node), window, cx),
            _ => {}
        }
    }

    fn output_item(&self, node: &Value, asset: &Asset, key: &'static str, cx: &Context<Self>) -> menu::Entry {
        let target = cx.weak_entity();
        let asset = asset.clone();
        let (glyph, label) = item_face(key, node);
        let mut item = menu::Item::new(crate::canvas::cut::tool_label(label, cx), move |window, cx| {
            let _ = target.update(cx, |this, cx| this.output_action(&asset, key, window, cx));
        })
        .icon(glyph);
        item.disabled = self.output_tool_disabled(node, key);
        menu::Entry::Item(item)
    }

    fn video_items(&self, node: &Value, asset: &Asset, key: &str, cx: &Context<Self>) -> Vec<menu::Entry> {
        if key == "extract" {
            let mut items: Vec<_> = ["current", "first", "last", "clip", "audio"].map(|op| self.output_item(node, asset, op, cx)).into();
            items.insert(3, menu::Entry::Separator);
            return items;
        }
        Self::VIDEO_EDITS
            .into_iter()
            .filter(|op| self.operation_available(op, true))
            .map(|op| {
                let target = cx.weak_entity();
                let asset = asset.clone();
                let mut item = menu::Item::new(t(&format!("canvasInspector.videoEditTools.{op}")), move |_, cx| {
                    let _ = target.update(cx, |this, cx| {
                        if Asset::selected(this).as_ref() != Some(&asset) {
                            toast::error(cx, t("canvas.history.changed"));
                            return;
                        }
                        if this.realtime() && this.operation_available(op, true) && !this.closing {
                            this.sources = this.selected.clone();
                            this.anchor = None;
                            this.create("video", Some(op), cx);
                        }
                    });
                })
                .icon("type-video");
                item.disabled = self.output_tool_disabled(node, key);
                menu::Entry::Item(item)
            })
            .collect()
    }

    fn more_output_items(&self, node: &Value, asset: &Asset, cx: &Context<Self>) -> Vec<menu::Entry> {
        let kind = kind(node);
        let group = &self.tools.node_tools[kind];
        let mut entries = Vec::new();
        for &key in &group.hidden {
            if !self.output_tool_available(node, key, cx) {
                continue;
            }
            entries.push(if matches!(key, "edit" | "extract") {
                let (glyph, label) = face(key, kind);
                menu::Entry::Submenu {
                    icon: Some(glyph),
                    label: t(label).into(),
                    trail: None,
                    width: 216.,
                    entries: self.video_items(node, asset, key, cx),
                }
            } else {
                self.output_item(node, asset, key, cx)
            });
        }
        let mut section = |keys: &[&'static str]| {
            let mut first = true;
            for &key in keys {
                if self.output_tool_available(node, key, cx) {
                    if first && !entries.is_empty() {
                        entries.push(menu::Entry::Separator);
                    }
                    first = false;
                    entries.push(self.output_item(node, asset, key, cx));
                }
            }
        };
        if kind == "image" {
            section(&["erase", "outpaint"]);
            section(&["light", "crop", "annotate"]);
            section(&["turnLeft", "turnRight", "flipHorizontal", "flipVertical"]);
            section(&["depth", "describe"]);
        }
        section(&["favorite", "retry", "retryErase"]);
        section(&["arrange"]);
        entries
    }

    fn open_output_menu(&mut self, asset: &Asset, key: &'static str, anchor: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if Asset::selected(self).as_ref() != Some(asset) {
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        let Some(node) = self.node(&asset.node) else { return };
        let entries = if key == "more" { self.more_output_items(node, asset, cx) } else { self.video_items(node, asset, key, cx) };
        let menu = cx.new(|_| menu::MenuView::new(entries, 245.).max_height(430.));
        self.show_inspector_menu(anchor, menu, window, cx);
    }

    /// 节点上方工具条里的按钮：左侧为编辑工具与更多，右侧为下载与全屏
    pub(in crate::canvas) fn output_buttons(&self, node: &Value, asset: &Asset, cx: &Context<Self>) -> Vec<Vec<BarButton>> {
        let kind = kind(node);
        let group = &self.tools.node_tools[kind];
        let trailing = ["download", "fullscreen"];
        let visible = |key: &&&'static str| !group.hidden.contains(key) && self.output_tool_available(node, key, cx);
        let button = |key: &'static str, icon_only: bool| {
            let (glyph, label) = face(key, kind);
            let menu = matches!(key, "more" | "edit" | "extract");
            let owner = asset.clone();
            BarButton {
                id: identify(key, kind),
                glyph: if key == "more" { None } else { Some(glyph) },
                label: if key == "more" { t("desktop.canvas.tool.more") } else { crate::canvas::cut::tool_label(label, cx) },
                icon_only,
                menu,
                accent: false,
                primary: false,
                checked: false,
                dot: None,
                disabled: self.output_tool_disabled(node, key),
                anchor: match key {
                    "history" => Some(self.history_anchor()),
                    "more" if group.hidden.contains(&"history") => Some(self.history_anchor()),
                    _ => None,
                },
                run: Rc::new(move |this, at, window, cx| {
                    if menu {
                        this.open_output_menu(&owner, key, at, window, cx);
                    } else {
                        this.output_action(&owner, key, window, cx);
                    }
                }),
            }
        };
        let main = group.order.iter().filter(visible).filter(|key| !trailing.contains(key)).map(|key| button(key, false));
        let tail = group.order.iter().filter(visible).filter(|key| trailing.contains(key)).map(|key| button(key, true));
        vec![main.chain([button("more", false)]).collect(), tail.collect()]
    }
}
