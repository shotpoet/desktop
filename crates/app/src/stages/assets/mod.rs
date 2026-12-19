//! 资产阶段：按类别分组的资产卡网格、版本历史、详情窗与大图

use std::{cell::Cell, rc::Rc};

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::store::{
    AppStore,
    assets::{OpenRequest, asset_episodes},
};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

mod card;
mod cover;
mod dialog;
mod history;
mod kit;
mod picker;
mod viewer;

use dialog::{AssetDialog, DialogEvent};
use kit::{Kind, alpha, head_button, layer, ring};
use viewer::ViewedImage;

/// 阶段向工作台发出的事件
pub enum AssetsEvent {
    /// 打开导出中心
    Export,
    /// 全屏状态变化
    #[allow(dead_code)]
    Fullscreen(bool),
}

impl EventEmitter<AssetsEvent> for AssetsStage {}

pub struct AssetsStage {
    store: Entity<AppStore>,
    kind: Kind,
    /// 网格的可用宽度，由上一帧的布局测得
    grid_width: Rc<Cell<f32>>,
    dialog: Option<Entity<AssetDialog>>,
    pending_open: Option<OpenRequest>,
    viewer: Option<ViewedImage>,
    history: bool,
    fullscreen: bool,
    /// 新建卡的资源库选图弹层所属的类别
    picking: Option<Kind>,
    /// 「问 Agent」弹层所属的资产
    asking: Option<String>,
    ask_input: Option<Entity<gpui_kit::component::input::InputState>>,
    focus: FocusHandle,
    viewer_focus: FocusHandle,
    focus_viewer: bool,
    /// 已登记窗口外观变化的观察，深浅色切换时重新绘制
    watching: bool,
    confirm_focused: bool,
    /// 弹层刚被点击外部关闭的时刻：同一次点击随后落在触发按钮上时不再打开
    dismissed: Option<std::time::Instant>,
    scroll: ScrollHandle,
}

impl AssetsStage {
    pub fn new(store: Entity<AppStore>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |this, store, cx| {
            if let Some(request) = store.update(cx, |store, _| store.assets.open.take()) {
                this.pending_open = Some(request);
            }

            store.update(cx, |store, cx| store.assets_changed(cx));
            cx.notify();
        })
        .detach();

        store.update(cx, |store, cx| store.assets_changed(cx));

        Self { store, kind: Kind::Character, grid_width: Rc::new(Cell::new(0.)), dialog: None, pending_open: None, viewer: None, history: false, fullscreen: false, picking: None, asking: None, ask_input: None, focus: cx.focus_handle(), viewer_focus: cx.focus_handle(), focus_viewer: false, watching: false, confirm_focused: false, dismissed: None, scroll: ScrollHandle::new() }
    }

    /// 「问 Agent」的输入框，第一次用到时创建，Enter 发送
    fn ask_input(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Entity<gpui_kit::component::input::InputState> {
        if let Some(input) = &self.ask_input {
            return input.clone();
        }

        let input = cx.new(|cx| gpui_kit::component::input::InputState::new(window, cx).placeholder(t("agent.workspace.askPlaceholder")));

        cx.subscribe_in(&input, window, |this, _, event: &gpui_kit::component::input::InputEvent, window, cx| {
            if matches!(event, gpui_kit::component::input::InputEvent::PressEnter { .. }) {
                this.send_ask(window, cx);
            }
        })
        .detach();
        self.ask_input = Some(input.clone());

        input
    }

    /// 打开资产详情窗：`version` 为先显示的版本，`edit` 为打开时就展开 AI 修改
    pub fn open_asset(&mut self, request: OpenRequest, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.store.clone();
        let dialog = cx.new(|cx| AssetDialog::new(store, request, window, cx));

        cx.subscribe(&dialog, |this, _, event: &DialogEvent, cx| match event {
            DialogEvent::Close => {
                this.dialog = None;
                this.viewer = None;
                cx.notify();
            }
            DialogEvent::View(image) => {
                let key = image.file.clone();

                this.store.update(cx, |store, cx| store.load_image(&key, cx));
                this.viewer = Some(image.clone());
                this.focus_viewer = true;
                cx.notify();
            }
        })
        .detach();

        self.dialog = Some(dialog);
        self.history = false;
        self.picking = None;
        self.asking = None;
        cx.notify();
    }

    fn set_kind(&mut self, kind: Kind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.picking = None;
            self.scroll.set_offset(point(px(0.), px(0.)));
            cx.notify();
        }
    }

    /// 点击弹层之外：关闭历史、选图与问 Agent 弹层
    fn dismiss(&mut self, cx: &mut Context<Self>) {
        self.history = false;
        self.picking = None;
        self.asking = None;
        self.dismissed = Some(std::time::Instant::now());
        cx.notify();
    }

    fn recently_dismissed(&self) -> bool {
        self.dismissed.is_some_and(|at| at.elapsed() < std::time::Duration::from_millis(200))
    }

    /// 把「问 Agent」输入框里的内容连同这个资产的引用发给当前对话
    fn send_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.asking.clone() else { return };
        let Some(input) = self.ask_input.clone() else { return };
        let text = input.read(cx).value().to_string();

        if text.trim().is_empty() {
            return;
        }

        input.update(cx, |input, cx| input.set_value("", window, cx));

        let this = cx.entity();

        self.store.update(cx, |store, cx| {
            store.asset_ask(&key, text, cx, move |_, ok, cx| {
                if ok {
                    this.update(cx, |this, cx| {
                        this.asking = None;
                        cx.notify();
                    });
                }
            })
        });
    }

    fn segmented(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let counts: Vec<(Kind, usize)> = self.store.read(cx).board.as_ref().map(|board| Kind::ALL.map(|kind| (kind, board.assets.iter().filter(|asset| Kind::of(&asset.kind) == kind).count()))).map(|list| list.to_vec()).unwrap_or_else(|| Kind::ALL.map(|kind| (kind, 0)).to_vec());

        div().h_flex().gap(px(8.)).px_4().pt_4().children(counts.into_iter().map(|(kind, count)| {
            let active = self.kind == kind;

            div()
                .id(SharedString::from(format!("kind-{}", kind.id())))
                .h(px(36.))
                .px(px(12.))
                .flex_none()
                .flex()
                .items_center()
                .rounded_full()
                .t_body()
                .cursor_pointer()
                .text_color(if active { p.inverse } else { p.primary })
                .when(active, |pill| pill.bg(p.secondary))
                .when(!active, |pill| pill.hover(|hover| hover.bg(p.alpha1)))
                .child(t(kind.label_key()))
                .child(div().ml(px(4.)).child(count.to_string()))
                .on_click(cx.listener(move |this, _, _, cx| this.set_kind(kind, cx)))
        }))
    }

    fn header(&self, p: Palette, has_assets: bool, has_versions: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let history = self.history;
        let entries = self.history_view(p, cx);

        div()
            .h(px(44.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .pr(px(8.))
            .pl_4()
            .child(icon("agent-assets", 20, p.primary))
            .child(div().min_w_0().truncate().t_body_strong().text_color(p.primary).child(t("agent.workspace.assets")))
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .relative()
                            .child(head_button("history", "history", p, history, !has_versions).tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(t("agent.assets.history")).build(window, cx)).when(has_versions, |button| {
                                button.on_click(cx.listener(|this, _, window, cx| {
                                    if !this.recently_dismissed() {
                                        this.history = !this.history;
                                        window.focus(&this.focus, cx);
                                    }
                                    cx.notify();
                                }))
                            }))
                            .when(history, |wrapper| wrapper.child(entries)),
                    )
                    .child(head_button("export", "download", p, false, !has_assets).tooltip(|window, cx| gpui_kit::component::tooltip::Tooltip::new(t("agent.workspace.export")).build(window, cx)).when(has_assets, |button| button.on_click(cx.listener(|_, _, _, cx| cx.emit(AssetsEvent::Export)))))
                    .child(
                        head_button("fullscreen", if self.fullscreen { "fullscreen-exit" } else { "fullscreen" }, p, false, false)
                            .tooltip({
                                let fullscreen = self.fullscreen;
                                move |window, cx| gpui_kit::component::tooltip::Tooltip::new(t(if fullscreen { "agent.workspace.exitFullscreen" } else { "agent.workspace.fullscreen" })).build(window, cx)
                            })
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.fullscreen = !this.fullscreen;
                                cx.emit(AssetsEvent::Fullscreen(this.fullscreen));
                                cx.notify();
                            })),
                    ),
            )
    }
}

impl Render for AssetsStage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(request) = self.pending_open.take() {
            self.open_asset(request, window, cx);
        }

        let confirming = self.store.read(cx).assets.confirm_cancel.is_some();

        if confirming && !self.confirm_focused {
            window.focus(&self.focus, cx);
        }

        self.confirm_focused = confirming;

        if !self.watching {
            self.watching = true;
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()).detach();
        }

        if self.focus_viewer && self.viewer.is_some() {
            self.focus_viewer = false;
            window.focus(&self.viewer_focus, cx);
        }

        let p = cx.theme();
        let store = self.store.clone();
        let (has_assets, has_versions, loaded) = {
            let source = store.read(cx);

            (source.board.as_ref().is_some_and(|board| !board.assets.is_empty()), source.board.as_ref().is_some_and(|board| board.assets.iter().any(|asset| !asset.versions.is_empty())), source.board.is_some())
        };

        let _ = asset_episodes;
        let body = if loaded { self.grid(p, window, cx).into_any_element() } else { div().into_any_element() };
        let width = self.grid_width.clone();

        div()
            .relative()
            .size_full()
            .flex()
            .justify_center()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key != "escape" {
                    return;
                }

                // Esc 先关大图，再关弹层与确认框
                if this.viewer.is_some() {
                    this.viewer = None;
                } else if this.store.read(cx).assets.confirm_cancel.is_some() {
                    this.store.update(cx, |store, cx| {
                        store.assets.confirm_cancel = None;
                        cx.notify();
                    });
                } else if this.history || this.picking.is_some() || this.asking.is_some() {
                    this.dismiss(cx);
                } else {
                    return;
                }

                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .v_flex()
                    .w_full()
                    .when(!self.fullscreen, |card| card.max_w(px(1080.)))
                    .h_full()
                    .overflow_hidden()
                    .rounded(px(20.))
                    .bg(p.background)
                    .shadow(ring(p))
                    .child(self.header(p, has_assets, has_versions, cx))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .rounded(px(20.))
                            .bg(alpha(p.surface, 0.85))
                            .child(
                                canvas(
                                    {
                                        let width = width.clone();

                                        move |bounds, _, _| width.set(bounds.size.width.into())
                                    },
                                    |_, _, _, _| {},
                                )
                                .absolute()
                                .top_0()
                                .left_0()
                                .size_full(),
                            )
                            .child(self.segmented(p, cx))
                            .child(div().id("assets-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(body)),
                    ),
            )
            .when_some(self.dialog.clone(), |root, dialog| root.child(layer(window, 10, dialog)))
            .when_some(self.viewer.clone(), |root, image| root.child(layer(window, 20, self.viewer_view(p, image, window, cx))))
            .when(self.store.read(cx).assets.confirm_cancel.is_some(), |root| root.child(layer(window, 15, self.confirm_cancel(p, cx))))
            .when_some(self.store.read(cx).assets.toast.clone(), |root, toast| root.child(layer(window, 30, self.toast_view(p, toast))))
    }
}
