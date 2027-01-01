//! 项目的工作台：左侧为对话栏（宽度可拖），右侧为画布栏——顶部标题栏（右侧为阶段页签）与画布（点阵底纹、居中的阶段卡片、右下角视图控制）

use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::chat::{ChatEvent, ChatPanel, ProjectAction};
use crate::i18n::t;
use crate::pages::dialogs::{PreferencesDialog, SettingsDialog};
use crate::pages::nav;
use crate::pages::widgets::{overlay, ring};
use crate::stages::editing::export_center::{ExportCenter, ExportCenterEvent};
use crate::stages::{Stage, StageEvent, assets::AssetsStage, editing::EditingStage, script::ScriptStage, storyboard::StoryboardStage};
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

pub mod card;
pub mod chrome;
pub mod layout;
pub mod overlays;
mod preview;
mod viewport;

use card::Fullscreen;
use chrome::{TITLE_BAR, stage_tabs, window_controls};
use layout::{CHAT_MIN_WIDTH, Layout, SIDEBAR_GAP, clamp_chat};
use overlays::{Overlays, ShareDialog, ShareTarget};
use viewport::Viewport;

/// 阶段卡片的宽度（剧本 640，其余 1080）、画布区域放不下时左右各留 48，上下留白按阶段，卡片至少宽 320、高 480
const CARD_MARGIN_X: f32 = 48.;
const CARD_MIN_WIDTH: f32 = 320.;
const CARD_MIN_HEIGHT: f32 = 480.;

/// 卡片垂直居中，上下留白：剧本与资产 120、故事板 82、剪辑 92
pub fn card_margin_y(stage: Stage) -> f32 {
    match stage {
        Stage::Script | Stage::Assets => 120.,
        Stage::Storyboard => 82.,
        Stage::Editing => 92.,
    }
}

/// 适应画布和进出全屏时卡片的位置与大小一起过渡
const VIEW_MS: u64 = 420;

/// 切换阶段时卡片淡入并上移 8px
const NODE_IN_MS: u64 = 360;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// 拖宽对话栏：按下时的横坐标与宽度
    Chat { x: f32, width: f32 },
    /// 平移画布，按下时的指针位置和卡片偏移
    Pan { button: MouseButton, start: Point<Pixels>, origin: Point<f32> },
}

impl Drag {
    fn button(self) -> MouseButton {
        match self {
            Self::Chat { .. } => MouseButton::Left,
            Self::Pan { button, .. } => button,
        }
    }
}

pub struct WorkspaceView {
    store: Entity<AppStore>,
    chat: Entity<ChatPanel>,
    settings: Option<Entity<SettingsDialog>>,
    preferences: Option<Entity<PreferencesDialog>>,
    export_center: Option<Entity<ExportCenter>>,
    script: Entity<ScriptStage>,
    assets: Entity<AssetsStage>,
    storyboard: Entity<StoryboardStage>,
    editing: Entity<EditingStage>,
    stage: Stage,
    viewport: Viewport,
    /// 适应画布和进出全屏共用的过渡起点
    transition: Option<(u32, Bounds<Pixels>)>,
    view_seq: u32,
    /// 切换阶段的次数，卡片淡入的动画以它区分
    stage_seq: u32,
    drag: Option<Drag>,
    live_width: Option<f32>,
    /// 画布区域在窗口中的位置与大小（上一帧量得）
    frame: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// 上一次渲染时是否全屏，变化时开始过渡
    was_fullscreen: bool,
    focus: FocusHandle,
    share: Option<Entity<ShareDialog>>,
}

impl WorkspaceView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && this.drag.is_some() {
                this.cancel_drag(cx);
            }
        })
        .detach();

        let script = cx.new(|cx| ScriptStage::new(store.clone(), window, cx));
        let assets = cx.new(|cx| AssetsStage::new(store.clone(), cx));
        let storyboard = cx.new(|cx| StoryboardStage::new(store.clone(), cx));
        let editing = cx.new(|cx| EditingStage::new(store.clone(), window, cx));

        cx.subscribe_in(&script, window, |this, _, event: &StageEvent, window, cx| this.on_stage(event, window, cx)).detach();
        cx.subscribe_in(&assets, window, |this, _, event: &StageEvent, window, cx| this.on_stage(event, window, cx)).detach();
        cx.subscribe_in(&storyboard, window, |this, _, event: &StageEvent, window, cx| this.on_stage(event, window, cx)).detach();
        cx.subscribe_in(&editing, window, |this, _, event: &StageEvent, window, cx| this.on_stage(event, window, cx)).detach();

        let chat = cx.new(|cx| ChatPanel::new(store.clone(), window, cx));
        cx.subscribe_in(&chat, window, |this, _, event: &ChatEvent, window, cx| this.on_chat(event, window, cx)).detach();

        let this = Self {
            settings: None,
            preferences: None,
            export_center: None,
            chat,
            script,
            assets,
            storyboard,
            editing,
            store,
            stage: Stage::Script,
            viewport: Viewport::default(),
            transition: None,
            view_seq: 0,
            stage_seq: 0,
            drag: None,
            live_width: None,
            frame: Default::default(),
            was_fullscreen: false,
            focus: cx.focus_handle(),
            share: None,
        };

        let weak = cx.entity().downgrade();

        cx.set_global(Overlays {
            share: std::rc::Rc::new(move |target, window, cx| {
                let _ = weak.update(cx, |this, cx| this.show_share(target, window, cx));
            }),
        });

        this
    }

    fn show_share(&mut self, target: ShareTarget, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| ShareDialog::new(self.store.clone(), target, window, cx));
        cx.subscribe_in(&dialog, window, |this, _, _: &DismissEvent, window, cx| {
            this.share = None;
            this.focus.focus(window, cx);
            cx.notify();
        })
        .detach();
        self.share = Some(dialog);
        cx.notify();
    }

    /// 处理阶段视图发出的事件
    fn on_stage(&mut self, event: &StageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StageEvent::OpenExportCenter => self.open_export(window, cx),
            StageEvent::LocateShot(key) => self.open_shot(key, cx),
            StageEvent::OpenAsset { key, version, edit } => self.open_asset(key, *version, *edit, cx),
        }
    }

    /// 打开资产详情窗：资产阶段监听存储里的请求并在自己的界面层里显示
    fn open_asset(&mut self, key: &str, version: Option<i64>, edit: bool, cx: &mut Context<Self>) {
        let request = crate::store::assets::OpenRequest { key: key.to_owned(), version, edit };

        self.store.update(cx, |store, cx| {
            store.assets.open = Some(request);
            cx.notify();
        });
    }

    fn open_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let center = cx.new(|cx| ExportCenter::new(self.store.clone(), cx));

        cx.subscribe_in(&center, window, |this, _, _: &ExportCenterEvent, window, cx| {
            this.export_center = None;
            this.focus.focus(window, cx);
            cx.notify();
        })
        .detach();
        self.export_center = Some(center);
        cx.notify();
    }

    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| SettingsDialog::new(self.store.clone(), None, window, cx));

        cx.subscribe_in(&dialog, window, |this, _, _: &DismissEvent, window, cx| {
            this.settings = None;
            this.focus.focus(window, cx);
            cx.notify();
        })
        .detach();
        self.settings = Some(dialog);
        cx.notify();
    }

    fn open_preferences(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = cx.new(|cx| PreferencesDialog::new(self.store.clone(), window, cx));

        cx.subscribe_in(&dialog, window, |this, _, _: &DismissEvent, window, cx| {
            this.preferences = None;
            this.focus.focus(window, cx);
            cx.notify();
        })
        .detach();
        self.preferences = Some(dialog);
        cx.notify();
    }

    fn open_shot(&mut self, key: &str, cx: &mut Context<Self>) {
        self.set_stage(Stage::Storyboard, cx);
        self.store.update(cx, |store, cx| store.focus_shot(key, cx));
    }

    /// 处理对话栏发出的事件：点击记录定位到对象，项目菜单的操作
    fn on_chat(&mut self, event: &ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Locate { kind, key, .. } => match kind.as_str() {
                "script" => self.set_stage(Stage::Script, cx),
                "asset" => self.open_asset(key, None, false, cx),
                "shot" => self.open_shot(key, cx),
                _ => {}
            },
            ChatEvent::Project(action) => match action {
                ProjectAction::Settings => self.open_settings(window, cx),
                ProjectAction::Preferences => self.open_preferences(window, cx),
                ProjectAction::Export => self.open_export(window, cx),
                ProjectAction::AllProjects | ProjectAction::Deleted => nav::go_projects(cx),
            },
        }
    }

    /// 切换阶段：退出全屏、回到居中位置
    pub fn set_stage(&mut self, stage: Stage, cx: &mut Context<Self>) {
        if self.stage == stage {
            return;
        }

        self.stage = stage;
        self.stage_seq += 1;
        self.reset_view();
        Fullscreen::set(false, cx);
        // 切换阶段时退出全屏不带过渡
        self.was_fullscreen = false;
        cx.notify();
    }

    /// 当前打开的卡片
    fn card(&self) -> AnyElement {
        match self.stage {
            Stage::Script => self.script.clone().into_any_element(),
            Stage::Assets => self.assets.clone().into_any_element(),
            Stage::Storyboard => self.storyboard.clone().into_any_element(),
            Stage::Editing => self.editing.clone().into_any_element(),
        }
    }

    fn header(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(TITLE_BAR))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .when(Fullscreen::get(cx), |header| header.bg(p.surface))
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_1())
            .child(stage_tabs(p, self.stage, window, cx, |this: &mut Self, stage, cx| this.set_stage(stage, cx)))
            .when(chrome::WINDOW_CONTROLS > 0., |header| header.child(window_controls()))
    }

    /// 适应画布、当前缩放百分比和帮助
    fn view_controls(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, name: &str, label: String| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .cursor_pointer()
                .wash(p.alpha1)
                .child(icon(name, 16, p.tertiary))
                .tooltip(crate::ui::tooltip::text(label))
        };

        let store = self.store.read(cx);
        let (status, warning) = store.library_status();
        let library = if store.root.is_none() { t("account.folder.title") } else { status.clone() };

        div()
            .absolute()
            .right(px(16.))
            .bottom(px(16.))
            .h(px(36.))
            .h_flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .rounded(px(12.))
            .bg(p.panel())
            .border_1()
            .border_color(p.panel_border())
            .occlude()
            .child(
                div()
                    .id("workspace-library")
                    .h(px(28.))
                    .h_flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .wash(p.alpha1)
                    .t_caption()
                    .text_color(if warning { p.warning } else { p.secondary })
                    .child(icon("nav-library", 16, if warning { p.warning } else { p.tertiary }))
                    .child(div().max_w(px(126.)).truncate().child(library))
                    .tooltip(crate::ui::tooltip::text(status))
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(crate::store::OpenLibrary)))),
            )
            .child(button("view-fit", "map", t("agent.workspace.fit")).on_click(cx.listener(|this, _, _, cx| this.recenter(cx))))
            .child(
                div()
                    .id("view-actual")
                    .h(px(28.))
                    .min_w(px(44.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .t_caption()
                    .tabular()
                    .text_color(p.tertiary)
                    .cursor_pointer()
                    .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                    .tooltip(crate::ui::tooltip::text(t("agent.workspace.actualSize")))
                    .child(format!("{}%", (self.viewport.scale * 100.).round() as u16))
                    .on_click(cx.listener(|this, _, _, cx| this.recenter(cx))),
            )
            .child(button("view-help", "help", t("agent.workspace.help")).on_click(|_, _, cx| {
                let mut site = shotpoet_core::config::site();
                site.set_path("/help");
                cx.open_url(site.as_str());
            }))
    }

    /// 点阵底纹随卡片移动和缩放，缩小时逐级减小圆点密度
    fn dots(&self, p: Palette, fullscreen: bool) -> impl IntoElement {
        let view = self.viewport;
        let stage = self.stage;
        let color = p.alpha2.opacity(view.scale.min(1.));

        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let mut step = 12. * view.scale;
                while step < 8. {
                    step *= 2.;
                }
                let radius = view.scale.max(0.5);
                let card = view.card(stage, bounds.size);
                let offset = |v: Pixels| (f32::from(v) + view.scale * 6.).rem_euclid(step);
                let origin_x = f32::from(bounds.origin.x) + offset(card.origin.x);
                let origin_y = f32::from(bounds.origin.y) + offset(card.origin.y);
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let columns = ((width - (origin_x - f32::from(bounds.origin.x))) / step).ceil().max(0.) as i32 + 1;
                let rows = ((height - (origin_y - f32::from(bounds.origin.y))) / step).ceil().max(0.) as i32 + 1;

                for row in -1..rows {
                    for column in -1..columns {
                        let x = origin_x + column as f32 * step;
                        let y = origin_y + row as f32 * step;

                        if x < f32::from(bounds.origin.x)
                            || y < f32::from(bounds.origin.y)
                            || x > f32::from(bounds.origin.x) + width
                            || y > f32::from(bounds.origin.y) + height
                        {
                            continue;
                        }

                        window.paint_quad(
                            fill(Bounds::new(point(px(x - radius), px(y - radius)), size(px(radius * 2.), px(radius * 2.))), color)
                                .corner_radii(px(radius)),
                        );
                    }
                }
            },
        )
        .absolute()
        .size_full()
        .when(fullscreen, |dots| dots.invisible())
    }

    /// 画布：阶段卡片居中，空白处按住拖动平移，滚轮平移
    fn canvas(&self, p: Palette, fullscreen: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let stage_seq = self.stage_seq;
        let positioned = self.stage_layer(fullscreen, p, cx);

        div()
            .id("canvas")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .when(fullscreen, |canvas| canvas.bg(p.surface))
            .child(self.measure_view(cx))
            .child(
                div()
                    .id("canvas-blank")
                    .absolute()
                    .size_full()
                    .when(self.drag.is_none() && !fullscreen, |blank| blank.cursor(CursorStyle::OpenHand))
                    .when(matches!(self.drag, Some(Drag::Pan { .. })), |blank| blank.cursor(CursorStyle::ClosedHand))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::start_pan))
                    .on_scroll(cx.listener(Self::scroll_view))
                    .child(self.dots(p, fullscreen)),
            )
            .child(div().id(SharedString::from(format!("stage-{stage_seq}"))).absolute().size_full().child(positioned).with_animation(
                SharedString::from(format!("node-in-{stage_seq}")),
                Animation::new(Duration::from_millis(NODE_IN_MS)).with_easing(crate::ui::motion::cubic_out),
                move |el, delta| el.opacity(delta.min(1.)).top(px(8. * (1. - delta))),
            ))
            .when(!fullscreen, |canvas| canvas.child(self.view_gestures(cx)).child(self.view_controls(p, cx)))
    }

    fn cancel_drag(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        self.live_width = None;
        cx.notify();
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Chat { x, width }) => self.live_width = Some(clamp_chat(width + f32::from(position.x) - x)),
            Some(Drag::Pan { start, origin, .. }) => {
                let offset = position - start;
                let (dx, dy) = (f32::from(offset.x), f32::from(offset.y));
                if self.viewport.pan == origin && dx.hypot(dy) <= 4. {
                    return;
                }
                self.viewport.pan = point(origin.x + dx, origin.y + dy);
            }
            None => return,
        }
        cx.notify();
    }

    fn finish_drag(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.drag_to(event.position, cx);
        if let (Some(Drag::Chat { width, .. }), Some(next)) = (self.drag, self.live_width)
            && next != width
        {
            Layout::set_chat_width(next, cx);
        }
        self.cancel_drag(cx);
        cx.stop_propagation();
    }

    /// 项目读取失败：提示与回到项目列表的入口
    fn failed(&self, p: Palette) -> impl IntoElement {
        div()
            .flex_1()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.background)
            .child(div().t_lead().text_color(p.secondary).child(t("agent.workspace.loadFailed")))
    }
}

impl Render for WorkspaceView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let fullscreen = Fullscreen::get(cx);
        // 全屏状态变化（卡片的按钮、Esc 或阶段事件）：开始一段尺寸过渡
        if fullscreen != self.was_fullscreen {
            self.transition_from(self.was_fullscreen, cx);
            self.was_fullscreen = fullscreen;
            // Esc 退出全屏要有焦点
            if fullscreen {
                let focus = self.focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }
        }
        if self.stage == Stage::Script {
            let scale = self.viewport.scale;
            self.script.update(cx, |script, cx| script.set_view_scale(scale, cx));
        }
        let layout = Layout::get(cx);
        let available = f32::from(window.viewport_size().width) - layout.inset();
        let width = clamp_chat(self.live_width.unwrap_or(layout.chat_width)).min((available - CARD_MIN_WIDTH).max(CHAT_MIN_WIDTH));
        let loading = {
            let store = self.store.read(cx);
            store.board.is_none() && store.project.is_some()
        };
        let load_failed = loading && self.store.read(cx).error.is_some() && self.store.read(cx).start.loaded;

        let handle = div()
            .id("chat-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-8.))
            .w(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .group("chat-resize")
            .child(
                div()
                    .w(px(3.))
                    .h(px(40.))
                    .rounded_full()
                    .bg(p.border_strong)
                    .when(!matches!(self.drag, Some(Drag::Chat { .. })), |grip| grip.opacity(0.))
                    .group_hover("chat-resize", |grip| grip.opacity(1.)),
            )
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag::Chat { x: f32::from(event.position.x), width });
                    this.live_width = Some(width);
                    cx.notify();
                }),
            );

        // 拖动期间的整窗捕获层：指针移出对话栏与画布栏也继续跟随
        let capture = self.drag.map(|drag| {
            overlay(
                window,
                div()
                    .id("drag-capture")
                    .size_full()
                    .occlude()
                    .cursor(match drag {
                        Drag::Chat { .. } => CursorStyle::ResizeLeftRight,
                        Drag::Pan { .. } => CursorStyle::ClosedHand,
                    })
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        if event.pressed_button == Some(drag.button()) {
                            this.drag_to(event.position, cx);
                        } else {
                            this.cancel_drag(cx);
                        }
                        cx.stop_propagation();
                    }))
                    .on_mouse_up(drag.button(), cx.listener(Self::finish_drag))
                    .on_mouse_up_out(drag.button(), cx.listener(Self::finish_drag)),
            )
        });

        div()
            .id("workspace")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_this, event: &KeyDownEvent, _window, cx| {
                if event.keystroke.key == "escape" && Fullscreen::get(cx) {
                    Fullscreen::set(false, cx);
                }
            }))
            .h_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.primary)
            .child(
                div()
                    .relative()
                    .w(px(width))
                    .h_full()
                    .flex_none()
                    .p(px(SIDEBAR_GAP))
                    .pr_0()
                    .child(
                        div()
                            .size_full()
                            .rounded(px(16.))
                            .bg(p.surface)
                            .border_1()
                            .border_color(p.panel_border())
                            .shadow(p.rail())
                            .child(self.chat.clone()),
                    )
                    .child(handle),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(loading && load_failed, |column| column.child(self.failed(p)))
                    .when(!(loading && load_failed), |column| {
                        column.child(self.header(p, window, cx)).child(self.canvas(p, fullscreen, cx))
                    }),
            )
            .children(capture)
            // 资产详情窗从别的阶段打开时，资产阶段隐藏渲染，浮层照常显示
            .when(
                self.stage != Stage::Assets && (self.store.read(cx).assets.open.is_some() || self.assets.read(cx).has_overlay()),
                |root| root.child(div().absolute().size(px(0.)).overflow_hidden().child(self.assets.clone())),
            )
            .children(self.settings.clone().map(|view| div().child(view)))
            .children(self.preferences.clone().map(|view| div().child(view)))
            .children(self.export_center.clone().map(|view| div().child(view)))
            .children(self.share.clone().map(|view| div().child(view)))
    }
}
