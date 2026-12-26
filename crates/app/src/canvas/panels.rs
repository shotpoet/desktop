//! 画布工具栏、节点搜索、编组与资源库

use super::edit::title;
use super::surface::tool;
use super::*;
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
        self.panel = (self.panel != Some(panel)).then_some(panel);
        self.anchor = None;
        self.sources.clear();
        self.focus.focus(window, cx);
        if self.panel == Some(Panel::Nodes) {
            self.filter.update(cx, |s, cx| {
                s.set_value("", window, cx);
                s.focus(window, cx);
            });
        } else if self.panel == Some(Panel::Library) || self.panel == Some(Panel::Templates) {
            self.fetch_items(panel, cx);
        }
        cx.notify();
    }

    pub(super) fn matches(&self, cx: &App) -> Vec<&Value> {
        let q = self.filter.read(cx).value().trim().to_lowercase();
        self.nodes
            .iter()
            .filter(|n| {
                self.boxes.contains_key(key(n))
                    && (q.is_empty() || title(n).to_lowercase().contains(&q) || prompt(n).to_lowercase().contains(&q))
            })
            .collect()
    }

    fn fetch_items(&mut self, panel: Panel, cx: &mut Context<Self>) {
        if self.fetching {
            return;
        }
        self.fetching = true;
        let client = self.store.read(cx).client.clone();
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
                            items.push(json!({"entry":entry,"image":out["image"],"title":g["title"],"id":out["id"]}));
                        }
                    }
                }
                for up in array(&uploads?) {
                    let out = &up["output"];
                    let entry = json!({"kind":"asset","asset":out["id"]});
                    items.push(json!({"entry":entry,"image":out["image"],"title":up["title"],"id":out["id"]}));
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
        if self.fetching || self.read_only {
            return;
        }
        self.fetching = true;
        cx.notify();
        let client = self.store.read(cx).client.clone();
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
            Panel::Library => "canvas.add.library",
            Panel::Help => "canvas.shortcuts.title",
            Panel::Remove => "canvas.remove.ok",
            Panel::Templates => "canvas.templates.title",
            Panel::Mode => {
                if self.auto {
                    "canvas.mode.freeTitle"
                } else {
                    "canvas.mode.autoTitle"
                }
            }
        };
        let mut body = div().id("canvas-panel-items").v_flex().min_h_0().overflow_y_scroll().gap(px(2.));
        let item = |glyph: &str, name: &'static str| row(name, glyph, t(name), p);
        match panel {
            Panel::Add => {
                for (kind, glyph, name) in [
                    ("image", "type-image", "canvas.node.newImage"),
                    ("video", "type-video", "canvas.node.newVideo"),
                    ("audio", "music", "canvas.audio.new"),
                    ("text", "text", "canvas.text.new"),
                    ("script", "agent-script", "canvas.script.new"),
                ] {
                    body = body.child(item(glyph, name).on_click(cx.listener(move |this, _, _, cx| this.create(kind, cx))));
                }
                body = body
                    .child(div().h(px(1.)).bg(p.border).my(px(4.)))
                    .child(item("upload", "canvas.add.upload").on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))))
                    .child(
                        item("nav-library", "canvas.menu.addFromLibrary")
                            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Library, window, cx))),
                    )
                    .child(
                        item("cube", "canvas.templates.title")
                            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Templates, window, cx))),
                    )
                    .child(item("group", "canvas.menu.newFrame").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.frame(cx);
                    })));
                body = body.child(item("copy", "canvas.menu.paste").on_click(cx.listener(|this, _, _, cx| this.paste(cx))));
            }
            Panel::Selection => {
                let count = self.clips().len();
                if count > 0 {
                    body = body.child(
                        row("send-to-cut", "agent-editing", t_with("canvas.menu.toTimeline", &[("count", count.to_string())]), p)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx))),
                    );
                }
                body = body
                    .child(
                        item("plus", "canvas.menu.continue")
                            .on_click(cx.listener(|this, _, _, cx| this.add_menu(this.selected.clone(), None, cx))),
                    )
                    .child(item("copy", "canvas.menu.copy").on_click(cx.listener(|this, _, _, cx| this.copy_selection(cx))))
                    .child(item("reuse", "canvas.menu.duplicateSelected").on_click(cx.listener(|this, _, _, cx| {
                        this.duplicate(None, cx);
                    })))
                    .child(item("group", "canvas.menu.group").on_click(cx.listener(|this, _, _, cx| this.group(false, cx))))
                    .child(item("layers", "canvas.menu.frame").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.frame(cx);
                    })))
                    .child(item("cube", "canvas.menu.saveTemplate").on_click(cx.listener(|this, _, _, cx| this.save_template(cx))))
                    .child(item("tidy", "canvas.header.tidy").on_click(cx.listener(|this, _, _, cx| {
                        this.panel = None;
                        this.tidy("all", cx);
                    })));
                if self.selected.len() > 1 && !self.auto {
                    for (how, label) in
                        [("left", "canvas.menu.alignLeft"), ("top", "canvas.menu.alignTop"), ("middle", "canvas.menu.alignMiddle")]
                    {
                        body = body.child(item("more-lines", label).on_click(cx.listener(move |this, _, _, cx| {
                            this.panel = None;
                            this.tidy(how, cx);
                        })));
                    }
                }
                if self.selected.iter().any(|id| self.node(id).is_some_and(|n| n["kind"] == "draft")) {
                    body = body
                        .child(item("play", "canvas.menu.generate").on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.request_run(cx);
                        })))
                        .child(item("edit-return", "canvas.menu.bypass").on_click(cx.listener(|this, _, _, cx| {
                            this.panel = None;
                            this.bypass(cx);
                        })));
                }
                body = body.child(
                    item("delete", "canvas.menu.removeFromCanvas")
                        .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Remove, window, cx))),
                );
            }
            Panel::Mode => {
                body = body
                    .child(div().p(px(8.)).t_body().child(t(if self.auto { "canvas.mode.freeText" } else { "canvas.mode.autoText" })))
                    .child(
                        button::primary("switch-layout", t(if self.auto { "canvas.mode.freeOk" } else { "canvas.mode.autoOk" }))
                            .on_click(cx.listener(|this, _, _, cx| this.switch_mode(cx))),
                    );
            }
            Panel::Remove => {
                body = body
                    .child(div().p(px(8.)).t_body().child(t_with("canvas.remove.text", &[("count", self.selected.len().to_string())])))
                    .child(
                        button::danger("remove-nodes", t("canvas.remove.ok"))
                            .on_click(cx.listener(|this, _, _, cx| this.remove(false, cx))),
                    );
            }
            Panel::Nodes => {
                body = body.child(div().flex_none().child(ui::field::input(&self.filter, window, cx)));
                let found = self.matches(cx);
                if found.is_empty() {
                    body = body.child(div().p(px(10.)).t_caption().child(t("canvas.find.empty")));
                }
                for n in found {
                    let id = key(n).to_owned();
                    let content = prompt(n).replace('\n', " ");
                    let name = if content.is_empty() { title(n) } else { format!("{} · {content}", title(n)) };
                    body = body.child(
                        row(SharedString::from(format!("goto-{id}")), "zoom-focus", name, p)
                            .on_click(cx.listener(move |this, _, window, cx| this.reveal(id.clone(), window, cx))),
                    );
                }
            }
            Panel::Groups => {
                body = body.child(item("plus", "canvas.menu.newGroup").on_click(cx.listener(|this, _, _, cx| this.group(false, cx))));
                for group in &self.groups {
                    let id = key(group).to_owned();
                    let members = array(&group["members"]).iter().filter_map(|k| k.as_str().map(str::to_owned)).collect::<Vec<_>>();
                    let visible = group["hidden"] != true;
                    let path = format!("/api/canvas/groups/{id}");
                    let delete = path.clone();
                    body =
                        body.child(
                            div()
                                .h_flex()
                                .flex_none()
                                .items_center()
                                .child(
                                    tool(
                                        SharedString::from(format!("visible-{id}")),
                                        if visible { "eye" } else { "eye-off" },
                                        "canvas.groups.show",
                                        visible,
                                        p,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.send(Method::PATCH, path.clone(), json!({"hidden":visible}), cx)
                                    })),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("members-{id}")))
                                        .flex_1()
                                        .t_body()
                                        .truncate()
                                        .cursor_pointer()
                                        .child(group["name"].as_str().unwrap_or_default().to_owned())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.select(members.clone(), cx);
                                            this.fit(true);
                                            this.viewport_changed(cx);
                                        })),
                                )
                                .child(
                                    tool(SharedString::from(format!("delete-{id}")), "close", "canvas.groups.delete", false, p).on_click(
                                        cx.listener(move |this, _, _, cx| this.send(Method::DELETE, delete.clone(), Value::Null, cx)),
                                    ),
                                ),
                        );
                }
            }
            Panel::Help => {
                for (binding, label) in [
                    ("V / H", "selectTool"),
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
            Panel::Templates => {
                if self.templates.is_empty() {
                    body = body.child(div().t_body().p(px(12.)).child(t(if self.fetching {
                        "canvas.addTo.loading"
                    } else {
                        "canvas.templates.empty"
                    })));
                }
                for temp in &self.templates {
                    let content = temp["content"].clone();
                    body = body.child(
                        row(
                            SharedString::from(format!("template-{}", key(temp))),
                            "cube",
                            temp["name"].as_str().unwrap_or_default().to_owned(),
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| this.insert_pieces(&content, None, cx))),
                    );
                }
            }
            Panel::Library => {
                if self.library.is_empty() {
                    body = body.child(div().t_body().p(px(12.)).child(t(if self.fetching {
                        "canvas.addTo.loading"
                    } else {
                        "canvas.add.empty"
                    })));
                }
                for (i, entry) in self.library.iter().enumerate() {
                    let image = entry["image"].as_str().and_then(|path| self.store.read(cx).image(path));
                    let name =
                        entry["title"].as_str().filter(|s| !s.is_empty()).or_else(|| entry["id"].as_str()).unwrap_or_default().to_owned();
                    let value = entry["entry"].clone();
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
                            .on_click(cx.listener(move |this, _, _, cx| this.place(value.clone(), cx))),
                    );
                }
            }
        }
        let width = 300.;
        let height = (self.size.1 - 58.).clamp(150., 490.);
        let (x, y) = self.anchor.unwrap_or((72., 60.));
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
            .child(div().h_flex().items_center().justify_between().pl(px(10.)).flex_none().t_body_strong().child(t(label)).child(close))
            .child(body)
            .into_any_element()
    }
}
