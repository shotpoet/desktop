//! 画布工具栏、节点搜索、编组与资源库

mod nodes;
mod resources;
mod shortcuts;
use super::surface::tool;
use super::*;
pub(super) use nodes::{List, prompt_text};
pub(super) use resources::Library;
use shotpoet_core::api::models::Kind;

pub(super) fn row(id: impl Into<ElementId>, glyph: &str, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .w_full()
        .items_center()
        .h(px(36.))
        .flex_none()
        .gap(px(10.))
        .px(px(10.))
        .rounded(px(8.))
        .t_body()
        .cursor_pointer()
        .hover(|d| d.bg(p.surface_hover))
        .child(icon(glyph, 16, p.secondary))
        .child(div().truncate().child(label))
}

impl Canvas {
    fn fixed_actions(&self, category: &str, selected: bool, cx: &Context<Self>) -> Vec<AnyElement> {
        let mut items = Vec::new();
        if !self.realtime() {
            return items;
        }
        let audio: &[&str] = match category {
            "text" | "script" => &["speech", "effect", "music"],
            "audio" => &["separate"],
            "video" => &["dub"],
            _ => &[],
        };
        let video: &[&str] = if category == "video" { &Self::VIDEO_EDITS } else { &[] };
        for (ops, is_video) in [(video, true), (audio, false)] {
            for &op in ops {
                if !self.operation_available(op, is_video) {
                    continue;
                }
                let (kind, glyph, group) = if is_video {
                    ("video", "type-video", "canvasInspector.videoEditTools")
                } else {
                    ("audio", "music", "canvas.wire.menu")
                };
                items.push(
                    row(op, glyph, t(&format!("{group}.{op}")), cx.theme())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if selected {
                                this.sources = this.selected.clone();
                                this.anchor = None;
                            }
                            this.create(kind, Some(op), cx);
                        }))
                        .into_any_element(),
                );
            }
            if !ops.is_empty() {
                items.extend(self.fixed_retry(!is_video, false, cx));
            }
        }
        items
    }

    pub(super) fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(panel, Panel::Library | Panel::Templates | Panel::Replace | Panel::Inputs) && !self.owner() {
            return;
        }
        if self.commenting() {
            self.choose_pointer(false, cx);
        }
        if panel == Panel::Groups {
            return self.toggle_groups(window, cx);
        }
        let anchor = self.anchor.take().filter(|_| {
            matches!((self.panel, panel), (Some(Panel::Add), Panel::Templates | Panel::Library) | (Some(Panel::Selection), Panel::Replace))
        });
        self.panel = (self.panel != Some(panel)).then_some(panel);
        self.mode_change = (self.panel == Some(Panel::Mode)).then(|| self.mode_request());
        self.removal = if self.panel == Some(Panel::Remove) { self.confirm_removal(cx) } else { None };
        if self.panel == Some(Panel::Remove) && self.removal.is_none() {
            self.panel = None;
        }
        self.anchor = anchor;
        self.sources.clear();
        self.focus.focus(window, cx);
        if self.panel == Some(Panel::Nodes) {
            self.close_storyboard();
            self.manage.list.quick = false;
            self.manage.list.scroll.set_offset(point(px(0.), px(0.)));
            self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        } else if self.panel == Some(Panel::Templates) {
            self.fetch_templates(cx);
        } else if matches!(self.panel, Some(Panel::Library | Panel::Replace | Panel::Inputs)) {
            self.open_resources(window, cx);
        }
        cx.notify();
    }

    pub(super) fn panel_view(&mut self, panel: Panel, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let fixed_menu = panel == Panel::Add
            || (panel == Panel::Selection
                && self.selected.len() == 1
                && self.node(&self.selected[0]).is_some_and(|node| matches!(media(node), "text" | "video" | "audio")));
        if fixed_menu && self.realtime() && !self.read_only {
            self.fetch_fixed_models(cx);
        }
        let p = cx.theme();
        let label = match panel {
            Panel::Add => "canvas.menu.newNode",
            Panel::Selection => "canvas.tools.title",
            Panel::Nodes => "canvas.find.title",
            Panel::Groups | Panel::Group => "canvas.groups.title",
            Panel::Frame => "canvas.frames.menu",
            Panel::Inputs => "canvas.wire.addInput",
            Panel::Library => "canvas.add.library",
            Panel::Collections => "common.addToCollections",
            Panel::Replace => "canvas.node.replace",
            Panel::Help => "canvas.shortcuts.title",
            Panel::Remove => "canvas.remove.ok",
            Panel::Templates => "canvas.templates.title",
            Panel::Dock => "canvas.toolbar.position",
            Panel::Mode => {
                if self.auto {
                    "canvas.mode.freeTitle"
                } else {
                    "canvas.mode.autoTitle"
                }
            }
        };
        let mut node_count = 0;
        let mut body = div().id("canvas-panel-items").v_flex().min_h_0().overflow_y_scroll().gap(px(2.));
        let item = |glyph: &str, name: &'static str| row(name, glyph, t(name), p);
        match panel {
            Panel::Add if !self.read_only => {
                if let Some(main) = self.main_source() {
                    let category = media(main);
                    let still = inspector::sources::matches_role(main, "ref", output(main));
                    let audio = self.sources.iter().any(|id| self.node(id).is_some_and(|n| media(n) == "audio"));
                    let others = self.sources.iter().filter(|id| *id != key(main)).filter_map(|id| self.node(id)).any(|node| {
                        !matches!(media(node), "audio" | "text" | "script" | "tool")
                            && self
                                .input_source(&edit::input(node))
                                .is_some_and(|(source, result)| inspector::sources::matches_role(source, "ref", result))
                    });
                    if self.realtime() && still && category == "image" && output(main)["image"].is_string() {
                        body =
                            body.child(item("type-video", "canvasMotion.new").on_click(cx.listener(|this, _, _, cx| this.new_motion(cx))));
                    }
                    let mut actions = Vec::new();
                    if matches!(category, "text" | "script") {
                        actions.extend([("image", "prompt", "image"), ("video", "prompt", "prompt")]);
                    } else if category == "audio" {
                        actions.push(("video", "audio", "audio"));
                    } else if still {
                        if !audio {
                            actions.push(("image", "ref", "image"));
                        }
                        actions.push(("video", "start", "start"));
                        if !audio {
                            actions.push(("video", "end", "end"));
                        }
                        if others {
                            actions.push(("video", "ref", "ref"));
                        }
                    }
                    if category == "video" {
                        actions.push(("video", "video", "video"));
                    }
                    for (kind, role, label) in actions {
                        let glyph = if kind == "image" { "type-image" } else { "type-video" };
                        body = body.child(
                            row(label, glyph, t(&format!("canvas.wire.menu.{label}")), p)
                                .on_click(cx.listener(move |this, _, _, cx| this.create(kind, Some(role), cx))),
                        );
                    }
                    body = body.children(self.fixed_actions(category, false, cx));
                    if self.owner()
                        && main["kind"] == "text"
                        && !self.copy_fields(main)["text"].as_str().unwrap_or_default().trim().is_empty()
                    {
                        body = body.child(
                            item("agent-script", "canvas.script.fromText")
                                .on_click(cx.listener(|this, _, _, cx| this.create("script", None, cx))),
                        );
                    }
                } else {
                    for (kind, glyph, name) in [
                        ("image", "type-image", "canvas.node.newImage"),
                        ("video", "type-video", "canvas.node.newVideo"),
                        ("audio", "music", "canvas.audio.new"),
                        ("text", "text-node", "canvas.text.new"),
                        ("script", "agent-script", "canvas.script.new"),
                    ] {
                        if matches!(kind, "image" | "video")
                            || (self.realtime() && (kind != "audio" || self.new_audio_operation().is_some()))
                        {
                            body = body.child(item(glyph, name).on_click(cx.listener(move |this, _, _, cx| this.create(kind, None, cx))));
                        }
                    }
                    if self.realtime() {
                        body = body.children(self.fixed_retry(true, false, cx));
                    }
                    if self.owner() {
                        body = body
                            .child(div().h(px(1.)).bg(p.border).my(px(4.)))
                            .child(item("upload", "canvas.add.upload").on_click(cx.listener(|this, _, _, cx| this.pick_files(false, cx))))
                            .child(
                                item("nav-library", "canvas.menu.addFromLibrary")
                                    .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Library, window, cx))),
                            )
                            .when(self.realtime(), |b| {
                                b.child(
                                    item("cube", "canvas.templates.title")
                                        .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Templates, window, cx))),
                                )
                            });
                    }
                    body = body
                        .when(self.realtime(), |b| {
                            b.child(item("type-video", "canvasMotion.new").on_click(cx.listener(|this, _, _, cx| this.new_motion(cx))))
                                .child(
                                    item("director", "canvas.director.new").on_click(cx.listener(|this, _, _, cx| this.new_director(cx))),
                                )
                                .child(item("frame", "canvas.menu.newFrame").on_click(cx.listener(|this, _, _, cx| {
                                    let center = this.anchor.take().unwrap_or_else(|| this.center());
                                    this.panel = None;
                                    this.create_frame(Some(center), cx);
                                })))
                        })
                        .child(item("copy", "canvas.menu.paste").on_click(cx.listener(|this, _, _, cx| this.paste(cx))));
                }
            }
            Panel::Selection if !self.read_only => {
                if let [id] = self.selected.as_slice()
                    && let Some(node) = self.node(id)
                {
                    let source = |kind: &'static str| {
                        cx.listener(move |this: &mut Canvas, _: &ClickEvent, _, cx| {
                            this.sources = this.selected.clone();
                            this.anchor = None;
                            this.create(kind, None, cx);
                        })
                    };
                    if matches!(media(node), "text" | "script") {
                        let script = node["kind"] == "script";
                        let value = self.copy_fields(node);
                        let has_text = !value["text"].as_str().unwrap_or_default().trim().is_empty();
                        let field = if self.script_video(node) {
                            "canvas.script.notes"
                        } else if script {
                            "canvas.script.edit"
                        } else {
                            "canvas.text.edit"
                        };
                        body = body.child(item("edit", field).on_click(cx.listener(|this, _, window, cx| {
                            this.panel = None;
                            this.focus_inspector(window, cx);
                            cx.notify();
                        })));
                        if !script && self.realtime() {
                            body = body.child(item("type-video", "canvasMotion.title").on_click(cx.listener(|this, _, window, cx| {
                                this.open_motion(window, cx);
                            })));
                        }
                        if script && value["script"].is_object() {
                            body = body.child(
                                item("agent-storyboard", "composer.script.editShots")
                                    .on_click(cx.listener(|this, _, window, cx| this.open_script(window, cx))),
                            );
                            if self.owner() {
                                body = body.child(
                                    item("frame", "canvas.script.expand")
                                        .on_click(cx.listener(|this, _, window, cx| this.expand_script(window, cx))),
                                );
                            }
                        }
                        if has_text {
                            let content = value["text"].as_str().unwrap_or_default().to_owned();
                            body = body.child(item("copy", "canvas.text.copy").on_click(cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(content.clone()));
                                this.panel = None;
                                cx.notify();
                            })));
                        }
                        if self.owner() && !self.busy {
                            if !script {
                                if has_text {
                                    for (action, label) in [("expand", "canvas.text.expand"), ("polish", "canvas.text.polish")] {
                                        body = body.child(item("edit", label).on_click(cx.listener(move |this, _, _, cx| {
                                            this.panel = None;
                                            this.save_and_send(Method::POST, "write", json!({"action":action}), cx);
                                        })));
                                    }
                                    body = body.child(item("agent-script", "canvas.script.fromText").on_click(source("script")));
                                }
                                if !array(&node["inputs"]).is_empty() {
                                    body =
                                        body.child(item("retry", "canvas.text.describeAgain").on_click(cx.listener(|this, _, _, cx| {
                                            this.panel = None;
                                            this.save_and_send(
                                                Method::POST,
                                                "describe",
                                                json!({"language":crate::i18n::language().code()}),
                                                cx,
                                            );
                                        })));
                                }
                            } else if has_text || !array(&node["inputs"]).is_empty() {
                                let label = match (self.script_video(node), value["script"].is_object()) {
                                    (true, true) => "canvas.script.fromVideoAgain",
                                    (true, false) => "canvas.script.fromVideo",
                                    (false, true) => "canvas.script.breakdownAgain",
                                    (false, false) => "canvas.script.breakdown",
                                };
                                body = body.child(item("agent-script", label).on_click(cx.listener(|this, _, _, cx| {
                                    this.panel = None;
                                    this.generate_selected(cx);
                                })));
                            }
                        }
                    } else if node["cut"].is_object() {
                        if self.owner() {
                            let id = id.clone();
                            body = body.child(
                                item("agent-editing", "canvas.cut.open")
                                    .on_click(cx.listener(move |this, _, window, cx| this.open_cut_node(&id, window, cx))),
                            );
                        }
                    } else if media(node) == "tool" {
                        let id = id.clone();
                        body = body.child(
                            item("director", "canvas.director.open")
                                .on_click(cx.listener(move |this, _, _, cx| this.open_director(id.clone(), cx))),
                        );
                    } else if self.owner() && output(node)["status"] == "succeeded" {
                        if node["kind"] == "generation" && !inspector::tool(node) && !inspector::running(node) {
                            body = body.child(item("edit", "canvas.menu.newVersion").on_click(cx.listener(|this, _, window, cx| {
                                this.panel = None;
                                this.focus_inspector(window, cx);
                                cx.notify();
                            })));
                        }
                        if self.realtime() && matches!(media(node), "image" | "video") {
                            body = body.child(item("text-node", "canvas.text.describe").on_click(source("text")));
                        }
                        if self.realtime() && media(node) == "video" {
                            body = body.child(item("agent-script", "canvas.script.fromVideo").on_click(source("script")));
                        }
                        if let Some(asset) = media::Asset::selected(self) {
                            let favorite = output(node)["favorite"] == true;
                            let (glyph, label) =
                                if favorite { ("card-like-solid", "library.removeFavorite") } else { ("card-like", "common.favorite") };
                            body = body.child(item(glyph, label).on_click(cx.listener({
                                let asset = asset.clone();
                                move |this, _, _, cx| {
                                    this.panel = None;
                                    this.favorite_output(asset.clone(), !favorite, cx);
                                }
                            })));
                            if matches!(media(node), "image" | "video")
                                && output(node)["kind"] != "audio"
                                && (node["generation"].is_object() || node["upload"].is_object())
                            {
                                let source = asset.clone();
                                body = body.child(item("share", "common.share").on_click(cx.listener(move |this, _, window, cx| {
                                    this.share_output(source.clone(), window, cx);
                                })));
                            }
                            body = body.child(
                                item("nav-library", "common.addToCollections")
                                    .on_click(cx.listener(move |this, _, window, cx| this.open_collections(asset.clone(), window, cx))),
                            );
                        }
                        if media(node) == "image" {
                            body = body.children(self.save_look_action(node, p, cx));
                        }
                    }
                    let result = output(node);
                    if layout::output_ready(result)
                        && result["kind"] == "image"
                        && node["generation"]["kind"] != "video"
                        && self.store.read(cx).acct.models.iter().any(|m| m.kind == Kind::Video)
                    {
                        body = body.child(item("type-video", "canvas.menu.animate").on_click(cx.listener(|this, _, _, cx| {
                            this.sources = this.selected.clone();
                            this.anchor = None;
                            this.create("video", Some("start"), cx);
                        })));
                    }
                    if node["kind"] == "text" {
                        body = body.children(self.fixed_actions("text", true, cx));
                    } else if layout::output_ready(result) {
                        if result["video"].as_str().is_some_and(|file| !file.is_empty()) {
                            body = body.children(self.fixed_actions("video", true, cx));
                        } else if result["kind"] == "audio" {
                            body = body.children(self.fixed_actions("audio", true, cx));
                        }
                    }
                    if let Some(label) = self.existing_label(node, cx) {
                        body = body.child(
                            item("replace", label)
                                .when(self.busy || self.fetching || self.in_run(key(node)), |row| row.opacity(0.5).cursor_default())
                                .on_click(cx.listener(|this, _, window, cx| this.start_replace(window, cx))),
                        );
                    }
                    if self.replaceable_source(node).is_some() {
                        body = body.child(
                            item("edit-return", "canvas.node.replaceSource")
                                .on_click(cx.listener(|this, _, _, cx| this.replace_source(cx))),
                        );
                    }
                    body = body.children(self.cancel_action(node, p, cx));
                }
                if self.can_download_selection() {
                    let label = if self.selected.len() > 1 { "canvas.menu.downloadSelected" } else { "common.download" };
                    body = body.child(item("download", label).on_click(cx.listener(|this, _, _, cx| this.download_media(cx))));
                    if self.selected.len() == 1 && self.node(&self.selected[0]).is_some_and(|n| output(n)["video"].is_string()) {
                        body = body
                            .child(
                                item("range", "canvas.extract.clip").on_click(cx.listener(|this, _, _, cx| this.open_extractor(true, cx))),
                            )
                            .child(item("sound", "canvas.extract.audio").on_click(cx.listener(|this, _, _, cx| this.extract_audio(cx))));
                    }
                }
                let single = self.selected.len() == 1;
                let target = self.selected.first().filter(|_| single).and_then(|id| self.node(id));
                let cut = target.is_some_and(|n| n["cut"].is_object());
                if self.owner()
                    && (self.selected.len() > 1 || target.is_some_and(|n| matches!(n["kind"].as_str(), Some("generation" | "asset"))))
                {
                    let count = self.clips().len();
                    let send = row("send-to-cut", "agent-editing", crate::canvas::cut::label(count, cx), p);
                    body = body.child(if count == 0 {
                        send.opacity(0.45).cursor_default()
                    } else {
                        send.on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx)))
                    });
                }
                let drafts: Vec<_> = self.selected.iter().filter_map(|id| self.node(id)).filter(|n| n["kind"] == "draft").collect();
                let runs = drafts.iter().filter(|n| n["bypass"] != true).count();
                let usable = self.usable_selection();
                if usable > 0 {
                    body = body.child(
                        row(
                            "continue-inputs",
                            "plus",
                            if single {
                                t("canvas.menu.continue")
                            } else {
                                t_with("canvas.menu.continueWith", &[("count", usable.to_string())])
                            },
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.continue_from(cx))),
                    );
                }
                if self.owner() && !cut {
                    if runs > 0 {
                        let text = if single {
                            t("canvas.menu.generate")
                        } else {
                            t_with("canvas.menu.generateSelected", &[("count", runs.to_string())])
                        };
                        body = body.child(row("run-selection", "play", text, p).on_click(cx.listener(move |this, _, _, cx| {
                            this.panel = None;
                            if single { this.generate_selected(cx) } else { this.request_run(cx) }
                        })));
                    }
                    if single {
                        let id = &self.selected[0];
                        let upstream = self.ancestors(id);
                        if upstream.len() > 1 {
                            body = body.child(
                                item("play", "canvas.menu.generateTo")
                                    .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(upstream.clone(), cx))),
                            );
                        }
                        let downstream = self.descendants(self.selected.clone(), false);
                        if downstream.len() > runs {
                            body = body.child(
                                item("play", "canvas.menu.generateDownstream")
                                    .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(downstream.clone(), cx))),
                            );
                        }
                        if self.node(id).is_some_and(|n| !self.stale_sources(n).is_empty()) {
                            body = body.child(
                                item("sync", "canvas.stale.refresh")
                                    .on_click(cx.listener(|this, _, _, cx| this.plan_nodes(this.selected.clone(), cx))),
                            );
                        }
                    }
                }
                if single && drafts.first().is_some_and(|n| self.frame_ratio(n, cx).is_some()) {
                    body = body.child(
                        item("zoom-focus", "canvas.menu.matchFrame")
                            .on_click(cx.listener(|this, _, window, cx| this.match_frame(window, cx))),
                    );
                }
                if self.realtime() && !drafts.is_empty() {
                    let skip = runs > 0;
                    let toggle = item("edit-return", if skip { "canvas.menu.bypass" } else { "canvas.menu.unbypass" });
                    body = body.child(if drafts.iter().any(|node| self.can_set_bypass(node, skip)) {
                        toggle.on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.bypass(cx);
                        }))
                    } else {
                        toggle.opacity(0.45).cursor_default()
                    });
                }
                if !cut {
                    body = body.child(item("copy", "canvas.menu.copy").on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))));
                }
                if !cut && target.is_none_or(|node| node["kind"] != "asset") {
                    let generated = target.filter(|node| node["kind"] == "generation");
                    let duplicate =
                        item("reuse", if generated.is_some() { "canvas.menu.duplicate" } else { "canvas.menu.duplicateSelected" });
                    body = body.child(if generated.is_none_or(pieces::can_duplicate_as_draft) {
                        duplicate.on_click(cx.listener(|this, _, _, cx| this.duplicate(None, cx)))
                    } else {
                        duplicate.opacity(0.45).cursor_default()
                    });
                }
                body = body
                    .when(!cut && self.owner() && self.realtime(), |b| {
                        b.child(
                            item("cube", "canvas.menu.saveTemplate").on_click(cx.listener(|this, _, _, cx| this.save_template(None, cx))),
                        )
                    })
                    .child(div().h(px(1.)).bg(p.border).my(px(4.)));
                if !cut {
                    body = self.group_selection_menu(body, cx);
                }
                if self.realtime() {
                    body = body.child(item("frame", "canvas.menu.frame").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.create_frame(None, cx);
                    })));
                }
                let membership = self.pending_membership();
                let homes: Vec<_> =
                    self.selected.iter().filter_map(|key| self.node(key)).map(|n| manage::member_frame(n, &membership)).collect();
                for frame in &self.frames {
                    let id = key(frame).to_owned();
                    if homes.iter().all(|&home| home == Some(id.as_str())) {
                        continue;
                    }
                    let title =
                        frame["title"].as_str().filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| t("canvas.frames.untitled"));
                    let text = format!("{}  {}", t("canvas.menu.moveToFrameTitle"), title);
                    body = body.child(
                        row(SharedString::from(format!("move-to-{id}")), "layers", text, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.move_to_frame(&id, cx))),
                    );
                }
                if self.auto && homes.iter().any(Option::is_some) {
                    body = body.child(
                        item("minus", "canvas.menu.removeFromFrame").on_click(cx.listener(|this, _, _, cx| this.move_to_frame("", cx))),
                    );
                }
                if single && !cut {
                    body = body.child(item("zoom-focus", "canvas.menu.fitTree").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.fit_tree();
                        this.viewport_changed(cx);
                    })));
                }
                if !self.auto && !cut {
                    let label = if single { "canvas.menu.tidyTree" } else { "canvas.header.tidy" };
                    body = body.child(item("tidy", label).on_click(cx.listener(move |this, _, _, cx| {
                        this.panel = None;
                        this.anchor = None;
                        if single {
                            this.tidy(cx);
                        } else {
                            this.tidy_selection(cx);
                        }
                        cx.notify();
                    })));
                }
                if self.selected.len() > 1 && !self.auto {
                    body = body.children(self.alignment_rows(p, cx));
                }
                if let Some(node) = target.filter(|node| self.owner() && array(&node["versions"]).len() > 1) {
                    let delete = item("delete", "canvas.menu.deleteVersion");
                    body = body.child(if self.can_delete_node_version(node, cx) {
                        delete.on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.anchor = None;
                            this.confirm_node_version_deletion(cx);
                        }))
                    } else {
                        delete.opacity(0.45).cursor_default()
                    });
                }
                body = body.child(
                    item("delete", "canvas.menu.removeFromCanvas")
                        .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Remove, window, cx))),
                );
            }
            Panel::Add | Panel::Selection => {}
            Panel::Mode => {
                body = body
                    .child(div().p(px(8.)).t_body().child(t(if self.auto { "canvas.mode.freeText" } else { "canvas.mode.autoText" })))
                    .child(
                        button::primary("switch-layout", t(if self.auto { "canvas.mode.freeOk" } else { "canvas.mode.autoOk" }))
                            .disabled(self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.switch_mode(cx))),
                    );
            }
            Panel::Remove => {
                let Some(removal) = self.removal.as_ref() else { return div().into_any_element() };
                body = body
                    .child(div().p(px(8.)).t_body().child(t_with("canvas.remove.text", &[("count", removal.roots.len().to_string())])))
                    .child(
                        button::danger("remove-nodes", t("canvas.remove.ok"))
                            .on_click(cx.listener(|this, _, _, cx| this.remove(false, cx))),
                    );
                let count = removal.count();
                if count > removal.roots.len() {
                    body = body
                        .child(div().p(px(8.)).t_body().child(t_with("canvas.remove.textWithSteps", &[("count", count.to_string())])))
                        .child(
                            button::danger("remove-steps", t_with("canvas.remove.title", &[("count", count.to_string())]))
                                .on_click(cx.listener(|this, _, _, cx| this.remove(true, cx))),
                        );
                }
            }
            Panel::Nodes => {
                let (list, count) = self.node_list(window, cx);
                node_count = count;
                body = body.child(list);
            }
            Panel::Groups => body = body.track_scroll(&self.manage.group_scroll).child(self.group_panel(window, cx)),
            Panel::Group => body = body.child(self.group_actions(cx)),
            Panel::Frame => body = body.child(self.frame_panel(window, cx)),
            Panel::Dock => {
                for dock in ["left", "right", "top", "bottom"] {
                    body = body.child(
                        row(dock, &format!("dock-{dock}"), t(&format!("canvas.toolbar.{dock}")), p)
                            .when(self.tools.pinned(dock), |d| d.child(icon("check", 16, p.accent)))
                            .on_click(cx.listener(move |this, _, _, cx| this.dock_tools(dock, cx))),
                    );
                }
            }
            Panel::Help => return self.shortcut_panel(cx),
            Panel::Collections => body = body.child(self.collection_actions(window, cx)),
            Panel::Templates => body = body.child(self.template_panel(window, cx)),
            Panel::Library | Panel::Replace | Panel::Inputs => return self.resource_panel(panel, window, cx),
        }
        if (panel == Panel::Add && self.sources.is_empty()) || (panel == Panel::Selection && self.read_only) {
            body = body
                .child(div().h(px(1.)).bg(p.border).my(px(4.)))
                .child(item("select", "canvas.menu.selectAll").on_click(cx.listener(|this, _, _, cx| this.select_all(cx))))
                .child(item("zoom-focus", "canvas.menu.fitCurrentTree").on_click(cx.listener(|this, _, _, cx| {
                    this.panel = None;
                    this.fit_tree();
                    this.viewport_changed(cx);
                })))
                .child(item("zoom-focus", "canvas.menu.fitAll").on_click(cx.listener(|this, _, _, cx| {
                    this.panel = None;
                    this.fit(false);
                    this.viewport_changed(cx);
                })))
                .child(item("zoom-in", "canvas.menu.actualSize").on_click(cx.listener(|this, _, _, cx| {
                    this.panel = None;
                    this.zoom(this.center(), 1., cx);
                })))
                .when(!self.auto && !self.read_only, |d| {
                    d.child(item("tidy", "canvas.menu.tidyAll").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.anchor = None;
                        this.tidy_trees(true, cx);
                        cx.notify();
                    })))
                })
                .when(
                    self.manage.solo.is_some()
                        || self.manage.hide_ungrouped
                        || (!self.read_only && self.groups.iter().any(|g| g["hidden"] == true)),
                    |d| {
                        d.child(item("eye", "canvas.menu.showAllGroups").on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.anchor = None;
                            this.show_all_groups(cx);
                        })))
                    },
                )
                .child(
                    item("layers", if self.groups_open() { "canvas.menu.hidePanel" } else { "canvas.menu.showPanel" })
                        .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Groups, window, cx))),
                )
                .child(
                    item(
                        if self.hand { "select" } else { "hand" },
                        if self.hand { "canvas.menu.selectTool" } else { "canvas.menu.handTool" },
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.choose_pointer(!this.hand, cx))),
                );
        }
        let label = if panel == Panel::Nodes && !self.manage.list.quick {
            format!("{}  {node_count}", t("canvas.list.title"))
        } else if panel == Panel::Groups {
            format!("{}  {}", t(label), self.groups.len())
        } else if panel == Panel::Group {
            self.group_menu_title()
        } else if panel == Panel::Frame {
            let title = self.frames.iter().find(|f| key(f) == self.manage.frame).and_then(|f| f["title"].as_str()).unwrap_or_default();
            t_with(label, &[("name", title.to_owned())])
        } else {
            t(label)
        };
        let groups = panel == Panel::Groups;
        let Rect { x, y, w: width, h: height } = if groups {
            let Some(rect) = self.group_panel_rect() else { return div().into_any_element() };
            rect
        } else {
            self.flyout_rect(panel)
        };
        let close_id = if groups { "canvas-groups-close" } else { "canvas-panel-close" };
        let close = tool(close_id, "close", "common.close", false, p).on_click(cx.listener(move |this, _, window, cx| {
            if groups {
                this.dismiss_groups();
            } else {
                this.panel = None;
            }
            this.focus.focus(window, cx);
            cx.notify();
        }));
        div()
            .id(if groups { "board-groups-panel" } else { "board-panel" })
            .absolute()
            .left(px(x.min(self.size.0 - width - 14. - self.inspector_width()).max(8.)))
            .top(px(y.min(self.size.1 - height - 20.).max(8.)))
            .w(px(width))
            .max_h(px(height))
            .v_flex()
            .p(px(8.))
            .gap(px(4.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .when(groups, |d| d.child(self.manage.group_bounds.track()))
            .when(panel == Panel::Nodes && self.manage.list.quick, |d| {
                d.on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    if this.panel == Some(Panel::Nodes) && this.manage.list.quick {
                        this.panel = None;
                        if this.filter.read(cx).focus_handle(cx).is_focused(window) {
                            this.focus.focus(window, cx);
                        }
                        cx.notify();
                    }
                }))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" && this.filter.read(cx).is_composing() {
                        cx.stop_propagation();
                    }
                }))
            })
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pl(px(10.))
                    .flex_none()
                    .t_body_strong()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .when(panel == Panel::Nodes && !self.manage.list.quick, |header| {
                        header
                            .child(
                                tool("board-find", "search", "canvas.find.title", false, p)
                                    .on_click(cx.listener(|this, _, window, cx| this.quick_find(window, cx))),
                            )
                            .child(
                                tool("open-storyboard", "fullscreen", "canvas.board.open", false, p)
                                    .on_click(cx.listener(|this, _, window, cx| this.open_storyboard(window, cx))),
                            )
                    })
                    .child(close),
            )
            .child(body)
            .into_any_element()
    }
}
