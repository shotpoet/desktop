//! 独立画布的原生编辑器。每次打开创建一个视图、一个协作房间和一条有序写入队列
mod angle;
mod cut;
mod director;
mod photo;
mod repaint;

use crate::i18n::{t, t_with, translate_server};
use crate::store::{AppStore, OpenCanvas, OpenLibrary, SessionExpired};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{self, button, icon, toast};
use crate::workspace::chrome;
use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use reqwest::Method;
use serde_json::{Value, json};
use shotpoet_core::api::{
    Error,
    canvas::{Content, Delta, LAYOUT_VERSION, Snapshot, new_key},
};
use std::{
    cell::Cell,
    collections::{HashMap, HashSet, VecDeque},
    rc::Rc,
    time::Duration,
};

mod assistant;
mod edges;
mod edit;
mod imports;
mod inspector;
mod layout;
mod library;
mod live;
mod manage;
mod media;
mod panels;
mod pieces;
mod posters;
mod surface;
mod sync;
mod title;
mod toolbar;
use layout::{HEAD, Rect, XY, array, key, media, num, output, preview, prompt, snap};
use sync::{Command, Direction};

actions!(canvas_edit, [ContinueFrom]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("tab", ContinueFrom, Some("CanvasSelected"))]);
}

pub struct SignInForCanvas;
impl EventEmitter<SignInForCanvas> for Canvas {}

pub struct CloseCanvas(pub Option<String>);
impl EventEmitter<CloseCanvas> for Canvas {}

#[derive(Clone, Copy, PartialEq)]
enum Panel {
    Add,
    Selection,
    Nodes,
    Groups,
    Group,
    Frame,
    Library,
    Inputs,
    Replace,
    Help,
    Remove,
    Templates,
    Dock,
    Mode,
}

enum Drag {
    Pan { start: XY, origin: XY },
    Move { start: XY, copy: bool, original: HashMap<String, Rect>, frame: Option<(String, Rect)> },
    Select { start: XY, end: XY, keep: Vec<String> },
    Wire { source: String, end: XY, left: bool },
}

pub struct Canvas {
    store: Entity<AppStore>,
    slug: String,
    requested_asset: Option<String>,
    guest: bool,
    sign_in: bool,
    denied: bool,
    client_key: String,
    board: String,
    name: String,
    title: title::Title,
    nodes: Vec<Value>,
    groups: Vec<Value>,
    frames: Vec<Value>,
    selected: Vec<String>,
    at: i64,
    read_only: bool,
    busy: bool,
    loading: bool,
    failed: bool,
    refresh_pending: bool,
    full_pending: bool,
    loose: bool,
    revision: u64,
    writes: VecDeque<(Command, Direction)>,
    undo: Vec<Command>,
    redo: Vec<Command>,
    closing: bool,
    auto: bool,
    boxes: HashMap<String, Rect>,
    frame_boxes: HashMap<String, Rect>,
    camera: XY,
    scale: f32,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    size: XY,
    focus: FocusHandle,
    member_view: Option<shotpoet_core::api::canvas::MemberView>,
    viewport_dirty: bool,
    viewport_timer: Option<Task<()>>,
    hand: bool,
    space: bool,
    drag: Option<Drag>,
    panel: Option<Panel>,
    removal: Option<edit::Removal>,
    breakdown: edit::Watch,
    mode_change: Option<Value>,
    tools: toolbar::Toolbar,
    manage: manage::Manage,
    anchor: Option<XY>,
    sources: Vec<String>,
    minimap: bool,
    filter: Entity<InputState>,
    library: panels::Library,
    imports: imports::Imports,
    templates: Vec<Value>,
    fetching: bool,
    chat_open: bool,
    assistant: assistant::Assistant,
    viewer: Option<AnyView>,
    reshoot_pending: Vec<String>,
    studio: photo::Studio,
    watch: Option<Task<()>>,
    cut: cut::Cut,
    inspector: inspector::Inspector,
    room: live::Room,
    copy: library::CopyState,
    director: Option<director::Studio>,
    director_job: Option<director::output::Job>,
    video_posters: posters::Posters,
    director_thumbs: std::cell::RefCell<HashMap<String, (Value, std::sync::Arc<RenderImage>)>>,
}

impl Canvas {
    pub fn new(store: Entity<AppStore>, target: &OpenCanvas, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let guest = store.read(cx).client.is_canvas_guest();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        cx.observe(&store, |this, _, cx| {
            this.sync_cut_library(cx);
            cx.notify();
        })
        .detach();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvas.find.placeholder")));
        cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. })
                && this.panel == Some(Panel::Nodes)
                && let Some(node) = this.matches(cx).first()
            {
                this.reveal(key(node).to_owned(), window, cx);
            }
            cx.notify();
        })
        .detach();
        let viewport = window.viewport_size();
        let mut this = Self {
            store,
            slug: target.slug.clone(),
            requested_asset: target.asset.clone(),
            guest,
            sign_in: false,
            denied: false,
            selected: target.selected.clone(),
            client_key: new_key(),
            board: String::new(),
            name: String::new(),
            title: Default::default(),
            nodes: vec![],
            groups: vec![],
            frames: vec![],
            at: 0,
            read_only: guest,
            busy: false,
            loading: false,
            failed: false,
            refresh_pending: false,
            full_pending: false,
            loose: false,
            revision: 0,
            writes: VecDeque::new(),
            undo: vec![],
            redo: vec![],
            closing: false,
            auto: false,
            boxes: HashMap::new(),
            frame_boxes: HashMap::new(),
            camera: (0., 0.),
            scale: 1.,
            bounds: Rc::new(Cell::default()),
            size: (viewport.width.into(), f32::from(viewport.height) - chrome::TITLE_BAR),
            focus,
            member_view: None,
            viewport_dirty: false,
            viewport_timer: None,
            hand: false,
            space: false,
            drag: None,
            panel: None,
            removal: None,
            breakdown: Default::default(),
            mode_change: None,
            tools: toolbar::Toolbar::load(),
            manage: Default::default(),
            anchor: None,
            sources: vec![],
            minimap: false,
            filter,
            library: Default::default(),
            imports: imports::Imports::default(),
            templates: vec![],
            fetching: false,
            chat_open: false,
            assistant: Default::default(),
            viewer: None,
            reshoot_pending: vec![],
            studio: Default::default(),
            watch: None,
            cut: Default::default(),
            inspector: Default::default(),
            room: Default::default(),
            copy: Default::default(),
            director: None,
            director_job: None,
            video_posters: Default::default(),
            director_thumbs: Default::default(),
        };
        if this.owner() {
            this.fetch_refinement(cx);
        } else if this.guest && this.store.read(cx).acct.models.is_empty() {
            this.store.update(cx, |store, cx| store.load_models(cx));
        }
        this.load(true, cx);
        this
    }

    fn owner(&self) -> bool {
        !self.guest && !self.read_only
    }

    fn open_team(&mut self, cx: &mut Context<Self>) {
        if !self.guest && self.store.read(cx).account.workspace.is_some() {
            self.flush_inspector(cx);
            self.store.update(cx, |_, cx| cx.emit(crate::store::OpenTeam));
            cx.notify();
        }
    }

    fn client(&self, cx: &App) -> std::sync::Arc<shotpoet_core::api::Client> {
        self.store.read(cx).client.clone()
    }

    fn leave_warning(&self, cx: &App) -> Option<String> {
        let mut warnings = Vec::new();
        if self.has_comment_drafts() {
            warnings.push(t("canvasComments.leaveUnsaved"));
        } else if self.unsaved_edits() {
            warnings.push(t("canvasInspector.leaveUnsaved"));
        }
        if self.unsent_assistant(cx) {
            warnings.push(t("canvasAgent.leaveUnsaved"));
        }
        if self.library.dirty(cx) {
            warnings.push(t("canvasLibrary.leaveUnsaved"));
        }
        if self.unsubmitted_motion(cx) {
            warnings.push(t("canvasMotion.leaveUnsaved"));
        }
        (!warnings.is_empty()).then(|| warnings.join("\n"))
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.studio.active() {
            self.close_photo(false, cx);
            return;
        }
        self.flush_inspector(cx);
        self.save_viewport(cx);
        if self.wait_for_cut(cx) {
            return;
        }
        if self.busy || self.fetching || self.comment_saving() || self.assistant_saving() || self.library.saving() {
            self.closing = true;
        } else if let Some(warning) = self.leave_warning(cx) {
            self.closing = false;
            let target = cx.entity().downgrade();
            let agent = self.title.open_agent.take();
            ui::dialog::confirm(
                cx,
                ui::dialog::Confirm {
                    title: t("canvas.composer.discard").into(),
                    text: warning.into(),
                    ok: t("canvas.composer.discard").into(),
                    danger: true,
                    on_ok: Rc::new(move |_, cx| {
                        let _ = target.update(cx, |_, cx| cx.emit(CloseCanvas(agent.clone())));
                    }),
                },
            );
        } else {
            cx.emit(CloseCanvas(self.title.open_agent.take()));
        }
    }

    fn world(&self, x: f32, y: f32) -> XY {
        ((x - self.camera.0) / self.scale, (y - self.camera.1) / self.scale)
    }
    fn screen(&self, x: f32, y: f32) -> XY {
        (x * self.scale + self.camera.0, y * self.scale + self.camera.1)
    }

    fn local(&self, position: Point<Pixels>) -> XY {
        let origin = self.bounds.get().origin;
        ((position.x - origin.x).into(), (position.y - origin.y).into())
    }

    fn node_box(&self, id: &str) -> Option<(f32, f32, f32, f32)> {
        self.boxes.get(id).map(|r| (r.x, r.y, r.w, r.h))
    }
    fn node(&self, id: &str) -> Option<&Value> {
        self.nodes.iter().find(|n| key(n) == id)
    }
    fn center(&self) -> XY {
        ((self.size.0 - self.inspector_width() + 56.) * 0.5, self.size.1 * 0.5)
    }
    fn inspector_width(&self) -> f32 {
        if self.selected.len() == 1 && self.boxes.contains_key(&self.selected[0]) { 310. } else { 0. }
    }

    fn visible_size(&self) -> XY {
        ((self.size.0 - self.inspector_width()).max(1.), self.size.1)
    }

    fn relayout(&mut self) {
        if self.manage.solo.as_deref().is_some_and(|id| id != "ungrouped" && !self.groups.iter().any(|g| key(g) == id)) {
            self.manage.solo = None;
        }
        let visible = layout::visible(&self.nodes, &self.groups, &self.frames, self.manage.solo.as_deref(), self.manage.hide_ungrouped);
        self.loose = !self.auto && visible.iter().any(|n| !layout::positioned(n));
        let center = (!self.auto).then(|| self.world(self.size.0 / 2., self.size.1 / 2.));
        self.boxes = layout::arrange(&self.nodes, &visible, center);
        self.frame_boxes.clear();
        for f in &self.frames {
            let mut r = Rect { x: num(&f["x"]), y: num(&f["y"]), w: num(&f["w"]), h: num(&f["h"]) };
            if f["collapsed"] == true {
                r.w = 350.;
                r.h = 96.;
            } else if self.auto
                && let Some(outer) =
                    visible.iter().filter(|n| n["frame"] == f["key"]).filter_map(|n| self.boxes.get(key(n))).copied().reduce(Rect::union)
            {
                r = outer.around();
            }
            self.frame_boxes.insert(key(f).to_owned(), r);
        }
        self.selected.retain(|k| self.boxes.contains_key(k));
    }

    fn extent(&self, selection: bool) -> Option<Rect> {
        let rects = self.boxes.iter().filter(|(k, _)| !selection || self.selected.contains(k)).map(|(_, r)| *r);
        rects.chain(self.frame_boxes.values().copied().filter(|_| !selection)).reduce(Rect::union)
    }

    fn fit(&mut self, selection: bool) {
        let Some(r) = self.extent(selection) else { return };
        let center = self.center();
        let w = (self.size.0 - self.inspector_width() - 164.).max(120.);
        let h = (self.size.1 - 166.).max(120.);
        self.scale = (w / r.w).min(h / (r.h + HEAD)).clamp(0.05, 1.);
        self.camera = (center.0 - (r.x + r.w / 2.) * self.scale, center.1 - (r.y + r.h / 2.) * self.scale);
    }

    fn zoom(&mut self, pos: XY, scale: f32, cx: &mut Context<Self>) {
        let world = self.world(pos.0, pos.1);
        self.scale = scale.clamp(0.05, 8.);
        self.camera = (pos.0 - world.0 * self.scale, pos.1 - world.1 * self.scale);
        self.viewport_changed(cx);
    }

    fn select(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if self.selected != ids {
            self.dismiss_node_info(cx);
            self.flush_inspector(cx);
            self.inspector.pending_wire = None;
            self.selected = ids;
        }
        self.panel = None;
        self.anchor = None;
        cx.notify();
    }

    fn reveal(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.select(vec![id], cx);
        self.focus.focus(window, cx);
        self.fit(true);
        self.viewport_changed(cx);
    }
}

use surface::tool;

impl Canvas {
    fn topbar(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let ready = !self.board.is_empty();
        let store = self.store.read(cx);
        let (sync, warning) = store.library_status();
        let scope = store.account.workspace.as_ref().filter(|_| !self.guest).map(|v| v.name.clone());
        let mut header = div()
            .h_flex()
            .px(px(12.))
            .gap(px(6.))
            .items_center()
            .flex_none()
            .h(px(chrome::TITLE_BAR))
            .bg(p.surface)
            .border_b_1()
            .border_color(p.border)
            .child(chrome::traffic_lights())
            .child(tool("board-close", "chevron-left", "common.back", false, p).on_click(cx.listener(|this, _, _, cx| {
                this.title.open_agent = None;
                this.close(cx);
            })))
            .child(crate::pages::projects::Kind::Canvas.badge(p))
            .child(self.board_title(p, cx))
            .children(scope.map(|name| {
                div()
                    .id("canvas-team")
                    .cursor_pointer()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .max_w(px(120.))
                    .t_caption()
                    .text_color(p.secondary)
                    .rounded_full()
                    .bg(p.alpha1)
                    .px(px(8.))
                    .py(px(4.))
                    .hover(|s| s.bg(p.surface_hover))
                    .child(ui::icon("group", 14, p.secondary))
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(cx.listener(|this, _, _, cx| this.open_team(cx)))
            }))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag));
        if ready && self.guest {
            let access = if self.read_only { "canvas.share.view" } else { "canvas.share.edit" };
            header = header.child(div().t_caption().text_color(p.secondary).child(t(access))).when(self.sign_in, |d| {
                d.child(
                    button::primary("canvas-guest-sign-in", t("canvas.share.signIn"))
                        .small()
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(SignInForCanvas))),
                )
            });
        }
        if ready && !self.read_only {
            let status = if warning { p.warning } else { p.secondary };
            let mode = if self.auto { "canvas.header.auto" } else { "canvas.header.free" };
            header = header
                .child(
                    tool("board-undo", "undo", "canvas.history.undo", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.history(true, cx))),
                )
                .child(
                    tool("board-redo", "redo", "canvas.history.redo", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.history(false, cx))),
                )
                .child(
                    button::outline("board-mode", t(mode))
                        .small()
                        .icon(if self.auto { "layout-auto" } else { "layout-free" })
                        .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Mode, window, cx))),
                )
                .when(self.owner(), |d| {
                    d.child(
                        tool("board-cut", "agent-editing", "canvas.cut.title", self.cut.open(), p)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(false, window, cx))),
                    )
                    .child(self.run_control(cx))
                    .child(div().h(px(20.)).w(px(1.)).mx(px(4.)).bg(p.border))
                    .child(
                        div()
                            .id("board-library")
                            .h_flex()
                            .h(px(32.))
                            .px(px(8.))
                            .gap(px(6.))
                            .items_center()
                            .cursor_pointer()
                            .rounded(px(10.))
                            .hover(|d| d.bg(p.alpha1))
                            .text_color(status)
                            .t_caption()
                            .child(icon(if store.sync.pending > 0 || store.sync.scanning { "sync" } else { "download" }, 16, status))
                            .when(self.size.0 > 1060., |d| d.child(t("nav.folder")))
                            .when(store.sync.pending > 0, |d| d.child(store.sync.pending.to_string()))
                            .when(warning, |d| d.child(div().size(px(6.)).rounded_full().bg(p.warning)))
                            .tooltip(ui::tooltip::text(sync))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(OpenLibrary)))),
                    )
                })
                .child(self.live_toolbar(window, cx))
                .when(self.owner(), |d| {
                    d.child(tool("board-agent", "nav-agent", "nav.agent", self.chat_open, p).on_click(cx.listener(|this, _, _, cx| {
                        this.chat_open = !this.chat_open;
                        cx.notify();
                    })))
                });
        }
        header.child(chrome::window_controls()).into_any_element()
    }

    fn controls(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let mut hud = div()
            .id("board-view")
            .absolute()
            .bottom(px(if self.tools.pinned("bottom") { 68. } else { 16. }))
            .right(px(self.inspector_width() + 16.))
            .h_flex()
            .items_center()
            .p(px(4.))
            .rounded(px(14.))
            .bg(p.surface)
            .shadow(p.tile())
            .occlude();
        if !self.selected.is_empty() && !self.read_only {
            let count = if self.owner() { self.clips().len() } else { 0 };
            hud = hud
                .when(count > 0, |d| {
                    d.child(
                        surface::named_tool(
                            "board-to-cut",
                            "agent-editing",
                            t_with("canvas.menu.toTimeline", &[("count", count.to_string())]),
                            false,
                            p,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx))),
                    )
                })
                .child(
                    tool("board-continue", "plus", "canvas.menu.continue", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.add_menu(this.selected.clone(), None, cx))),
                )
                .child(tool("board-more", "more", "canvas.tools.title", false, p).on_click(cx.listener(
                    |this, event: &ClickEvent, window, cx| {
                        this.open_panel(Panel::Selection, window, cx);
                        this.anchor = this.panel.map(|_| this.local(event.position()));
                    },
                )))
                .child(div().mx(px(4.)).w(px(1.)).h(px(16.)).bg(p.border));
        }
        hud.child(tool("board-map", "map", "canvas.minimap.title", self.minimap, p).on_click(cx.listener(|this, _, _, cx| {
            this.minimap = !this.minimap;
            cx.notify();
        })))
        .child(tool("board-fit", "fit", "canvas.hud.fitAll", false, p).on_click(cx.listener(|this, _, _, cx| {
            this.fit(false);
            this.viewport_changed(cx);
        })))
        .child(
            tool("board-minus", "minus", "canvas.hud.zoomOut", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.zoom(this.center(), this.scale / 1.2, cx))),
        )
        .child(
            div()
                .id("board-actual")
                .cursor_pointer()
                .t_caption_strong()
                .px(px(5.))
                .child(format!("{:.0}%", self.scale * 100.))
                .on_click(cx.listener(|this, _, _, cx| this.zoom(this.center(), 1., cx))),
        )
        .child(
            tool("board-plus", "plus", "canvas.hud.zoomIn", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.zoom(this.center(), this.scale * 1.2, cx))),
        )
        .into_any_element()
    }

    fn map_view(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let viewport = Rect {
            x: -self.camera.0 / self.scale,
            y: -self.camera.1 / self.scale,
            w: (self.size.0 - self.inspector_width()) / self.scale,
            h: self.size.1 / self.scale,
        };
        let rect = viewport.union(self.extent(false).unwrap_or(viewport));
        let scale = (178. / rect.w).min(116. / rect.h);
        let transform = move |r: Rect| {
            div()
                .absolute()
                .left(px((r.x - rect.x) * scale + 6.))
                .top(px((r.y - rect.y) * scale + 6.))
                .w(px((r.w * scale).max(2.)))
                .h(px((r.h * scale).max(2.)))
        };
        let left = self.size.0 - self.inspector_width() - 206.;
        let top = self.size.1 - if self.tools.pinned("bottom") { 248. } else { 196. };
        div()
            .id("board-minimap")
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(190.))
            .h(px(128.))
            .rounded(px(12.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .cursor_pointer()
            .children(
                self.boxes
                    .iter()
                    .map(|(id, r)| transform(*r).rounded(px(1.)).bg(if self.selected.contains(id) { p.accent } else { p.border_strong })),
            )
            .child(transform(viewport).bg(p.alpha1).border_1().border_color(p.secondary))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let (x, y) = this.local(event.position);
                    let center = this.center();
                    this.camera = (
                        center.0 - (rect.x + (x - left - 6.) / scale) * this.scale,
                        center.1 - (rect.y + (y - top - 6.) / scale) * this.scale,
                    );
                    this.viewport_changed(cx);
                }),
            )
            .into_any_element()
    }
}

impl Render for Canvas {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.panel != Some(Panel::Remove) {
            self.removal = None;
        }
        if self.panel != Some(Panel::Mode) {
            self.mode_change = None;
        }
        self.finish_import(window, cx);
        self.sync_group_panel(window, cx);
        self.resume_edits(window, cx);
        if self.loose {
            self.place_loose(cx);
        }
        let p = cx.theme();
        let bounds = self.bounds.get().size;
        if bounds.width > px(0.) {
            self.size = (bounds.width.into(), bounds.height.into());
        }
        if self.director.is_some() {
            return self.director_view(window, cx);
        }
        if let Some(studio) = self.motion_view(window, cx) {
            return studio;
        }
        if let Some(table) = self.script_view(window, cx) {
            return table;
        }
        self.sync_follow(window);
        let mut area = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_hidden()
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| this.stop_following(cx)))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.move_tools(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.release_tools(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.release_tools(cx)));
        if self.board.is_empty() || (self.failed && self.nodes.is_empty()) {
            area = area
                .flex()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .t_body()
                .child(t(if self.denied && self.guest {
                    "share.page.gone"
                } else if self.failed {
                    "canvas.board.loadFailed"
                } else {
                    "canvas.addTo.loading"
                }))
                .when(self.failed, |d| {
                    d.child(button::outline("board-retry", t("common.retry")).on_click(cx.listener(|this, _, _, cx| this.load(true, cx))))
                });
        } else if !self.studio.active() && !self.cut.full() {
            self.load_video_poster(cx);
            area =
                area.child(self.surface(p, cx)).child(self.live_overlay(window, cx)).child(self.toolbar(p, cx)).child(self.controls(p, cx));
            if self.minimap {
                area = area.child(self.map_view(p, cx));
            }
            if self.nodes.is_empty() && !self.read_only {
                area = area.child(
                    div().absolute().left(px(self.size.0 / 2. - 72.)).top(px(self.size.1 / 2. - 18.)).child(
                        button::primary("board-first", t("canvas.menu.newNode"))
                            .icon("plus")
                            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Add, window, cx))),
                    ),
                );
            }
            if self.inspector_width() > 0. && !matches!(self.drag, Some(Drag::Select { .. })) {
                area = area.child(div().absolute().top_0().bottom_0().right_0().w(px(310.)).occlude().child(self.inspector(window, cx)));
            }
            area = area.children(self.recovery_notice(cx));
            area = area.children(self.upload_progress(p));
            if let Some(panel) = self.panel {
                area = area.child(self.panel_view(panel, window, cx));
            }
            if self.failed && self.panel.is_none() {
                area = area.child(
                    div().absolute().top(px(12.)).left(px(84.)).child(
                        button::outline("refresh-board", t("common.retry"))
                            .icon("sync")
                            .on_click(cx.listener(|this, _, _, cx| this.load(true, cx))),
                    ),
                );
            }
            if let Some(view) = &self.viewer {
                area = area.child(div().absolute().inset_0().bg(p.overlay_image).occlude().p(px(50.)).child(view.clone()).child(
                    div().absolute().right(px(14.)).top(px(12.)).bg(p.surface).rounded_full().child(
                        tool("close-media", "close", "common.close", false, p).on_click(cx.listener(|this, _, _, cx| {
                            this.viewer = None;
                            cx.notify();
                        })),
                    ),
                ));
            }
        }
        let mut content = div().h_flex().flex_1().min_h_0();
        if self.chat_open && self.owner() && !self.studio.active() && !self.cut.full() {
            content = content.child(self.assistant_panel(window, cx));
        }
        let canvas = div()
            .id("native-canvas")
            .relative()
            .size_full()
            .flex_1()
            .min_w_0()
            .v_flex()
            .bg(p.background)
            .text_color(p.primary)
            .track_focus(&self.focus)
            .when(
                self.focus.is_focused(window)
                    && !self.selected.is_empty()
                    && !self.read_only
                    && !self.planning()
                    && !self.studio.active()
                    && !self.cut.full()
                    && self.viewer.is_none()
                    && self.panel.is_none()
                    && self.drag.is_none(),
                |el| el.key_context("CanvasSelected").on_action(cx.listener(|this, _: &ContinueFrom, _, cx| this.continue_from(cx))),
            );

        #[cfg(target_os = "macos")]
        let canvas = canvas.when(
            self.focus.is_focused(window)
                && !self.planning()
                && !self.inspector_focused(window, cx)
                && self.viewer.is_none()
                && !self.studio.active()
                && !self.cut.full()
                && self.drag.is_none(),
            |canvas| {
                use gpui_kit::base::input;

                canvas.on_action(cx.listener(|this, _: &input::SelectAll, _, cx| this.select_all(cx))).when(!self.read_only, |canvas| {
                    canvas
                        .when(!self.selected.is_empty(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Copy, _, cx| this.copy_selection(cx)))
                        })
                        .on_action(cx.listener(|this, _: &input::Paste, _, cx| this.paste(cx)))
                        .when(!self.busy && !self.undo.is_empty(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Undo, _, cx| this.history(true, cx)))
                        })
                        .when(!self.busy && !self.redo.is_empty(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Redo, _, cx| this.history(false, cx)))
                        })
                })
            },
        );

        canvas
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.cut.full() {
                    return;
                }
                if this.studio.active() {
                    this.photo_key(event, window, cx);
                    return;
                }
                if event.keystroke.key == "escape" {
                    if this.dismiss_node_info(cx) {
                        cx.stop_propagation();
                        return;
                    }
                    if this.cancel_pin() {
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    if this.viewer.take().is_some() {
                        cx.notify();
                        return;
                    }
                    if this.manage.rename.take().is_some() {
                        this.focus.focus(window, cx);
                        cx.notify();
                        return;
                    }
                    if this.panel.take().is_some() {
                        this.focus.focus(window, cx);
                        cx.notify();
                        return;
                    }
                }
                if this.viewer.is_none() {
                    this.key_down(event, window, cx);
                }
            }))
            .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, cx| {
                if event.keystroke.key == "space" {
                    this.space = false;
                    cx.notify();
                }
            }))
            .when(!self.cut.full() && !self.studio.active(), |d| d.child(self.topbar(window, cx)).child(content.child(area)))
            .when(!self.studio.active(), |d| d.children(self.cut_view(window, cx)).children(self.resize_cut(cx)))
            .children(self.photo_view(window, cx))
            .children(self.run_dialog(window, cx))
            .children(self.watch_dialog(window, cx))
            .children(self.node_history_dialog(window, cx))
            .children(self.director_progress(cx))
            .into_any_element()
    }
}
