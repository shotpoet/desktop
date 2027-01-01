//! 素材与角色面板，点击已放置的文件定位到现有节点

use super::*;
use crate::stages::storyboard::player::ShotPlayer;

struct Photo(std::sync::Arc<Image>);

impl Render for Photo {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        img(self.0.clone()).size_full().object_fit(ObjectFit::Contain)
    }
}

fn option(id: &'static str, index: usize, label: &str, selected: bool, p: Palette) -> Stateful<Div> {
    div()
        .id((id, index))
        .h(px(30.))
        .flex_1()
        .min_w_0()
        .flex()
        .items_center()
        .justify_center()
        .px(px(3.))
        .rounded(px(8.))
        .t_caption()
        .text_color(if selected { p.primary } else { p.secondary })
        .when_else(selected, |el| el.bg(p.surface).shadow(p.thumb()), |el| el.cursor_pointer().hover(|d| d.text_color(p.primary)))
        .child(div().truncate().child(t(label)))
}

fn tabs(p: Palette) -> Div {
    div().h_flex().flex_none().rounded(px(10.)).p(px(2.)).bg(p.surface_hover)
}

impl Canvas {
    pub(in crate::canvas::panels) fn resource_panel(&self, panel: Panel, window: &Window, cx: &Context<Self>) -> AnyElement {
        if !self.owner() || self.denied {
            return div().into_any_element();
        }
        let p = cx.theme();
        let lib = &self.library;
        let characters = lib.tab(panel);
        let picking = lib.picker(panel);
        let editor = lib.editor.as_ref().filter(|_| characters && picking.is_none());
        let picture = lib.picture.as_ref().filter(|_| characters && editor.is_none());
        let Rect { x, y, w, h } = self.flyout_rect(panel);
        let left = x.min(self.size.0 - w - 14. - self.inspector_width()).max(8.);
        let top = y.min(self.size.1 - h - 20.).max(8.);
        let mut card = div()
            .id("board-panel")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .max_h(px(h))
            .v_flex()
            .p(px(8.))
            .gap(px(6.))
            .rounded(px(16.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.popover())
            .occlude()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key != "escape" || this.viewer.is_some() {
                    return;
                }
                cx.stop_propagation();
                if this.library.picker(panel).is_some() {
                    this.leave_picker(window, cx);
                } else {
                    this.panel = None;
                    this.library.grab = None;
                    this.library.preview = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                }
            }));
        let mut header = div().h_flex().items_center().flex_none().gap(px(4.));
        if picture.is_some() {
            header = header.child(div().pl(px(8.)).flex_1().truncate().t_body_strong().child(t("canvasLibrary.saveLook")));
        } else if let Some(edit) = editor {
            header = header.child(div().pl(px(8.)).flex_1().truncate().t_body_strong().child(t(if edit.existing() {
                "canvasLibrary.edit"
            } else {
                "canvasLibrary.new"
            })));
        } else if panel == Panel::Library && picking.is_none() {
            header =
                header.child(tabs(p).flex_1().children(["library.title", "canvasLibrary.title"].iter().enumerate().map(|(i, label)| {
                    option("library-tab", i, label, characters == (i == 1), p).on_click(cx.listener(move |this, _, window, cx| {
                        if this.library.show_characters == (i == 1) {
                            return;
                        }
                        this.library.show_characters = i == 1;
                        this.clear_search(window, cx);
                        this.reset_resources(cx);
                        if i == 1 {
                            this.fetch_characters(cx);
                        } else if this.library.source == Source::Collections {
                            this.fetch_collections(cx);
                        }
                    }))
                })));
        } else {
            if picking.is_some() {
                header = header.child(
                    tool("library-back", "chevron-left", "common.back", false, p)
                        .on_click(cx.listener(|this, _, window, cx| this.leave_picker(window, cx))),
                );
            }
            let label = match picking {
                Some(Pick::Look) => "canvasLibrary.addLook",
                Some(Pick::Sample) => "canvasLibrary.chooseSample",
                None if panel == Panel::Inputs && self.choosing_version_source() => "canvas.plus.newSource",
                None if panel == Panel::Inputs && self.cut.adding => "canvas.cut.addReference",
                None if panel == Panel::Inputs => "canvas.wire.addInput",
                _ => "canvas.node.replace",
            };
            header = header.child(div().pl(px(4.)).flex_1().min_w_0().truncate().t_body_strong().child(t(label)));
        }
        let list_characters = characters && editor.is_none() && picking.is_none();
        let files = if editor.is_none() && !list_characters { self.resource_items(panel, cx) } else { Vec::new() };
        let rows = if list_characters && !(picture.is_some() && lib.character_error) { self.matching_characters(cx) } else { Vec::new() };
        if editor.is_none() {
            let count = if list_characters {
                rows.len()
            } else if lib.source == Source::Collections && lib.catalog.active().is_none() {
                lib.catalog.matching(&lib.query(cx)).count()
            } else {
                files.len()
            };
            header = header.child(div().t_caption().text_color(p.tertiary).child(count.to_string())).child(
                tool("library-reload", "sync", "canvasLibrary.refresh", false, p).on_click(cx.listener(move |this, _, _, cx| {
                    if list_characters {
                        this.fetch_characters(cx);
                    } else {
                        this.fetch_resources(cx);
                        if this.library.source == Source::Collections {
                            this.fetch_collections(cx);
                        }
                    }
                })),
            );
        }
        card = card.child(header.child(tool("canvas-panel-close", "close", "common.close", false, p).on_click(cx.listener(
            |this, _, window, cx| {
                this.panel = None;
                this.library.grab = None;
                this.library.preview = None;
                this.focus.focus(window, cx);
                cx.notify();
            },
        ))));
        if panel == Panel::Replace {
            let hint = div().flex_none().px(px(6.)).t_caption();
            if !self.replacement_current(cx) {
                return card.child(hint.text_color(p.warning).child(t("canvasReplace.changed"))).into_any_element();
            }
            let kind = self.resource_kind(panel);
            card = card.child(hint.text_color(p.secondary).child(t(&format!("canvas.node.replaceFormats.{kind}"))));
            if lib.replacement.as_ref().is_some_and(|source| source.drops_images(self)) {
                card = card.child(div().flex_none().px(px(6.)).t_caption().text_color(p.warning).child(t("canvasReplace.video")));
            }
        }
        if characters && let Some(team) = &self.store.read(cx).account.workspace {
            let name = if team.name.is_empty() { &team.key } else { &team.name };
            card = card.child(
                div()
                    .flex_none()
                    .px(px(6.))
                    .t_caption()
                    .truncate()
                    .text_color(p.secondary)
                    .child(t_with("canvasLibrary.teamShared", &[("team", name.clone())])),
            );
        }
        if let Some(source) = picture {
            let current = source.origin.current(self);
            card = card.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(4.))
                    .flex_none()
                    .child(div().size(px(46.)).rounded(px(8.)).overflow_hidden().child(self.resource_cover(&source.item, p, cx)))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .t_caption()
                            .text_color(if current { p.secondary } else { p.warning })
                            .child(t(if current { "canvasLibrary.chooseRole" } else { "canvasLibrary.sourceChanged" })),
                    ),
            );
        }
        if let Some(edit) = editor {
            card = card.child(self.character_editor(edit, cx));
        } else {
            let mut search =
                div().h_flex().items_center().flex_none().gap(px(4.)).when_some(lib.search.as_ref(), |el, input| {
                    el.child(div().flex_1().min_w_0().child(ui::field::input(input, window, cx)))
                });
            if list_characters {
                search = search.child(
                    button::outline("new-character", t("canvasLibrary.new"))
                        .small()
                        .disabled(lib.saving() || picture.is_some_and(|source| !source.origin.current(self)))
                        .on_click(cx.listener(|this, _, window, cx| this.edit_character(None, window, cx))),
                );
            } else if (panel != Panel::Library || picking.is_some()) && !self.cut.adding {
                search = search.child(button::outline("library-upload", t("canvas.add.upload")).small().icon("upload").on_click(
                    cx.listener(move |this, _, window, cx| match panel {
                        Panel::Replace => this.replace_file(cx),
                        Panel::Inputs => this.pick_files(true, cx),
                        _ => this.upload_character_file(window, cx),
                    }),
                ));
            }
            card = card.child(search);
            if !list_characters {
                card = card.child(self.source_filter(p, cx));
                if lib.source == Source::Collections {
                    let Some(active) = lib.catalog.active().filter(|_| !lib.catalog.loading()) else {
                        return card.child(self.collection_picker(p, cx)).into_any_element();
                    };
                    card = card.child(self.collection_title(active.name.clone(), p, cx));
                }
                if panel != Panel::Replace && picking.is_none() {
                    card = card.child(self.kind_filter(p, cx));
                }
            }
            let failed = if list_characters { lib.character_error } else { lib.failed() };
            let loading = if list_characters { lib.loading_characters.is_some() } else { lib.reading.is_some() };
            if failed {
                card = card.child(
                    div()
                        .h_flex()
                        .items_center()
                        .flex_none()
                        .gap(px(6.))
                        .px(px(4.))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.warning).t_caption().child(t(if list_characters {
                            "canvasLibrary.loadFailed"
                        } else {
                            "canvas.addTo.loadFailed"
                        })))
                        .child(button::outline("retry-resources", t("common.retry")).small().disabled(loading).on_click(cx.listener(
                            move |this, _, _, cx| if list_characters { this.fetch_characters(cx) } else { this.fetch_resources(cx) },
                        ))),
                );
            }
            if files.is_empty() && rows.is_empty() && !failed {
                let query = lib.query(cx);
                let message = if loading {
                    t("canvas.addTo.loading")
                } else if !query.is_empty() {
                    t_with("library.empty.search", &[("query", query)])
                } else {
                    t(if list_characters {
                        "canvasLibrary.empty"
                    } else if !self.resource_kind(panel).is_empty() {
                        "library.empty.filters"
                    } else {
                        match lib.source {
                            Source::Project => "canvasLibrary.emptyProject",
                            Source::Generated => "library.empty.filters",
                            Source::Uploaded => "library.empty.uploaded",
                            Source::Favorites => "library.empty.favorites",
                            Source::Collections => "library.empty.collection",
                        }
                    })
                };
                card = card.child(div().p(px(8.)).t_caption().text_color(p.tertiary).child(message));
            }
            let mut list = div().id("library-grid").min_h_0().overflow_y_scroll().track_scroll(&lib.scroll);
            if let Some(source) = picture {
                list = list.children(
                    rows.into_iter().enumerate().map(|(index, character)| self.look_destination(index, character, source, p, cx)),
                );
            } else if list_characters {
                list = list
                    .children(rows.into_iter().enumerate().map(|(index, character)| self.character_row(index, character, w - 16., p, cx)));
            } else {
                let more = files.len() > lib.count;
                list = list.child(self.resource_tiles(panel, files.into_iter().take(lib.count), 3, w - 16., cx)).when(more, |el| {
                    el.on_scroll(cx.listener(|this, _, _, cx| {
                        let lib = &mut this.library;
                        if lib.scroll.max_offset().y + lib.scroll.offset().y < px(240.) {
                            lib.count += PAGE;
                            this.load_thumbnails(cx);
                            cx.notify();
                        }
                    }))
                });
            }
            card = card.child(list);
        }
        let Some(grab) = lib.grab.as_ref().filter(|_| panel == Panel::Library) else { return card.into_any_element() };
        let bounds = Rect { x: left, y: top, w, h };
        div()
            .absolute()
            .inset_0()
            .child(card)
            .child(
                div()
                    .id("library-grab")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .cursor(CursorStyle::ClosedHand)
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                        let pos = this.local(event.position);
                        if let Some(grab) = &mut this.library.grab
                            && (pos.0 - grab.start.0).hypot(pos.1 - grab.start.1) >= 4.
                        {
                            grab.current = Some(pos);
                            cx.notify();
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                            let point = this.local(event.position);
                            let Some(grab) = this.library.grab.take() else { return };
                            let (width, height) = this.visible_size();
                            let inside =
                                (bounds.x..bounds.x + bounds.w).contains(&point.0) && (bounds.y..bounds.y + bounds.h).contains(&point.1);
                            if grab.current.is_none() || (!inside && (0.0..width).contains(&point.0) && (0.0..height).contains(&point.1)) {
                                this.choose_resource(panel, &grab.item, grab.current.map(|_| point), window, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.library.grab = None;
                            cx.notify();
                        }),
                    )
                    .when_some(grab.current, |el, (x, y)| {
                        el.child(
                            div()
                                .absolute()
                                .left(px(x - 44.))
                                .top(px(y - 44.))
                                .size(px(88.))
                                .rounded(px(10.))
                                .shadow(p.popover())
                                .bg(p.surface)
                                .overflow_hidden()
                                .opacity(0.9)
                                .child(self.resource_cover(&grab.item, p, cx)),
                        )
                    }),
            )
            .into_any_element()
    }

    pub(super) fn clear_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.library.search {
            input.update(cx, |s, cx| s.set_value("", window, cx));
        }
    }

    fn source_filter(&self, p: Palette, cx: &Context<Self>) -> Div {
        let choices = [
            (Source::Project, "canvasLibrary.project"),
            (Source::Generated, "library.sources.generated"),
            (Source::Uploaded, "library.sources.uploaded"),
            (Source::Favorites, "library.sources.favorites"),
        ];
        tabs(p)
            .children(choices.into_iter().enumerate().map(|(i, (source, label))| {
                option("library-source", i, label, self.library.source == source, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.library.source = source;
                    this.reset_resources(cx);
                }))
            }))
            .child(
                tool("library-collections", "nav-library", "library.sources.collections", self.library.source == Source::Collections, p)
                    .on_click(cx.listener(|this, _, window, cx| this.choose_collections(window, cx))),
            )
    }

    fn kind_filter(&self, p: Palette, cx: &Context<Self>) -> Div {
        tabs(p).children(
            [("", "canvas.list.allKinds"), ("image", "common.image"), ("video", "common.video"), ("audio", "common.audio")]
                .into_iter()
                .enumerate()
                .map(|(i, (kind, label))| {
                    option("library-kind", i, label, self.library.kind == kind, p).on_click(cx.listener(move |this, _, _, cx| {
                        this.library.kind = kind;
                        this.reset_resources(cx);
                    }))
                }),
        )
    }

    fn placed_resource(&self, item: &Item) -> Option<String> {
        self.nodes
            .iter()
            .find(|node| {
                if item.generation.is_empty() {
                    node["kind"] == "asset" && node["upload"]["output"]["id"] == item.id()
                } else {
                    node["kind"] == "generation" && node["generation"]["key"] == item.generation
                }
            })
            .map(|n| key(n).to_owned())
    }

    pub(in crate::canvas::panels) fn add_resource(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.closing {
            return;
        }
        if let Some(id) = self.placed_resource(item) {
            self.panel = None;
            self.anchor = None;
            self.reveal(id, window, cx);
            toast::show(cx, t("canvas.alreadyHere"), false);
        } else {
            self.place_resource(item.entry(), &item.kind, &item.output, cx);
        }
    }

    fn choose_resource(&mut self, panel: Panel, item: &Item, at: Option<XY>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.panel != Some(panel) || self.closing {
            return;
        }
        match panel {
            Panel::Replace => {
                if self.library.reading.is_some() {
                    return toast::show(cx, t("canvas.addTo.loading"), false);
                }
                let origin = if item.generation.is_empty() { Source::Uploaded } else { Source::Generated };
                if self.library.failed.contains(&origin)
                    || !self.resource_items(panel, cx).iter().any(|current| current.id() == item.id() && current.kind == item.kind)
                {
                    return toast::error(cx, t("canvasLibrary.loadFailed"));
                }
                self.choose_replacement(&item.input(), window, cx)
            }
            Panel::Inputs if self.cut.adding => self.add_cut_reference(item, cx),
            Panel::Inputs => {
                let mut input = item.input();
                input["aspect"] = item.output["aspect"].clone();
                self.add_library_input(&input, cx);
            }
            _ if self.library.picker(panel).is_some() => self.pick_character_file(item, window, cx),
            _ => {
                if let Some(id) = self.placed_resource(item) {
                    self.reveal(id, window, cx);
                    if at.is_some() {
                        toast::show(cx, t("canvas.alreadyHere"), false);
                    }
                } else {
                    if at.is_some() {
                        self.anchor = at;
                    }
                    self.place_resource(item.entry(), &item.kind, &item.output, cx);
                }
                self.panel = Some(Panel::Library);
                cx.notify();
            }
        }
    }

    pub(super) fn resource_cover(&self, item: &Item, p: Palette, cx: &App) -> Div {
        let image = item.cover().and_then(|path| self.store.read(cx).image(&path));
        let placeholder = match item.kind.as_str() {
            "audio" => "sound",
            "video" => "type-video",
            _ => "type-image",
        };
        div().size_full().bg(p.surface_hover).v_flex().items_center().justify_center().gap(px(4.)).map(|el| {
            if let Some(image) = image {
                el.child(img(image).size_full().object_fit(ObjectFit::Cover))
            } else {
                el.child(icon(placeholder, 22, p.tertiary))
                    .child(div().w_full().px(px(5.)).t_caption().truncate().text_color(p.secondary).child(item.name.clone()))
            }
        })
    }

    pub(super) fn resource_tiles<'a>(
        &self,
        panel: Panel,
        items: impl Iterator<Item = &'a Item>,
        columns: usize,
        width: f32,
        cx: &Context<Self>,
    ) -> Div {
        let side = ((width + 4.) / columns as f32 - 4.).floor().max(30.);
        let p = cx.theme();
        let com = self.client(cx).is_com();
        let items: Vec<_> = items.collect();
        div().v_flex().gap(px(4.)).children(items.chunks(columns).enumerate().map(|(row, items)| {
            div().h_flex().gap(px(4.)).flex_none().children(items.iter().enumerate().map(|(column, item)| {
                let item = (*item).clone();
                let index = row * columns + column;
                let placed = self.placed_resource(&item).is_some() && self.library.picker(panel).is_none();
                let title = if placed { format!("{} · {}", item.name, t("canvas.alreadyHere")) } else { item.name.clone() };
                let preview = item.clone();
                div()
                    .id(if panel == Panel::Replace {
                        ElementId::Name(SharedString::from(format!("replace-item-{}", item.id())))
                    } else {
                        ("lib-entry", index).into()
                    })
                    .group("library-tile")
                    .relative()
                    .size(px(side))
                    .flex_none()
                    .overflow_hidden()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .tooltip(ui::tooltip::text(title))
                    .child(self.resource_cover(&item, p, cx))
                    .child(
                        div()
                            .absolute()
                            .bottom(px(4.))
                            .left(px(4.))
                            .v_flex()
                            .items_start()
                            .gap(px(2.))
                            .when(com && item.ai_generated, |el| el.child(ui::ai_label::generated(p)))
                            .when(item.kind == "video", |el| {
                                let seconds = num(&item.output["duration"]) as u32;
                                el.child(
                                    div()
                                        .h_flex()
                                        .items_center()
                                        .gap(px(3.))
                                        .rounded(px(5.))
                                        .px(px(4.))
                                        .bg(p.overlay_image)
                                        .text_color(p.on_image)
                                        .t_caption()
                                        .child(icon("play", 12, p.on_image))
                                        .when(seconds > 0, |el| el.child(format!("{}:{:02}", seconds / 60, seconds % 60))),
                                )
                            }),
                    )
                    .when(panel == Panel::Library && self.library.picker(panel).is_none() && self.can_import(cx), |el| {
                        let entry = item.entry();
                        let id = item.id().to_owned();
                        el.child(
                            div()
                                .id(("lib-transfer", index))
                                .absolute()
                                .bottom(px(4.))
                                .right(px(4.))
                                .size(px(23.))
                                .rounded(px(8.))
                                .bg(p.overlay_image)
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.)
                                .group_hover("library-tile", |d| d.opacity(1.))
                                .child(icon("nav-canvas", 14, p.on_image))
                                .tooltip(ui::tooltip::text(t("canvas.addTo.title")))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_transfer(None, entry.clone(), id.clone(), window, cx);
                                })),
                        )
                    })
                    .when(placed, |el| {
                        el.child(
                            div()
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(20.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded_full()
                                .bg(p.accent)
                                .child(icon("check", 12, p.inverse)),
                        )
                    })
                    .when(item.original().is_some(), |el| {
                        el.child(
                            div()
                                .id(("lib-preview", index))
                                .absolute()
                                .top(px(4.))
                                .left(px(4.))
                                .size(px(23.))
                                .rounded(px(8.))
                                .bg(p.overlay_image)
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.)
                                .group_hover("library-tile", |d| d.opacity(1.))
                                .child(icon(if item.kind == "image" { "eye" } else { "play" }, 14, p.on_image))
                                .tooltip(ui::tooltip::text(t("canvasLibrary.preview")))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.preview_resource(&preview, cx);
                                })),
                        )
                    })
                    .map(|el| {
                        if panel == Panel::Library && self.library.picker(panel).is_none() {
                            el.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    cx.stop_propagation();
                                    this.library.grab = Some(Grab { item: item.clone(), start: this.local(event.position), current: None });
                                    cx.notify();
                                }),
                            )
                        } else {
                            el.on_click(cx.listener(move |this, _, window, cx| this.choose_resource(panel, &item, None, window, cx)))
                        }
                    })
            }))
        }))
    }

    pub(super) fn preview_resource(&mut self, item: &Item, cx: &mut Context<Self>) {
        if !self.owner() || self.denied {
            return;
        }
        let Some(path) = item.original().map(str::to_owned) else { return };
        let client = self.client(cx);
        self.library.preview = None;
        if item.kind != "image" {
            let (url, headers) = client.file_source(&path);
            let poster = item.cover().and_then(|path| self.store.read(cx).image(&path)).map(ImageSource::from);
            let width = num(&item.output["width"]);
            let height = num(&item.output["height"]);
            let ratio = if width > 0. && height > 0. { width / height } else { 16. / 9. };
            let duration = num(&item.output["duration"]) as f64;
            self.viewer =
                Some(cx.new(|cx| ShotPlayer::new(shotpoet_player::Source::url(url, headers), poster, ratio, duration, cx)).into());
            cx.notify();
            return;
        }
        let panel = self.panel;
        self.library.preview = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.bytes(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.library.preview = None;
                if !this.owner() || this.denied || this.panel != panel || this.viewer.is_some() {
                    return;
                }
                if let Some(image) =
                    result.ok().and_then(Result::ok).and_then(|(data, format)| crate::images::decode(data, format.as_deref()))
                {
                    this.viewer = Some(cx.new(|_| Photo(image)).into());
                } else {
                    toast::error(cx, t("canvasLibrary.previewFailed"));
                }
                cx.notify();
            });
        }));
    }
}
