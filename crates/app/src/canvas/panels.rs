//! 画布工具栏、节点搜索、编组与资源库

mod nodes;
use super::surface::tool;
use super::*;
pub(super) use nodes::List;
use shotpoet_core::api::library::UploadFile;

fn row(id: impl Into<ElementId>, glyph: &str, label: String, p: Palette) -> Stateful<Div> {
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
    pub(super) fn open_panel(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(panel, Panel::Library | Panel::Templates | Panel::Replace) && !self.owner() {
            return;
        }
        if self.commenting() {
            self.choose_pointer(false, cx);
        }
        let anchor = self.anchor.take().filter(|_| self.panel == Some(Panel::Add) && matches!(panel, Panel::Templates | Panel::Library));
        self.panel = (self.panel != Some(panel)).then_some(panel);
        self.mode_change = (self.panel == Some(Panel::Mode)).then(|| self.mode_request());
        self.removal = if self.panel == Some(Panel::Remove) { self.confirm_removal() } else { None };
        if self.panel == Some(Panel::Remove) && self.removal.is_none() {
            self.panel = None;
        }
        self.anchor = anchor;
        self.sources.clear();
        self.focus.focus(window, cx);
        if self.panel == Some(Panel::Nodes) {
            self.manage.list.quick = false;
            self.filter.update(cx, |s, cx| s.set_value("", window, cx));
        } else if matches!(self.panel, Some(Panel::Library | Panel::Templates | Panel::Replace)) {
            self.fetch_items(panel, cx);
        }
        cx.notify();
    }

    fn fetch_items(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if self.fetching || !self.owner() {
            return;
        }
        self.fetching = true;
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if panel == Panel::Templates {
                    return client.get::<Vec<Value>>("/api/canvas/templates").await;
                }
                let (made, uploads) = tokio::join!(client.get::<Value>("/api/generations?limit=100"), client.get::<Value>("/api/uploads"));
                let mut items = vec![];
                for g in array(&made?).iter().rev() {
                    for (index, out) in array(&g["outputs"]).iter().enumerate() {
                        if out["status"] == "succeeded" && out["deletedAt"].is_null() {
                            let entry = json!({"kind":"generation","generation":g["key"],"chosen":index});
                            items.push(json!({"entry":entry,"image":out["image"],"title":g["title"],"id":out["id"],"media":g["kind"]}));
                        }
                    }
                }
                for up in array(&uploads?) {
                    let out = &up["output"];
                    if !out["deletedAt"].is_null() || out["pending"]==true {continue;}
                    let entry = json!({"kind":"asset","asset":out["id"]});
                    items.push(json!({"entry":entry,"image":out["image"],"title":up["title"],"id":out["id"],"media":out["kind"].as_str().or_else(||up["kind"].as_str()).unwrap_or("image")}));
                }
                Ok(items)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                match result {
                    Ok(Ok(items)) if panel == Panel::Templates => this.templates = items,
                    Ok(Ok(items)) => {
                        let paths = items
                            .iter()
                            .filter_map(|i| i["image"].as_str())
                            .filter(|s| s.starts_with("/api/"))
                            .map(str::to_owned)
                            .collect();
                        this.store.update(cx, |s, cx| s.ensure_images(paths, cx));
                        this.library = items;
                    }
                    _ => toast::error(cx, t("canvas.addTo.loadFailed")),
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        self.panel = None;
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("common.upload").into()),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                let _ = this.update(cx, |this, cx| this.upload(paths, cx));
            }
        })
        .detach();
    }

    pub(super) fn upload(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        self.upload_files(paths.into_iter().map(UploadFile::path).collect(), cx);
    }

    pub(super) fn upload_files(&mut self, files: Vec<UploadFile>, cx: &mut Context<Self>) {
        if self.fetching || !self.owner() {
            return;
        }
        self.fetching = true;
        cx.notify();
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            for file in files {
                let client = client.clone();
                let result = shotpoet_core::spawn(async move { client.upload(&file).await }).await;
                if this
                    .update(cx, |this, cx| match result {
                        Ok(Ok(item)) => this.place(json!({"kind":"asset","asset":item.output.id}), cx),
                        Ok(Err(e)) => toast::error(cx, translate_server(&e.to_string())),
                        Err(_) => toast::error(cx, t("canvas.addTo.failed")),
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn panel_view(&self, panel: Panel, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let label = match panel {
            Panel::Add => "canvas.menu.newNode",
            Panel::Selection => "canvas.tools.title",
            Panel::Nodes => "canvas.find.title",
            Panel::Groups => "canvas.groups.title",
            Panel::Frame => "canvas.frames.menu",
            Panel::Library => "canvas.add.library",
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
                        if self.sources.len() > 1 {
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
                    let operations: &[&str] = match category {
                        "text" | "script" => &["speech", "effect", "music"],
                        "audio" => &["separate"],
                        "video" => &["dub", "edit", "extend", "motion", "swap"],
                        _ => &[],
                    };
                    for &op in operations {
                        let video = matches!(op, "edit" | "extend" | "motion" | "swap");
                        if self.realtime() && self.operation_available(op, video) {
                            let label =
                                if video { format!("canvasInspector.videoEditTools.{op}") } else { format!("canvas.wire.menu.{op}") };
                            body = body.child(row(op, if video { "type-video" } else { "music" }, t(&label), p).on_click(
                                cx.listener(move |this, _, _, cx| this.create(if video { "video" } else { "audio" }, Some(op), cx)),
                            ));
                        }
                    }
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
                        ("text", "text", "canvas.text.new"),
                        ("script", "agent-script", "canvas.script.new"),
                    ] {
                        if self.realtime() || matches!(kind, "image" | "video") {
                            body = body.child(item(glyph, name).on_click(cx.listener(move |this, _, _, cx| this.create(kind, None, cx))));
                        }
                    }
                    if self.owner() {
                        body = body
                            .child(div().h(px(1.)).bg(p.border).my(px(4.)))
                            .child(item("upload", "canvas.add.upload").on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))))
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
                            b.child(item("cube", "canvas.director.new").on_click(cx.listener(|this, _, _, cx| this.new_director(cx))))
                                .child(item("group", "canvas.menu.newFrame").on_click(cx.listener(|this, _, _, cx| {
                                    this.panel = None;
                                    this.frame(cx);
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
                        if script && value["script"].is_object() {
                            body = body.child(
                                item("agent-storyboard", "composer.script.editShots")
                                    .on_click(cx.listener(|this, _, window, cx| this.open_script(window, cx))),
                            );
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
                    } else if media(node) == "tool" {
                        let id = id.clone();
                        body = body.child(
                            item("cube", "canvas.director.open")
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
                            body = body.child(item("text", "canvas.text.describe").on_click(source("text")));
                        }
                        if self.realtime() && media(node) == "video" {
                            body = body.child(item("agent-script", "canvas.script.fromVideo").on_click(source("script")));
                        }
                        if media(node) == "image" {
                            body = body.child(item("type-video", "canvas.menu.animate").on_click(cx.listener(|this, _, _, cx| {
                                this.sources = this.selected.clone();
                                this.anchor = None;
                                this.create("video", Some("start"), cx);
                            })));
                        }
                    }
                }
                if self.owner() && self.selected.iter().filter_map(|key| self.node(key)).any(|n| output(n)["status"] == "succeeded") {
                    body = body.child(item("download", "common.download").on_click(cx.listener(|this, _, _, cx| this.download_media(cx))));
                    if self.selected.len() == 1 && self.node(&self.selected[0]).is_some_and(|n| output(n)["video"].is_string()) {
                        body = body
                            .child(
                                item("agent-editing", "canvas.extract.clip")
                                    .on_click(cx.listener(|this, _, _, cx| this.open_extractor(true, cx))),
                            )
                            .child(item("sound", "canvas.extract.audio").on_click(cx.listener(|this, _, _, cx| this.extract_audio(cx))));
                    }
                }
                let count = self.clips().len();
                if count > 0 && self.owner() {
                    body = body.child(
                        row("send-to-cut", "agent-editing", t_with("canvas.menu.toTimeline", &[("count", count.to_string())]), p)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx))),
                    );
                }
                let drafts: Vec<_> = self.selected.iter().filter_map(|id| self.node(id)).filter(|n| n["kind"] == "draft").collect();
                let runs = drafts.iter().filter(|n| n["bypass"] != true).count();
                let single = self.selected.len() == 1;
                if self.selected.iter().any(|id| self.node(id).is_some_and(|n| n["kind"] != "tool")) {
                    body = body.child(
                        row(
                            "continue-inputs",
                            "plus",
                            if single {
                                t("canvas.menu.continue")
                            } else {
                                t_with("canvas.menu.continueWith", &[("count", self.selected.len().to_string())])
                            },
                            p,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.continue_from(cx))),
                    );
                }
                if self.owner() {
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
                    body = body.child(item("edit-return", if runs > 0 { "canvas.menu.bypass" } else { "canvas.menu.unbypass" }).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.bypass(cx);
                        }),
                    ));
                }
                body = body
                    .child(item("copy", "canvas.menu.copy").on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))))
                    .child(item("reuse", "canvas.menu.duplicateSelected").on_click(cx.listener(|this, _, _, cx| this.duplicate(None, cx))))
                    .when(self.owner() && self.realtime(), |b| {
                        b.child(
                            item("cube", "canvas.menu.saveTemplate").on_click(cx.listener(|this, _, _, cx| this.save_template(None, cx))),
                        )
                    })
                    .child(div().h(px(1.)).bg(p.border).my(px(4.)));
                if drafts.len() < self.selected.len() {
                    body = body.child(item("group", "canvas.menu.group").on_click(cx.listener(|this, _, _, cx| this.group(false, cx))));
                    if !self.groups.is_empty() {
                        body = body.child(
                            item("plus", "canvas.menu.addToGroup")
                                .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Groups, window, cx))),
                        );
                    }
                    if self.groups.iter().any(|g| array(&g["members"]).iter().any(|m| self.selected.iter().any(|id| id == m))) {
                        body = body.child(item("minus", "canvas.menu.removeFromGroups").on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.group(true, cx)
                        })));
                    }
                }
                if self.realtime() {
                    body = body.child(item("layers", "canvas.menu.frame").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.frame(cx);
                    })));
                }
                for frame in &self.frames {
                    let id = key(frame).to_owned();
                    if !self.selected.iter().any(|k| self.node(k).is_some_and(|n| n["frame"] != id)) {
                        continue;
                    }
                    let text = format!("{}  {}", t("canvas.menu.moveToFrameTitle"), frame["title"].as_str().unwrap_or_default());
                    body = body.child(
                        row(SharedString::from(format!("move-to-{id}")), "layers", text, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.move_to_frame(&id, cx))),
                    );
                }
                if self.selected.iter().any(|id| self.node(id).is_some_and(|n| n["frame"].as_str().is_some_and(|k| !k.is_empty()))) {
                    body = body.child(
                        item("minus", "canvas.menu.removeFromFrame").on_click(cx.listener(|this, _, _, cx| this.move_to_frame("", cx))),
                    );
                }
                if single {
                    body = body.child(item("zoom-focus", "canvas.menu.fitTree").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.fit_tree();
                        this.viewport_changed(cx);
                    })));
                }
                if !self.auto {
                    body = body.child(item("tidy", "canvas.header.tidy").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.tidy("all", cx);
                    })));
                }
                if self.selected.len() > 1 && !self.auto {
                    for (how, label) in [
                        ("left", "canvas.menu.alignLeft"),
                        ("top", "canvas.menu.alignTop"),
                        ("middle", "canvas.menu.alignMiddle"),
                        ("distribute", "canvas.menu.distribute"),
                    ] {
                        if how == "distribute" && self.selected.len() < 3 {
                            continue;
                        }
                        body = body.child(item("more-lines", label).on_click(cx.listener(move |this, _, _, cx| {
                            this.panel = None;
                            this.tidy(how, cx);
                        })));
                    }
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
            Panel::Groups => body = body.child(self.group_panel(window, cx)),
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
            Panel::Help => {
                for (binding, label) in [
                    ("V", "selectTool"),
                    ("H", "handTool"),
                    ("F", "fitTree"),
                    ("B", "bypass"),
                    ("⌘ / Ctrl + A", "selectAll"),
                    ("← ↑ ↓ →", "moveAlongTree"),
                    ("⌘ / Ctrl + L", "link"),
                    ("⌘ / Ctrl + ⇧ + G", "ungroup"),
                    ("Enter", "newVersion"),
                    ("Delete", "delete"),
                    ("?", "thisPanel"),
                    ("Space", "pan"),
                    ("⌘ / Ctrl + 0", "fitAll"),
                    ("⌘ / Ctrl + 1", "actualSize"),
                    ("⌘ / Ctrl + F", "find"),
                    ("⌘ / Ctrl + C", "copy"),
                    ("⌘ / Ctrl + V", "paste"),
                    ("⌘ / Ctrl + D", "duplicate"),
                    ("Alt + ↗", "dragCopy"),
                    ("⌘ / Ctrl + Z", "undo"),
                    ("⌘ / Ctrl + ⇧ + Z", "redo"),
                    ("⇧ + F", "frame"),
                    ("M", "minimap"),
                    ("⌘ / Ctrl + G", "group"),
                    ("⌘ / Ctrl + Enter", "generate"),
                    ("Tab", "continue"),
                    ("Esc", "deselect"),
                ] {
                    body = body.child(
                        div().h_flex().justify_between().p(px(6.)).t_small().child(t(&format!("canvas.shortcuts.{label}"))).child(binding),
                    );
                }
            }
            Panel::Templates => body = body.child(self.template_panel(window, cx)),
            Panel::Library | Panel::Replace => {
                let replacing = panel == Panel::Replace;
                let kind = self.replace_target().map(media).unwrap_or_default();
                if replacing {
                    body = body.child(item("upload", "canvas.add.upload").on_click(cx.listener(|this, _, _, cx| this.replace_file(cx))));
                }
                let mut entries = self.library.iter().filter(|entry| !replacing || entry["media"] == kind).peekable();
                if entries.peek().is_none() {
                    body = body.child(div().t_body().p(px(12.)).child(t(if self.fetching {
                        "canvas.addTo.loading"
                    } else {
                        "canvas.add.empty"
                    })));
                }
                for (i, entry) in entries.enumerate() {
                    let image = entry["image"].as_str().and_then(|path| self.store.read(cx).image(path));
                    let name =
                        entry["title"].as_str().filter(|s| !s.is_empty()).or_else(|| entry["id"].as_str()).unwrap_or_default().to_owned();
                    let value = entry.clone();
                    body = body.child(
                        div()
                            .id(("lib-entry", i))
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(10.))
                            .p(px(6.))
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|d| d.bg(p.alpha1))
                            .child(
                                div()
                                    .w(px(60.))
                                    .h(px(40.))
                                    .rounded(px(6.))
                                    .overflow_hidden()
                                    .bg(p.background)
                                    .children(image.map(|im| img(im).size_full().object_fit(ObjectFit::Cover))),
                            )
                            .child(div().truncate().t_body().child(name))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if replacing { this.choose_replacement(&value, window, cx) } else { this.place(value["entry"].clone(), cx) }
                            })),
                    );
                }
            }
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
        } else if panel == Panel::Frame {
            let title = self.frames.iter().find(|f| key(f) == self.manage.frame).and_then(|f| f["title"].as_str()).unwrap_or_default();
            t_with(label, &[("name", title.to_owned())])
        } else {
            t(label)
        };
        let Rect { x, y, w: width, h: height } = self.flyout_rect(panel);
        let close = tool("canvas-panel-close", "close", "common.close", false, p).on_click(cx.listener(|this, _, window, cx| {
            this.panel = None;
            this.focus.focus(window, cx);
            cx.notify();
        }));
        div()
            .id("board-panel")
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
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pl(px(10.))
                    .flex_none()
                    .t_body_strong()
                    .child(div().flex_1().min_w_0().truncate().child(label))
                    .child(close),
            )
            .child(body)
            .into_any_element()
    }
}
