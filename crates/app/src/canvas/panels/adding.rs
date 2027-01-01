//! 空白处的添加菜单。没有输入时列出固定操作，输入后列出匹配的节点、工具、模板与资源库素材

use super::{resources::Item, *};
use crate::ui::wash::Wash as _;
use gpui_kit::component::input::Input;

/// 搜索时列出的资源库素材上限
const MATCHES: usize = 12;

type Run = Rc<dyn Fn(&mut Canvas, &mut Window, &mut Context<Canvas>)>;

#[derive(Default)]
pub(in crate::canvas) struct Adding {
    input: Option<Entity<InputState>>,
    // 当前项在可选项中的次序
    active: Option<usize>,
    scroll: ScrollHandle,
    // 本次打开后已读取模板与资源库
    fetched: bool,
}

pub(super) struct Choice {
    id: SharedString,
    glyph: &'static str,
    label: String,
    note: Option<String>,
    cover: Option<String>,
    /// 已开启的选项带勾选标记
    on: bool,
    run: Run,
}

pub(super) enum Line {
    Head(&'static str),
    Rule,
    View(AnyElement),
    Item(Choice),
}

fn choice(glyph: &'static str, name: &'static str, run: impl Fn(&mut Canvas, &mut Window, &mut Context<Canvas>) + 'static) -> Choice {
    Choice { id: name.into(), glyph, label: t(name), note: None, cover: None, on: false, run: Rc::new(run) }
}

fn item(glyph: &'static str, name: &'static str, run: impl Fn(&mut Canvas, &mut Window, &mut Context<Canvas>) + 'static) -> Line {
    Line::Item(choice(glyph, name, run))
}

fn new_frame(canvas: &mut Canvas, _: &mut Window, cx: &mut Context<Canvas>) {
    let center = canvas.anchor.take().unwrap_or_else(|| canvas.center());
    canvas.panel = None;
    canvas.create_frame(Some(center), cx);
}

impl Canvas {
    pub(super) fn can_search_additions(&self) -> bool {
        self.panel == Some(Panel::Add) && !self.read_only && self.main_source().is_none()
    }

    pub(in crate::canvas) fn search_additions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_search_additions() {
            return;
        }
        let input = self.adding.input.clone().unwrap_or_else(|| {
            let input = cx.new(|cx| InputState::new(window, cx));
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    this.additions_changed(cx);
                }
            })
            .detach();
            input
        });
        let hint = t(if self.owner() { "desktop.canvas.searchNodes" } else { "common.search" });
        input.update(cx, |input, cx| {
            input.set_placeholder(hint, window, cx);
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        self.adding = Adding { input: Some(input), ..Default::default() };
        cx.notify();
    }

    fn additions_query(&self, cx: &App) -> String {
        let input = self.adding.input.as_ref().filter(|_| self.can_search_additions());
        input.map(|input| input.read(cx).value().trim().to_lowercase()).unwrap_or_default()
    }

    fn additions_changed(&mut self, cx: &mut Context<Self>) {
        let empty = self.additions_query(cx).is_empty();
        self.adding.active = (!empty).then_some(0);
        self.adding.scroll = ScrollHandle::new();
        if !empty && !self.adding.fetched {
            self.adding.fetched = true;
            self.fetch_additions(cx);
        }
        self.load_thumbnails(cx);
        cx.notify();
    }

    fn fetch_additions(&mut self, cx: &mut Context<Self>) {
        self.fetch_resources(cx);
        if self.realtime() {
            self.fetch_templates(cx);
        }
    }

    fn matching_resources<'a>(&'a self, query: &'a str) -> impl Iterator<Item = &'a Item> {
        self.library.prompt_files(query).filter(|_| self.owner()).take(MATCHES)
    }

    pub(super) fn addition_covers(&self, cx: &App) -> Vec<String> {
        let query = self.additions_query(cx);
        if query.is_empty() { Vec::new() } else { self.matching_resources(&query).filter_map(Item::cover).collect() }
    }

    fn matching_additions(&self, query: &str, cx: &Context<Self>) -> Vec<Line> {
        let owner = self.owner();
        let models = &self.store.read(cx).acct.models;
        let mut nodes = vec![];
        for (kind, node, glyph, name) in
            [(Kind::Image, "image", "picture", "canvas.add.image"), (Kind::Video, "video", "clapper", "canvas.add.video")]
        {
            if models.iter().any(|model| model.kind == kind) {
                nodes.push(choice(glyph, name, move |this, _, cx| this.create(node, None, cx)));
            }
        }
        if self.realtime() {
            nodes.extend([
                choice("text-node", "canvas.labels.text", |this, _, cx| this.create("text", None, cx)),
                choice("agent-script", "canvas.labels.script", |this, _, cx| this.create("script", None, cx)),
                choice("director", "canvas.director.label", |this, _, cx| this.new_director(cx)),
                choice("type-video", "canvasMotion.title", |this, _, cx| this.new_motion(cx)),
            ]);
            if self.new_audio_operation().is_some() {
                nodes.push(choice("music", "common.audio", |this, _, cx| this.create("audio", None, cx)));
            }
        }
        let mut tools = vec![];
        if owner {
            tools.push(choice("upload", "canvas.add.upload", |this, _, cx| this.pick_files(false, cx)));
            tools.push(choice("nav-library", "canvas.menu.addFromLibrary", |this, window, cx| this.open_panel(Panel::Library, window, cx)));
        }
        if self.realtime() {
            tools.push(choice("frame", "canvas.menu.newFrame", new_frame));
        }
        tools.push(choice("copy", "canvas.menu.paste", |this, _, cx| this.paste(cx)));
        let mut saved = vec![];
        if owner && self.realtime() {
            saved.extend(self.manage.templates.items().iter().map(|item| {
                let content = item["content"].clone();
                Choice {
                    id: format!("add-template-{}", key(item)).into(),
                    glyph: "cube",
                    label: item["name"].as_str().unwrap_or_default().to_owned(),
                    note: Some(t_with("canvas.templates.nodes", &[("count", array(&content["nodes"]).len().to_string())])),
                    cover: None,
                    on: false,
                    run: Rc::new(move |this, _, cx| this.insert_pieces(&content, cx)),
                }
            }));
            saved.push(choice("sliders", "canvas.templates.manage", |this, window, cx| this.open_panel(Panel::Templates, window, cx)));
        }
        let files = self.matching_resources(query).map(|file| {
            let entry = file.clone();
            Choice {
                id: format!("add-file-{}", file.id()).into(),
                glyph: match file.kind.as_str() {
                    "audio" => "sound",
                    "video" => "type-video",
                    _ => "type-image",
                },
                label: file.name.clone(),
                note: None,
                cover: file.cover(),
                on: false,
                run: Rc::new(move |this, window, cx| this.add_resource(&entry, window, cx)),
            }
        });
        let mut lines = vec![];
        for (head, items) in [("canvas.add.nodes", nodes), ("canvas.add.tools", tools), ("canvas.templates.title", saved)] {
            let title = t(head).to_lowercase();
            let mut found = items.into_iter().filter(|item| title.contains(query) || item.label.to_lowercase().contains(query)).peekable();
            if found.peek().is_some() {
                lines.push(Line::Head(head));
                lines.extend(found.map(Line::Item));
            }
        }
        let mut files = files.peekable();
        if files.peek().is_some() {
            lines.push(Line::Head("canvas.add.library"));
            lines.extend(files.map(Line::Item));
        }
        let p = cx.theme();
        if owner && (self.library.unread() || self.manage.templates.failed()) {
            lines.push(Line::View(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .p(px(10.))
                    .child(div().flex_1().min_w_0().t_caption().text_color(p.warning).child(t("canvas.addTo.loadFailed")))
                    .child(
                        button::outline("retry-additions", t("common.retry"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.fetch_additions(cx))),
                    )
                    .into_any_element(),
            ));
        } else if lines.is_empty() {
            let loading = owner && (self.library.reading() || self.manage.templates.loading());
            let text = t(if loading { "canvas.addTo.loading" } else { "canvas.add.empty" });
            lines.push(Line::View(div().p(px(10.)).t_caption().text_color(p.tertiary).child(text).into_any_element()));
        }
        lines
    }

    fn fixed_additions(&self, cx: &Context<Self>) -> Vec<Line> {
        let mut lines = vec![];
        for (kind, glyph, name) in [
            ("text", "text-node", "canvas.labels.text"),
            ("image", "picture", "canvas.add.image"),
            ("video", "clapper", "canvas.add.video"),
            ("audio", "music", "common.audio"),
            ("script", "agent-script", "desktop.canvas.script"),
        ] {
            if matches!(kind, "image" | "video") || (self.realtime() && (kind != "audio" || self.new_audio_operation().is_some())) {
                lines.push(item(glyph, name, move |this, _, cx| this.add_node(kind, cx)));
            }
        }
        if self.realtime() {
            lines.extend(self.fixed_retry(true, false, cx).map(Line::View));
        }
        if self.owner() {
            lines.extend([
                item("scissors", "desktop.canvas.editor", |this, window, cx| this.toggle_cut(false, window, cx)),
                Line::Rule,
                item("upload", "canvas.add.upload", |this, _, cx| this.pick_files(false, cx)),
                item("folder", "desktop.canvas.fromAssets", |this, window, cx| this.open_panel(Panel::Library, window, cx)),
            ]);
        }
        lines
    }

    /// 新建节点，面板固定时保持打开
    fn add_node(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        if self.tools.auto_wire && self.sources.is_empty() && matches!(kind, "image" | "video") && self.usable_selection() == 1 {
            self.sources = self.selected.clone();
        }
        let keep = self.tools.keep_adding && self.sources.is_empty();
        self.create(kind, None, cx);
        if keep {
            self.panel = Some(Panel::Add);
            self.anchor = None;
        }
    }

    /// 全部功能：创作、整理与画布设置，只读时只列出浏览相关的操作
    pub(super) fn all_tools(&self) -> Vec<Line> {
        let mut lines = vec![];
        if !self.read_only {
            lines.push(Line::Head("desktop.canvas.create"));
            if self.owner() && self.realtime() {
                lines.push(item("cube", "canvas.templates.title", |this, window, cx| this.open_panel(Panel::Templates, window, cx)));
            }
            if self.realtime() {
                lines.extend([
                    item("type-video", "canvasMotion.new", |this, _, cx| this.new_motion(cx)),
                    item("director", "canvas.director.new", |this, _, cx| this.new_director(cx)),
                    item("frame", "canvas.menu.newFrame", new_frame),
                ]);
            }
            lines.push(item("group", "canvas.header.group", |this, _, cx| {
                this.panel = None;
                this.group(false, cx);
            }));
            if self.realtime() {
                lines.push(item("chat-plus", "canvas.comments.add", |this, _, cx| {
                    this.panel = None;
                    this.toggle_comments(cx);
                }));
            }
            lines.push(item("copy", "canvas.menu.paste", |this, _, cx| this.paste(cx)));
            lines.push(Line::Rule);
        }
        lines.push(Line::Head("desktop.canvas.view"));
        lines.extend(self.board_actions());
        lines.push(Line::Rule);
        lines.push(Line::Head("desktop.canvas.options"));
        if !self.read_only {
            let (glyph, mode) = if self.auto { ("layout-auto", "canvas.header.auto") } else { ("layout-free", "canvas.header.free") };
            let mut choice = choice(glyph, "canvas.header.mode", |this, window, cx| this.open_panel(Panel::Mode, window, cx));
            choice.note = Some(t(mode));
            lines.push(Line::Item(choice));
        }
        let position = format!("canvas.toolbar.{}", self.tools.dock);
        let mut dock = choice("crafts", "canvas.toolbar.position", |this, window, cx| this.open_panel(Panel::Dock, window, cx));
        dock.note = ["left", "right", "top", "bottom"].contains(&self.tools.dock).then(|| t(&position));
        let mut labels = choice("text-node", "desktop.canvas.labels", |this, _, cx| {
            this.tools.labels = !this.tools.labels;
            this.tools.save();
            cx.notify();
        });
        labels.on = self.tools.labels;
        let glyph = if self.tools.sound { "sound" } else { "sound-off" };
        let mut sound = choice(glyph, "canvas.toolbar.sound", |this, _, cx| this.toggle_canvas_sound(cx));
        sound.on = self.tools.sound;
        lines.extend([Line::Item(dock), Line::Item(labels), Line::Item(sound)]);
        lines
    }

    /// 选择、缩放与面板操作，只读时也可用
    fn board_actions(&self) -> Vec<Line> {
        let mut lines = vec![
            item("select", "canvas.menu.selectAll", |this, _, cx| this.select_all(cx)),
            item("zoom-focus", "canvas.menu.fitCurrentTree", |this, _, cx| {
                this.panel = None;
                this.show_tree(cx);
            }),
            item("zoom-focus", "canvas.menu.fitAll", |this, _, cx| {
                this.panel = None;
                this.show(false, cx);
            }),
            item("zoom-in", "canvas.menu.actualSize", |this, _, cx| {
                this.panel = None;
                this.zoom(this.center(), 1., cx);
            }),
        ];
        if !self.auto && !self.read_only {
            lines.push(item("tidy", "canvas.menu.tidyAll", |this, _, cx| {
                this.panel = None;
                this.anchor = None;
                this.arrange(edit::Arrange::All, cx);
            }));
        }
        if self.manage.solo.is_some()
            || self.manage.hide_ungrouped
            || (!self.read_only && self.groups.iter().any(|group| group["hidden"] == true))
        {
            lines.push(item("eye", "canvas.menu.showAllGroups", |this, _, cx| {
                this.panel = None;
                this.anchor = None;
                this.show_all_groups(cx);
            }));
        }
        let groups = if self.groups_open() { "canvas.menu.hidePanel" } else { "canvas.menu.showPanel" };
        let (glyph, pointer) = if self.hand { ("select", "canvas.menu.selectTool") } else { ("hand", "canvas.menu.handTool") };
        lines.extend([
            item("layers", groups, |this, window, cx| this.open_panel(Panel::Groups, window, cx)),
            item(glyph, pointer, |this, _, cx| this.choose_pointer(!this.hand, cx)),
        ]);
        lines
    }

    fn additions(&self, cx: &Context<Self>) -> Vec<Line> {
        let query = self.additions_query(cx);
        if !query.is_empty() {
            return self.matching_additions(&query, cx);
        }
        self.fixed_additions(cx)
    }

    fn active_addition(&self, count: usize) -> Option<usize> {
        self.adding.active.filter(|_| count > 0).map(|active| active.min(count - 1))
    }

    pub(super) fn additions_view(&self, cx: &Context<Self>) -> AnyElement {
        let lines = self.additions(cx);
        let search = self.can_search_additions();
        let active = self.active_addition(lines.iter().filter(|line| matches!(line, Line::Item(_))).count()).filter(|_| search);
        div()
            .id("canvas-panel-items")
            .v_flex()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.adding.scroll)
            .gap(px(1.))
            .children(self.menu_lines(lines, search, active, cx))
            .into_any_element()
    }

    pub(super) fn menu_lines(&self, lines: Vec<Line>, search: bool, active: Option<usize>, cx: &Context<Self>) -> Vec<AnyElement> {
        let p = cx.theme();
        let mut index = 0;
        let mut views = vec![];
        for line in lines {
            views.push(match line {
                Line::Head(name) => {
                    div().flex_none().px(px(8.)).pt(px(8.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t(name)).into_any_element()
                }
                Line::Rule => div().flex_none().h(px(1.)).mx(px(8.)).my(px(8.)).bg(p.border).into_any_element(),
                Line::View(view) => view,
                Line::Item(Choice { id, glyph, label, note, cover, on, run }) => {
                    let order = index;
                    index += 1;
                    let image = cover.and_then(|path| self.store.read(cx).image(&path));
                    let el = div()
                        .id(id)
                        .h_flex()
                        .w_full()
                        .items_center()
                        .h(px(36.))
                        .flex_none()
                        .gap(px(8.))
                        .px(px(8.))
                        .rounded(px(12.))
                        .t_body()
                        .cursor_pointer();
                    let el = if search {
                        el.when(active == Some(order), |el| el.bg(p.surface_hover)).on_mouse_move(cx.listener(
                            move |this, _: &MouseMoveEvent, _, cx| {
                                if this.adding.active != Some(order) {
                                    this.adding.active = Some(order);
                                    cx.notify();
                                }
                            },
                        ))
                    } else {
                        el.wash(p.surface_hover)
                    };
                    let mark = if let Some(image) = image {
                        div()
                            .flex_none()
                            .size(px(24.))
                            .rounded(px(6.))
                            .overflow_hidden()
                            .child(img(image).size_full().object_fit(ObjectFit::Cover))
                            .into_any_element()
                    } else {
                        icon(glyph, 20, p.primary).into_any_element()
                    };
                    el.child(mark)
                        .child(div().flex_1().min_w_0().truncate().child(label))
                        .children(note.map(|note| div().flex_none().t_caption().text_color(p.tertiary).child(note)))
                        .when(on, |el| el.child(icon("check", 16, p.accent)))
                        .on_click(cx.listener(move |this, _, window, cx| this.choose_addition(&run, window, cx)))
                        .into_any_element()
                }
            });
        }
        views
    }

    pub(super) fn additions_field(&self, window: &Window, cx: &App) -> Option<Div> {
        let input = self.adding.input.as_ref().filter(|_| self.can_search_additions())?;
        let p = cx.theme();
        let focused = input.read(cx).focus_handle(cx).is_focused(window);
        Some(
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .h(px(36.))
                .pl(px(7.))
                .pr(px(8.))
                .gap(px(6.))
                .rounded(px(9.))
                .border_1()
                .border_color(if focused { p.border_strong } else { p.border })
                .child(icon("search", 20, p.secondary))
                .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).bordered(false).px_0())),
        )
    }

    fn choose_addition(&mut self, run: &Run, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        run(self, window, cx);
        cx.notify();
    }

    pub(in crate::canvas) fn additions_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.can_search_additions() || key == "tab" {
            return false;
        }
        let Some(input) = self.adding.input.as_ref().map(|input| input.read(cx)) else { return false };
        if input.is_composing() || !input.focus_handle(cx).is_focused(window) {
            return false;
        }
        if key == "escape" {
            self.panel = None;
            self.anchor = None;
            self.focus.focus(window, cx);
            cx.notify();
            return true;
        }
        let lines = self.additions(cx);
        let items: Vec<_> = lines
            .iter()
            .enumerate()
            .filter_map(|(at, line)| if let Line::Item(choice) = line { Some((at, choice.run.clone())) } else { None })
            .collect();
        let count = items.len();
        let active = self.active_addition(count);
        let next = match key {
            "enter" => {
                if let Some(active) = active {
                    self.choose_addition(&items[active].1, window, cx);
                }
                return true;
            }
            _ if count == 0 => return true,
            "down" => active.map_or(0, |active| (active + 1) % count),
            _ => active.map_or(count - 1, |active| (active + count - 1) % count),
        };
        self.adding.active = Some(next);
        // 第一项之上的类名一并露出
        self.adding.scroll.scroll_to_item(if next == 0 { 0 } else { items[next].0 });
        cx.notify();
        true
    }
}
