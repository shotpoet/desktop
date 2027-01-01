//! 独立画布的原生编辑器。每次打开创建一个视图、一个协作房间和一条有序写入队列
mod angle;
pub(crate) mod cut;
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
mod close;
mod controls;
mod edges;
mod edit;
mod guest;
mod imports;
mod inspector;
mod layout;
mod library;
mod live;
mod manage;
mod media;
mod minimap;
mod panels;
mod pieces;
mod playback;
mod posters;
mod results;
pub(crate) mod share_output;
mod surface;
mod sync;
mod title;
mod toolbar;
mod transfer;
pub(crate) use guest::{UnsavedEntry, text_panel};
use layout::{HEAD, Rect, XY, array, key, media, num, output, preview, prompt, snap};
use sync::{Command, Placement, Queued};

actions!(canvas_edit, [ContinueFrom]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("tab", ContinueFrom, Some("CanvasSelected"))]);
}

pub struct SignInForCanvas;
impl EventEmitter<SignInForCanvas> for Canvas {}

pub struct CloseCanvas(pub Option<String>);
impl EventEmitter<CloseCanvas> for Canvas {}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Panel {
    Add,
    Selection,
    Nodes,
    Groups,
    Group,
    Frame,
    Library,
    Collections,
    Inputs,
    Replace,
    Help,
    Remove,
    Templates,
    Dock,
    Mode,
}

enum Drag {
    Pan { last: XY, moved: bool, clear_on_click: bool, dismiss_groups: bool },
    Move { start: XY, node: String, offset: Option<XY>, original: HashMap<String, Rect> },
    Frame(manage::frames::FrameDrag),
    Size(surface::Resize),
    Select { start: XY, end: Option<XY>, dismiss_groups: bool },
    Wire { source: String, sources: Vec<String>, start: XY, moved: bool, end: XY, left: bool, port: surface::Port },
}

enum Opening {
    Normal,
    Created,
    WaitingForContent,
}

pub struct Canvas {
    store: Entity<AppStore>,
    slug: String,
    requested_asset: Option<String>,
    opening: Opening,
    guest: bool,
    sign_in: bool,
    denied: bool,
    access_epoch: u64,
    guest_notes: guest::Notes,
    /// 失去访问权限时尚未保存的文字，由根视图在切换工作区时取走
    unsaved_text: Vec<UnsavedEntry>,
    client_key: String,
    board: String,
    name: String,
    title: title::Title,
    nodes: Vec<Value>,
    node_index: HashMap<String, usize>,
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
    legacy_layout: bool,
    loose: bool,
    revision: u64,
    active_write: Option<std::sync::Arc<Command>>,
    pending_history: Option<Box<sync::PendingHistory>>,
    writes: VecDeque<Queued>,
    jobs: HashMap<String, sync::Job>,
    undo: Vec<Command>,
    redo: Vec<Command>,
    closing: bool,
    close_guard: close::Guard,
    auto: bool,
    boxes: HashMap<String, Rect>,
    frame_boxes: HashMap<String, Rect>,
    camera: XY,
    scale: f32,
    focus_glide: Option<surface::Glide>,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    size: XY,
    focus: FocusHandle,
    member_view: Option<shotpoet_core::api::canvas::MemberView>,
    viewport_dirty: bool,
    viewport_timer: Option<Task<()>>,
    hand: bool,
    space: bool,
    drag: Option<Drag>,
    card_press: Option<(String, XY)>,
    panel: Option<Panel>,
    removal: Option<edit::Removal>,
    breakdown: edit::Watch,
    mode_change: Option<Value>,
    tools: toolbar::Toolbar,
    manage: manage::Manage,
    anchor: Option<XY>,
    last_paste: Option<pieces::Paste>,
    wire_drop: Option<edit::Landing>,
    branch: Option<edit::Branch>,
    wire_preview: Option<surface::WirePreview>,
    cutter: edges::Cutter,
    sources: Vec<String>,
    filter: Entity<InputState>,
    library: panels::Library,
    adding: panels::Adding,
    results: Option<results::Picker>,
    imports: imports::Imports,
    slots: media::Slots,
    chat_open: bool,
    assistant: assistant::Assistant,
    viewer: Option<AnyView>,
    public_share: Option<share_output::Dialog>,
    transfer: Option<transfer::Transfer>,
    eraser: media::EraseState,
    reshoot_pending: Vec<String>,
    studio: photo::Studio,
    samples: HashMap<String, (String, String)>,
    // 截取片段时选好但未保存的时段，按视频结果保留
    segments: HashMap<String, Vec<(f64, f64)>>,
    watch: Option<Task<()>>,
    cut: cut::Cut,
    controls: controls::Controls,
    inspector: inspector::Inspector,
    room: live::Room,
    copy: library::CopyState,
    director: Option<director::Studio>,
    director_job: Option<director::output::Job>,
    video_posters: posters::Posters,
    playback: playback::Playback,
    director_thumbs: std::cell::RefCell<HashMap<String, (Value, std::sync::Arc<RenderImage>)>>,
}

impl Canvas {
    pub fn new(store: Entity<AppStore>, target: &OpenCanvas, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let guest = store.read(cx).client.is_canvas_guest();
        cx.on_release(|this, cx| {
            this.video_posters.clear(cx);
            this.imports.clear(cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.playback.focus(window.is_window_active(), cx);
            if !window.is_window_active() {
                this.blur_gallery(cx);
                this.space = false;
                this.tools.enter_held = false;
                this.cancel_drag(cx);
                this.cancel_chat_resize();
                this.release_tools(cx);
            }
            cx.notify();
        })
        .detach();
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut membership = store.read(cx).account.workspace.as_ref().map(|team| (team.key.clone(), team.role.clone()));
        cx.observe(&store, move |this, store, cx| {
            let store = store.read(cx);
            if this.owner()
                && !store.client.workspace_gone()
                && let Some((key, role)) = &mut membership
                && let Some(team) = &store.account.workspace
                && team.key == *key
                && team.role != *role
            {
                role.clone_from(&team.role);
                this.reload_comments(cx);
            }
            this.sync_cut_library(cx);
            this.sync_agent_access(cx);
            cx.notify();
        })
        .detach();
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvas.find.placeholder")));
        cx.subscribe_in(&filter, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.choose_match(None, window, cx);
            }
            cx.notify();
        })
        .detach();
        let viewport = window.viewport_size();
        let mut this = Self {
            store,
            slug: target.slug.clone(),
            requested_asset: target.asset.clone(),
            opening: if target.created { Opening::Created } else { Opening::Normal },
            guest,
            sign_in: false,
            denied: false,
            access_epoch: 0,
            guest_notes: Default::default(),
            unsaved_text: Vec::new(),
            selected: {
                let mut seen = HashSet::new();
                target.selected.iter().filter(|key| seen.insert(key.as_str())).cloned().collect()
            },
            client_key: new_key(),
            board: String::new(),
            name: String::new(),
            title: Default::default(),
            nodes: vec![],
            node_index: HashMap::new(),
            groups: vec![],
            frames: vec![],
            at: 0,
            read_only: guest,
            busy: false,
            loading: false,
            failed: false,
            refresh_pending: false,
            full_pending: false,
            legacy_layout: false,
            loose: false,
            revision: 0,
            active_write: None,
            pending_history: None,
            writes: VecDeque::new(),
            jobs: HashMap::new(),
            undo: vec![],
            redo: vec![],
            closing: false,
            close_guard: close::Guard::new(window, cx),
            auto: false,
            boxes: HashMap::new(),
            frame_boxes: HashMap::new(),
            camera: (0., 0.),
            scale: 1.,
            focus_glide: None,
            bounds: Rc::new(Cell::default()),
            size: (viewport.width.into(), f32::from(viewport.height) - chrome::TITLE_BAR),
            focus,
            member_view: None,
            viewport_dirty: false,
            viewport_timer: None,
            hand: false,
            space: false,
            drag: None,
            card_press: None,
            panel: None,
            removal: None,
            breakdown: Default::default(),
            mode_change: None,
            tools: toolbar::Toolbar::load(),
            manage: Default::default(),
            anchor: None,
            last_paste: None,
            wire_drop: None,
            branch: None,
            wire_preview: None,
            cutter: Default::default(),
            sources: vec![],
            filter,
            library: Default::default(),
            adding: Default::default(),
            results: None,
            imports: imports::Imports::default(),
            slots: Default::default(),
            chat_open: false,
            assistant: Default::default(),
            viewer: None,
            public_share: None,
            transfer: None,
            eraser: Default::default(),
            reshoot_pending: vec![],
            studio: photo::Studio::for_target(target),
            samples: HashMap::new(),
            segments: HashMap::new(),
            watch: None,
            cut: Default::default(),
            controls: Default::default(),
            inspector: Default::default(),
            room: Default::default(),
            copy: Default::default(),
            director: None,
            director_job: None,
            video_posters: Default::default(),
            playback: Default::default(),
            director_thumbs: Default::default(),
        };
        if this.owner() {
            this.fetch_refinement(cx);
        } else if this.guest && this.store.read(cx).acct.models.is_empty() {
            this.store.update(cx, |store, cx| store.load_models(cx));
        }
        this.sync_agent_access(cx);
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
        if self.guest_notes.any() {
            warnings.push(t("canvasGuest.leave"));
        }
        if self.has_comment_drafts() {
            warnings.push(t("canvasComments.leaveUnsaved"));
        } else if self.unsaved_edits() || self.unsaved_director() || self.unsaved_writes() {
            warnings.push(t("canvasInspector.leaveUnsaved"));
        }
        if self.unsent_assistant(cx) {
            warnings.push(t("canvasAgent.leaveUnsaved"));
        }
        if self.library.dirty(cx) {
            warnings.push(t("canvasLibrary.leaveUnsaved"));
        }
        warnings.extend(self.preset_warning(cx));
        if self.unsubmitted_motion(cx) {
            warnings.push(t("canvasMotion.leaveUnsaved"));
        }
        if self.rendering_motion() {
            warnings.push(t("canvasMotion.leaveRendering"));
        }
        warnings.extend(self.cut.leave_warning(cx));
        (!warnings.is_empty()).then(|| warnings.join("\n"))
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
        self.nodes.get(*self.node_index.get(id)?)
    }

    fn reindex_nodes(&mut self) {
        self.node_index.clear();
        self.node_index.extend(self.nodes.iter().enumerate().map(|(i, node)| (key(node).to_owned(), i)));
    }

    fn merge_node(&mut self, node: Value) {
        if let Some(&i) = self.node_index.get(key(&node)) {
            self.nodes[i] = node;
        } else {
            self.node_index.insert(key(&node).to_owned(), self.nodes.len());
            self.nodes.push(node);
        }
    }
    fn center(&self) -> XY {
        ((self.size.0 - self.inspector_width() + 56.) * 0.5, self.size.1 * 0.5)
    }
    fn inspector_width(&self) -> f32 {
        if self.selected.len() == 1 && self.node_name_input().is_none() && self.boxes.contains_key(&self.selected[0]) { 310. } else { 0. }
    }

    fn visible_size(&self) -> XY {
        ((self.size.0 - self.inspector_width()).max(1.), self.size.1)
    }

    fn relayout(&mut self) {
        if self.manage.solo.as_deref().is_some_and(|id| id != "ungrouped" && !self.groups.iter().any(|g| key(g) == id)) {
            self.manage.solo = None;
        }
        let mut visible = layout::visible(&self.nodes, &self.groups, &self.frames, self.manage.solo.as_deref(), self.manage.hide_ungrouped);
        self.loose = !self.auto && visible.iter().any(|n| !layout::positioned(n));
        // 上传中的占位排在现有节点之后，位置单独存放
        let waiting = self.imports.placeholders(&self.node_index);
        let mut all = std::borrow::Cow::Borrowed(self.nodes.as_slice());
        if !waiting.is_empty() {
            all.to_mut().extend_from_slice(&waiting);
            visible.extend(&waiting);
        }
        if self.auto {
            (self.boxes, self.frame_boxes) = layout::arrange_frames(&all, &visible, &self.frames, false);
            self.imports.take_boxes(&waiting, &mut self.boxes);
            self.apply_pending_sizes();
            self.apply_drag_preview();
        } else {
            let center = self.world(self.size.0 / 2., self.size.1 / 2.);
            self.boxes = layout::arrange(&all, &visible, Some(center));
            self.imports.take_boxes(&waiting, &mut self.boxes);
            self.apply_pending_moves();
            self.apply_pending_sizes();
            self.frame_boxes.clear();
            for frame in &self.frames {
                let mut r = manage::frames::bounds(&self.current_frame(frame));
                if frame["collapsed"] == true {
                    r.w = 350.;
                    r.h = 96.;
                }
                self.frame_boxes.insert(key(frame).to_owned(), r);
            }
            self.apply_drag_preview();
        }
        self.selected.retain(|k| self.boxes.contains_key(k));
    }

    fn extent(&self, selection: bool) -> Option<Rect> {
        let rects = self.boxes.iter().filter(|(k, _)| !selection || self.selected.contains(k)).map(|(_, r)| *r);
        rects.chain(self.frame_boxes.values().copied().filter(|_| !selection)).reduce(Rect::union)
    }

    fn fit(&mut self, selection: bool) {
        if let Some(rect) = self.extent(selection) {
            (self.camera, self.scale) = self.framing(rect);
        }
    }

    fn show(&mut self, selection: bool, cx: &mut Context<Self>) {
        if let Some(rect) = self.extent(selection) {
            self.glide_to(self.framing(rect), cx);
        }
    }

    /// 镜头滑到指定位置，减少动态效果时直接到位
    fn glide_to(&mut self, to: (XY, f32), cx: &mut Context<Self>) {
        self.viewport_changed(cx);
        let from = (self.camera, self.scale);
        if cx.reduce_motion() || from == to {
            (self.camera, self.scale) = to;
        } else {
            self.focus_glide = Some(surface::Glide::new(from, to));
        }
    }

    fn framing(&self, r: Rect) -> (XY, f32) {
        let w = (self.size.0 - self.inspector_width() - 164.).max(120.);
        let h = (self.size.1 - 166.).max(120.);
        let scale = (w / r.w).min(h / (r.h + HEAD)).clamp(0.05, 1.);
        self.frame_camera(r, scale)
    }

    fn zoom(&mut self, pos: XY, scale: f32, cx: &mut Context<Self>) {
        let world = self.world(pos.0, pos.1);
        self.scale = scale.clamp(0.05, 8.);
        self.camera = (pos.0 - world.0 * self.scale, pos.1 - world.1 * self.scale);
        self.viewport_changed(cx);
    }

    fn select(&mut self, mut ids: Vec<String>, cx: &mut Context<Self>) {
        self.cutter.deselect();
        ids.retain(|id| self.node(id).is_none_or(|n| n["upload"]["output"]["pending"] != true));
        if self.selected != ids {
            self.opening = Opening::Normal;
            self.focus_glide = None;
            self.dismiss_node_info(cx);
            self.inspector.pending_reveal = None;
            self.flush_inspector(cx);
            self.inspector.pending_wire = None;
            if self.selected.last() != ids.last() {
                self.inspector.typed = false;
            }
            self.selected = ids;
        }
        self.panel = None;
        self.anchor = None;
        cx.notify();
    }

    fn reveal(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.boxes.get(&id).copied() else { return };
        self.close_storyboard();
        self.select(vec![id], cx);
        self.focus.focus(window, cx);
        self.locate_node(node);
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
        let pending = store.sync.pending;
        let scanning = store.sync.scanning;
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
                    .rounded(px(8.))
                    .bg(p.alpha1)
                    .px(px(8.))
                    .py(px(4.))
                    .hover(|s| s.bg(p.surface_hover))
                    .child(ui::icon("group", 14, p.secondary))
                    .child(div().min_w_0().truncate().child(name))
                    .on_click(cx.listener(|this, _, _, cx| this.open_team(cx)))
            }))
            .when(ready && !self.read_only && self.agent_enabled(cx), |d| d.child(self.assistant_entry(p, cx)))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag));
        if ready && self.guest_notes.any() {
            header = header.child(button::outline("guest-notes", t("canvasGuest.title")).small().on_click(cx.listener(
                |this, _, window, cx| {
                    if !this.denied && this.guest_notes.any() {
                        this.retain_rename(None, cx);
                        this.guest_notes.open = true;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }
                },
            )));
        }
        if ready && self.guest {
            let access = if self.read_only { "canvas.share.view" } else { "canvas.share.edit" };
            header = header.child(div().t_caption().text_color(p.secondary).child(t(access))).when(self.sign_in, |d| {
                d.child(
                    button::primary("canvas-guest-sign-in", t("canvas.share.signIn"))
                        .small()
                        .on_click(cx.listener(|this, _, _, cx| this.request_close(close::Destination::SignIn, None, cx))),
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
                    .children(self.run_control(window, cx))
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
                            .child(icon(if pending > 0 || scanning { "sync" } else { "download" }, 16, status))
                            .when(self.size.0 > 1060., |d| d.child(t("nav.folder")))
                            .when(pending > 0, |d| d.child(pending.to_string()))
                            .when(warning, |d| d.child(div().size(px(6.)).rounded_full().bg(p.warning)))
                            .tooltip(ui::tooltip::text(sync))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(OpenLibrary)))),
                    )
                })
                .child(self.live_toolbar(window, cx));
        }
        header.child(chrome::window_controls()).into_any_element()
    }

    // 对话面板从左侧展开，入口紧跟画布名称
    fn assistant_entry(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let on = self.chat_open;
        div()
            .id("board-agent")
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(30.))
            .ml(px(6.))
            .px(px(10.))
            .gap(px(6.))
            .rounded(px(10.))
            .cursor_pointer()
            .t_small()
            .bg(if on { p.accent } else { p.alpha1 })
            .text_color(if on { p.inverse } else { p.primary })
            .when(!on, |d| d.hover(|d| d.bg(p.surface_hover)))
            .child(icon("nav-agent", 16, if on { p.inverse } else { p.accent }))
            .child(t("nav.agent"))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_assistant(cx)))
            .into_any_element()
    }

    fn position_toast(&self, window: &Window, controls: bool, cx: &mut App) {
        let dock = if self.cut.open() && !self.cut.full() && !self.studio.editing() {
            (f32::from(window.viewport_size().height) - chrome::TITLE_BAR - self.size.1).max(0.)
        } else {
            0.
        };
        let mut margins = Edges { left: 16., right: 16., top: 16., bottom: dock + 16. };
        if controls {
            let mut area = self.overlay_area();
            if let Some(map) = self.map_bounds() {
                // 缩略图左侧放不下常用提示时，改在图上方显示
                let free = map.x - area.x - 16.;
                if free >= 280. || map.y < 96. {
                    area.w = free;
                } else {
                    area.h = map.y - area.y - 16.;
                }
            }
            margins.left = f32::from(self.bounds.get().origin.x) + area.x;
            margins.right = self.size.0 - area.x - area.w;
            margins.bottom = dock + self.size.1 - area.y - area.h;
        }
        toast::set_margins(cx, margins);
    }

    fn controls(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let mut hud = div()
            .id("board-view")
            .absolute()
            .bottom(px(self.hud_bottom()))
            .right(px(self.inspector_width() + self.hud_right()))
            .h_flex()
            .items_center()
            .p(px(4.))
            .rounded(px(14.))
            .bg(p.surface)
            .shadow(p.tile())
            .occlude();
        if !self.selected.is_empty() && !self.read_only {
            let count = if self.owner() && self.selected.len() == 1 { self.clips().len() } else { 0 };
            hud = hud
                .when(count > 0, |d| {
                    d.child(
                        surface::named_tool("board-to-cut", "agent-editing", crate::canvas::cut::label(count, cx), false, p)
                            .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(true, window, cx))),
                    )
                })
                .child(tool("board-continue", "plus", "canvas.menu.continue", false, p).on_click(cx.listener(
                    |this, event: &ClickEvent, _, cx| {
                        this.branch_menu(this.selected.clone(), this.local(event.position()), false, None, cx);
                    },
                )))
                .child(tool("board-more", "more", "canvas.tools.title", false, p).on_click(cx.listener(
                    |this, event: &ClickEvent, window, cx| {
                        this.open_panel(Panel::Selection, window, cx);
                        this.anchor = this.panel.map(|_| this.local(event.position()));
                    },
                )))
                .child(div().mx(px(4.)).w(px(1.)).h(px(16.)).bg(p.border));
        }
        hud.when(self.size.0 >= 768., |hud| {
            hud.child(
                tool(
                    "board-map",
                    "map",
                    if self.tools.minimap { "canvas.minimap.hide" } else { "canvas.minimap.show" },
                    self.tools.minimap,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| this.toggle_map(cx))),
            )
        })
        .child(tool("board-fit", "fit", "canvas.hud.fitAll", false, p).on_click(cx.listener(|this, _, _, cx| {
            this.show(false, cx);
        })))
        .child(
            tool("board-minus", "minus", "canvas.hud.zoomOut", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.zoom(this.center(), this.scale / 1.2, cx))),
        )
        .child(
            div()
                .id("board-actual")
                .relative()
                .h(px(32.))
                .h_flex()
                .items_center()
                .cursor_pointer()
                .t_caption_strong()
                .tabular()
                .rounded(px(8.))
                .hover(|s| s.bg(p.surface_hover))
                .px(px(5.))
                .child(self.controls.zoom.track())
                .child(format!("{:.0}%", self.scale * 100.))
                .tooltip(ui::tooltip::text(t("canvas.hud.zoomLevel")))
                .on_click(cx.listener(|this, _, _, cx| this.zoom_menu(cx))),
        )
        .child(
            tool("board-plus", "plus", "canvas.hud.zoomIn", false, p)
                .on_click(cx.listener(|this, _, _, cx| this.zoom(this.center(), this.scale * 1.2, cx))),
        )
        .into_any_element()
    }
}

impl Canvas {
    /// 检查器、面板与查看器。画布和素材视图共用，`alone` 表示没有打开结果图库
    fn overlays(&mut self, mut area: Div, alone: bool, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.inspector_width() > 0.
            && !matches!(self.drag, Some(Drag::Select { .. }))
            && !self.moving_cards()
            && !matches!(self.inspector.pending_reveal, Some((true, _)))
        {
            area = area.child(div().absolute().top_0().bottom_0().right_0().w(px(310.)).occlude().child(self.inspector(window, cx)));
        }
        area = area.children(self.recovery_notice(cx));
        if let Some(panel) = self.panel {
            area = area.child(self.panel_view(panel, window, cx));
        }
        if self.failed && self.panel.is_none() {
            area = area.child(
                div().absolute().top(px(12.)).left(px(84.)).child(
                    button::outline("refresh-board", t("common.retry"))
                        .icon("sync")
                        .on_click(cx.listener(|this, _, _, cx| this.retry_board(cx))),
                ),
            );
        }
        if let Some(view) = &self.viewer
            && alone
        {
            area = area.child(div().absolute().inset_0().bg(p.overlay_image).occlude().p(px(50.)).child(view.clone()).child(
                div().absolute().right(px(14.)).top(px(12.)).bg(p.surface).rounded(px(10.)).child(
                    tool("close-media", "close", "common.close", false, p).on_click(cx.listener(|this, _, _, cx| {
                        this.viewer = None;
                        cx.notify();
                    })),
                ),
            ));
        }
        area
    }
}

impl Render for Canvas {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.open_requested_cut(window, cx);
        if self.panel != Some(Panel::Remove) {
            self.removal = None;
        }
        if self.panel != Some(Panel::Mode) {
            self.mode_change = None;
        }
        self.finish_import(window, cx);
        self.sync_group_panel(window, cx);
        self.edit_created_frame(window, cx);
        self.check_node_name(window, cx);
        self.check_inline(window, cx);
        self.open_linked_marks(window, cx);
        self.resume_edits(window, cx);
        if self.loose {
            self.place_loose(cx);
        }
        let p = cx.theme();
        let bounds = self.bounds.get().size;
        if bounds.width > px(0.) {
            self.size = (bounds.width.into(), bounds.height.into());
        }
        self.sync_dock_area(window, cx);
        if self.director.is_some() {
            toast::set_inset(cx, 0.);
            self.playback.clear(cx);
            return self.director_view(window, cx);
        }
        if let Some(studio) = self.motion_view(window, cx) {
            toast::set_inset(cx, 0.);
            self.playback.clear(cx);
            return studio;
        }
        if let Some(table) = self.script_view(window, cx) {
            toast::set_inset(cx, 0.);
            self.playback.clear(cx);
            return table;
        }
        self.sync_follow(window);
        self.sync_extractor(cx);
        let gallery = self.sync_gallery(cx);
        self.sync_playback(cx);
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
        let selection_tools = self.selection_tools(window, cx);
        let mut controls_visible = false;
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
                    d.child(button::outline("board-retry", t("common.retry")).on_click(cx.listener(|this, _, _, cx| this.retry_board(cx))))
                });
        } else if self.storyboard_active() && !self.studio.editing() && !self.cut.full() {
            area = area.child(self.storyboard(window, cx));
            area = self.overlays(area, gallery.is_none(), p, window, cx);
        } else if !self.studio.editing() && !self.cut.full() {
            controls_visible = true;
            self.load_video_poster(cx);
            area = area.child(self.surface(p, cx));
            let comments = self.comment_popovers(cx);
            if self.nodes.is_empty() && self.frames.is_empty() && !self.read_only && !self.busy && !self.commenting() && comments.is_none()
            {
                area = area.child(
                    div().absolute().left(px(self.size.0 / 2. - 72.)).top(px(self.size.1 / 2. - 18.)).child(
                        button::primary("board-first", t("canvas.menu.newNode"))
                            .icon("plus")
                            .on_click(cx.listener(|this, _, window, cx| this.open_panel(Panel::Add, window, cx))),
                    ),
                );
            }
            area = area.child(self.live_overlay(window, cx)).child(self.toolbar(p, cx)).child(self.controls(p, cx));
            if self.group_panel_rect().is_some() {
                area = area.child(self.panel_view(Panel::Groups, window, cx));
            }
            area = area
                .children(self.canvas_account(window, cx))
                .children(self.map_view(p, cx))
                .children(selection_tools)
                .children(comments)
                .children(self.control_popup(window, cx));
            area = self.overlays(area, gallery.is_none(), p, window, cx);
        }
        self.position_toast(window, controls_visible, cx);
        let mut content = div().h_flex().flex_1().min_h_0();
        if self.chat_open && self.agent_enabled(cx) && !self.studio.editing() && !self.cut.full() {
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
            .capture_any_mouse_down(cx.listener(|this, _, _, cx| {
                if this.cutter.deselect() {
                    cx.notify();
                }
            }))
            .when(
                self.focus.is_focused(window)
                    && !self.guest_notes.open
                    && !self.selected.is_empty()
                    && !self.read_only
                    && !self.planning()
                    && !self.studio.active()
                    && !self.cut.full()
                    && self.viewer.is_none()
                    && self.transfer.is_none()
                    && self.panel.is_none()
                    && self.drag.is_none(),
                |el| el.key_context("CanvasSelected").on_action(cx.listener(|this, _: &ContinueFrom, _, cx| this.continue_from(cx))),
            );

        #[cfg(target_os = "macos")]
        let canvas = canvas.when(
            self.focus.is_focused(window)
                && !self.guest_notes.open
                && !self.planning()
                && !self.inspector_focused(window, cx)
                && self.viewer.is_none()
                && self.transfer.is_none()
                && !self.studio.active()
                && !self.cut.full()
                && self.canvas_shortcuts()
                && self.drag.is_none(),
            |canvas| {
                use gpui_kit::base::{TextSelection, input};

                canvas.on_action(cx.listener(|this, _: &input::SelectAll, _, cx| this.select_all(cx))).when(!self.read_only, |canvas| {
                    canvas
                        .when(!self.selected.is_empty(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Copy, window, cx| {
                                // 选中了对话里的文字时由窗口复制文字
                                if TextSelection::has_selection(window, cx) {
                                    cx.propagate();
                                } else {
                                    this.copy_selection(cx);
                                }
                            }))
                        })
                        .on_action(cx.listener(|this, _: &input::Paste, _, cx| this.paste(cx)))
                        .when(self.busy || !self.undo.is_empty() || self.unsaved_edits(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Undo, _, cx| this.history(true, cx)))
                        })
                        .when(self.busy || !self.redo.is_empty(), |el| {
                            el.on_action(cx.listener(|this, _: &input::Redo, _, cx| this.history(false, cx)))
                        })
                })
            },
        );

        canvas
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if this.preset_dialog_open() {
                    return;
                }
                if this.public_share.is_some() {
                    cx.stop_propagation();
                    return;
                }
                if this.transfer.is_some() {
                    if event.keystroke.key == "escape" {
                        this.dismiss_transfer(window, cx);
                        cx.stop_propagation();
                    }
                    return;
                }
                if this.gallery_key(event, cx) {
                    return;
                }
                if this.guest_notes.open {
                    if event.keystroke.key == "escape" {
                        this.guest_notes.open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                    return;
                }
                if this.cut.full() {
                    return;
                }
                if this.studio.active() {
                    this.photo_key(event, window, cx);
                    return;
                }
                if this.storyboard_active() && !this.planning() {
                    let escape = event.keystroke.key == "escape";
                    if escape && this.viewer.take().is_some() || escape && this.panel.take().is_some() {
                        this.focus.focus(window, cx);
                    } else if escape && this.focus.is_focused(window) {
                        this.leave_storyboard(window, cx);
                    } else if escape || matches!(event.keystroke.key.as_str(), "backspace" | "delete" | "z" | "y") {
                        return this.key_down(event, window, cx);
                    } else {
                        return;
                    }
                    cx.stop_propagation();
                    cx.notify();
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
                if event.keystroke.key == "enter" {
                    this.tools.enter_held = false;
                }
                if event.keystroke.key == "space" {
                    this.space = false;
                    cx.notify();
                }
            }))
            .when(!self.cut.full() && !self.studio.editing(), |d| d.child(self.topbar(window, cx)).child(content.child(area)))
            .when(!self.studio.editing(), |d| d.children(self.cut_view(window, cx)).children(self.resize_cut(cx)))
            .children(self.resize_chat(cx))
            .children(self.photo_view(window, cx))
            .children(self.erase_dialog(cx))
            .children(self.run_dialog(window, cx))
            .children(self.watch_dialog(window, cx))
            .children(self.node_history_dialog(window, cx))
            .children(self.node_tools_dialog(window, cx))
            .children(self.results_popup(window, cx))
            .children(self.guest_notes_dialog(window, cx))
            .children(self.director_progress(cx))
            .children(gallery)
            .children(self.transfer_dialog(window, cx))
            .children(self.preset_view(window, cx))
            .children(self.public_share_view(cx))
            .into_any_element()
    }
}
