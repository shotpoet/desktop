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
mod frame;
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
    /// 为草稿新建上游节点
    Feed,
    /// 节点的右键菜单
    Menu,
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
    Tools,
}

/// 属性面板的宽度
const DETAILS: f32 = 310.;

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
    /// 松手后正在收回的连线
    returning: Option<edges::Returning>,
    /// 拖线经过的卡片的侧倾
    tilt: Option<surface::Tilt>,
    /// 刚完成的整理
    tidied: Option<toolbar::Tidied>,
    /// 上次布局时折叠的画框，载入前为空
    folds: Option<HashSet<String>>,
    cutter: edges::Cutter,
    sources: Vec<String>,
    filter: Entity<InputState>,
    library: panels::Library,
    adding: panels::Adding,
    results: Option<results::Picker>,
    imports: imports::Imports,
    slots: media::Slots,
    chat_open: bool,
    /// 选中单个节点时显示右侧的详情面板
    details: bool,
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
            size: (f32::from(viewport.width) - frame::INSET * 2., f32::from(viewport.height) - chrome::TITLE_BAR - frame::INSET),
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
            returning: None,
            tilt: None,
            tidied: None,
            folds: None,
            cutter: Default::default(),
            sources: vec![],
            filter,
            library: Default::default(),
            adding: Default::default(),
            results: None,
            imports: imports::Imports::default(),
            slots: Default::default(),
            chat_open: false,
            details: false,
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
        if !this.guest {
            frame::remember(&this.store, &this.slug, cx);
        }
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
        ((self.visible_size().0 + 56.) * 0.5, self.size.1 * 0.5)
    }
    /// 属性面板及其右边距的宽度
    fn details_width(&self) -> f32 {
        let shown = (self.details || self.storyboard_active())
            && self.selected.len() == 1
            && self.node_name_input().is_none()
            && self.boxes.contains_key(&self.selected[0]);

        if shown { DETAILS + frame::INSET } else { 0. }
    }

    fn show_details(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        self.details = true;
        cx.notify();
    }

    /// 画布右侧被悬浮面板占用的宽度：对话面板与属性面板
    fn inspector_width(&self) -> f32 {
        self.details_width() + self.chat_width()
    }

    fn visible_size(&self) -> XY {
        ((self.size.0 - self.inspector_width()).max(1.), self.size.1)
    }

    fn relayout(&mut self) {
        let folds: HashSet<_> = self.frames.iter().filter(|f| f["collapsed"] == true).map(|f| key(f).to_owned()).collect();
        let turned = self.tidied.is_none() && self.folds.as_ref().is_some_and(|old| *old != folds);
        let before = turned.then(|| (self.boxes.clone(), self.frame_boxes.clone()));
        self.folds = (!self.frames.is_empty() || !self.nodes.is_empty()).then_some(folds);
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
            self.lay_grids();
            self.apply_drag_preview();
        }
        self.selected.retain(|k| self.boxes.contains_key(k));
        if let Some(before) = before {
            self.note_fold(before);
        }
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
        self.manage.picked = None;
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
    fn position_toast(&self, window: &Window, controls: bool, cx: &mut App) {
        let dock = if self.cut.open() && !self.cut.full() && !self.studio.editing() {
            (f32::from(window.viewport_size().height) - chrome::TITLE_BAR - frame::INSET - self.size.1).max(0.)
        } else {
            0.
        };
        let mut margins = Edges { left: 16., right: 16., top: 16., bottom: dock + 16. };
        if controls {
            let area = self.overlay_area();
            let left = f32::from(self.bounds.get().origin.x);
            margins.left = left + area.x;
            margins.right = f32::from(window.viewport_size().width) - left - area.x - area.w;
            margins.bottom = dock + frame::INSET + self.size.1 - area.y - area.h;
        }
        toast::set_margins(cx, margins);
    }
}

impl Canvas {
    /// 检查器、面板与查看器。画布和素材视图共用，`alone` 表示没有打开结果图库
    fn overlays(&mut self, mut area: Div, alone: bool, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        if self.details_width() > 0.
            && !matches!(self.drag, Some(Drag::Select { .. }))
            && !self.moving_cards()
            && !matches!(self.inspector.pending_reveal, Some((true, _)))
        {
            area = area.child(
                div()
                    .absolute()
                    .top(px(frame::INSET))
                    .bottom(px(frame::INSET))
                    .right(px(self.chat_width() + frame::INSET))
                    .w(px(DETAILS))
                    .rounded(px(20.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.surface)
                    .shadow(p.rail())
                    .overflow_hidden()
                    .occlude()
                    .child(self.inspector(window, cx)),
            );
        }
        area = area.children(self.maker_popup(window, cx)).children(self.inspector_popup(window, cx)).children(self.recovery_notice(cx));
        if let Some(panel) = self.panel {
            area = area.child(self.panel_view(panel, window, cx));
        }
        if self.failed && self.panel.is_none() {
            area = area.child(
                div().absolute().top(px(12.)).left(px(72.)).child(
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
        self.check_picked();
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
        if let [id] = self.selected.as_slice()
            && !self.frame_picked()
            && let Some(node) = self.node(id).cloned()
        {
            self.bind_selected(&node, window, cx);
            self.follow_upscale(&node, window, cx);
        }
        let story = self.script_view(window, cx);
        let batch = self.batch_view(window, cx);
        self.sync_follow(window);
        self.follow_results(window, cx);
        self.sync_extractor(cx);
        let gallery = self.sync_gallery(cx);
        let chat = self.chat_open && self.chat_ready(cx);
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
        self.arrange_writing(cx);
        let selection_tools = self.selection_tools(window, cx).or_else(|| self.frame_bar(window, cx)).or_else(|| self.node_bar(window, cx));
        let make_bar = self.make_bar(window, cx);
        let maker = self.maker_view(window, cx);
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
        } else if self.storyboard_active() && !self.studio.editing() {
            area = area.child(self.storyboard(window, cx));
            area = self.overlays(area, gallery.is_none(), p, window, cx);
        } else if !self.studio.editing() {
            controls_visible = true;
            self.load_video_poster(cx);
            self.glide_tidied(window, cx);
            area = area.child(self.surface(p, window, cx));
            let comments = self.comment_popovers(cx);
            if self.nodes.is_empty() && self.frames.is_empty() && !self.read_only && !self.busy && !self.commenting() && comments.is_none()
            {
                self.fetch_fixed_models(cx);
                area = area.child(self.empty_board(p, cx));
            }
            area = area.child(self.live_overlay(window, cx)).child(self.toolbar(p, cx)).child(self.controls(p, cx));
            if self.group_panel_rect().is_some() {
                area = area.child(self.panel_view(Panel::Groups, window, cx));
            }
            area = area
                .when(!chat && !self.read_only && self.agent_enabled(cx), |area| area.child(self.assistant_entry(p, cx)))
                .children(self.map_view(p, cx))
                .children(maker)
                .children(selection_tools)
                .children(make_bar)
                .children(self.tidied_bar(p, cx))
                .children(comments)
                .children(self.control_popup(window, cx));
            area = self.overlays(area, gallery.is_none(), p, window, cx);
        }
        self.position_toast(window, controls_visible, cx);
        area = area.child(frame::corners(p));
        let content = div().h_flex().flex_1().min_h_0().px(px(frame::INSET)).pb(px(frame::INSET)).bg(p.surface);
        // 收起时先淡出再移除
        let shown = ui::motion::tween(window, "canvas-chat", if chat { 1. } else { 0. }, 320, ui::motion::cubic_out);
        let panel = (chat || (shown > 0.01 && self.chat_ready(cx))).then(|| {
            let docked = self.assistant.docked();
            let width = self.chat_panel_width(window);

            div()
                .id("canvas-chat-frame")
                .relative()
                .left(px(20. * (1. - shown)))
                .opacity(shown)
                .w(px(width))
                .h_full()
                .flex_none()
                .when(docked, |panel| panel.ml(px(frame::INSET)))
                .child(self.assistant_panel(window, cx))
        });
        let (floating, beside) = if self.assistant.docked() { (None, panel) } else { (panel, None) };
        area = area.children(
            floating.map(|panel| div().absolute().top(px(frame::INSET)).right(px(frame::INSET)).bottom(px(frame::INSET)).child(panel)),
        );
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
                    && !self.scripting()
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
                && !self.scripting()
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
                if this.scripting() && !this.planning() {
                    return this.script_key(event, window, cx);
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
            .when(!self.studio.editing(), |d| d.child(self.topbar(window, cx)).child(content.child(area).children(beside)))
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
            .children(story)
            .children(batch)
            .children(self.writing_sheet(window, cx))
            .children(self.preset_view(window, cx))
            .children(self.maker_dialog())
            .children(self.public_share_view(cx))
            .into_any_element()
    }
}
