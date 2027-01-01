//! 按媒体类型排列可用工具，菜单中的操作固定到打开菜单时的输出

use super::*;
use crate::canvas::{media::Asset, toolbar::arrange::face};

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
        "inpaint" => ("inpaint", label(key)),
        "erase" => ("eraser", label(key)),
        "outpaint" => ("outpaint", label(key)),
        "angle" => ("cube", label(key)),
        "light" => ("theme-light", label(key)),
        "crop" => ("crop", label(key)),
        "split" => ("grid-split", label(key)),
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
            "crop" | "split" | "turnLeft" | "turnRight" | "flipHorizontal" | "flipVertical" => busy(Op::Picture),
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
            "inpaint" | "erase" | "outpaint" | "crop" | "split" | "angle" | "light" => self.open_photo(key, None, window, cx),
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
            "info" => self.show_node_info(cx),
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
            section(&["inpaint", "erase", "outpaint"]);
            section(&["angle", "light"]);
            section(&["crop", "split"]);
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

    pub(in crate::canvas) fn output_tools(&self, node: &Value, asset: Asset, window: &Window, cx: &Context<Self>) -> AnyElement {
        let kind = kind(node);
        let group = &self.tools.node_tools[kind];
        let keys = group
            .order
            .iter()
            .copied()
            .filter(|key| !group.hidden.contains(key) && self.output_tool_available(node, key, cx))
            .collect::<Vec<_>>();
        let p = cx.theme();
        let mut row = div().id("node-output-tools").h_flex().items_center().flex_wrap().flex_none().px(px(10.)).pb(px(6.));
        let mut spare = 288. - (keys.len() + 1) as f32 * 32.;
        let info_at = if keys.contains(&"info") { "info" } else { "more" };
        let history_at = if keys.contains(&"history") { "history" } else { "more" };
        for key in keys.into_iter().chain(["more"]) {
            let (glyph, label) = face(key, kind);
            let label = crate::canvas::cut::tool_label(label, cx);
            let mut width = 32.;
            if spare > 0. && !matches!(key, "replace" | "history" | "download" | "fullscreen" | "info" | "more") {
                let run = window.text_style().to_run(label.len());
                let extra = f32::from(window.text_system().layout_line(label.clone(), px(14.), &[run], None).width).ceil() + 12.;
                if extra <= spare {
                    width += extra;
                    spare -= extra;
                }
            }
            let disabled = self.output_tool_disabled(node, key);
            let anchor = BoundsCell::default();
            let asset = asset.clone();
            let button = div()
                .id(identify(key, kind))
                .relative()
                .h_flex()
                .h(px(34.))
                .w(px(width))
                .items_center()
                .justify_center()
                .flex_none()
                .gap(px(5.))
                .rounded(px(10.))
                .child(anchor.track())
                .when(key == info_at, |d| d.child(self.info_anchor().track()))
                .when(key == history_at, |d| d.child(self.history_anchor().track()))
                .child(icon(glyph, 17, p.primary))
                .tooltip(ui::tooltip::text(label.clone()))
                .when(width > 32., |d| d.child(div().t_body().min_w_0().truncate().child(label)))
                .when(disabled, |d| d.opacity(0.42))
                .when(!disabled, |d| {
                    d.cursor_pointer().hover(|d| d.bg(p.surface_hover)).on_click(cx.listener(
                        move |this, event: &ClickEvent, window, cx| {
                            if event.click_count() > 1 {
                                return;
                            }
                            if matches!(key, "more" | "edit" | "extract") {
                                this.open_output_menu(&asset, key, anchor.get(), window, cx);
                            } else {
                                this.output_action(&asset, key, window, cx);
                            }
                        },
                    ))
                });
            row = row.child(button);
        }
        row.into_any_element()
    }
}
