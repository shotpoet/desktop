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

pub mod card;
pub mod chrome;
pub mod layout;
pub mod overlays;

use card::Fullscreen;
use chrome::{TITLE_BAR, stage_tabs, window_controls};
use layout::{CHAT_MAX_WIDTH, CHAT_MIN_WIDTH, Layout, clamp_chat, spring};
use overlays::{ImageViewer, Overlays, ShareDialog, ShareTarget, ViewedImage};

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

/// 居中与适应的过渡：400ms 弹簧曲线
const PAN_MS: u64 = 420;

/// 进出全屏时卡片尺寸与位置的过渡：420ms 弹簧曲线
const FULLSCREEN_MS: u64 = 420;

/// 切换阶段时卡片淡入并上移 8px
const NODE_IN_MS: u64 = 300;

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    /// 拖宽对话栏：按下时的横坐标与宽度
    Chat { x: f32, width: f32 },
    /// 平移画布：上一次的指针位置
    Pan { x: f32, y: f32 },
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
    /// 画布内容相对居中位置的平移
    pan: Point<f32>,
    /// 居中或适应时的过渡：（序号，起点）；过渡结束后清掉
    pan_anim: Option<(u32, Point<f32>)>,
    pan_seq: u32,
    /// 切换阶段的次数，卡片淡入的动画以它区分
    stage_seq: u32,
    drag: Option<Drag>,
    live_width: Option<f32>,
    /// 画布区域在窗口中的位置与大小（上一帧量得）
    frame: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// 上一次渲染时是否全屏，变化时开始过渡
    was_fullscreen: bool,
    /// 进出全屏的过渡：（序号，是否进入）
    fullscreen_anim: Option<(u32, bool)>,
    fullscreen_seq: u32,
    focus: FocusHandle,
    share: Option<Entity<ShareDialog>>,
    viewer: Option<Entity<ImageViewer>>,
}

impl WorkspaceView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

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
            pan: point(0., 0.),
            pan_anim: None,
            pan_seq: 0,
            stage_seq: 0,
            drag: None,
            live_width: None,
            frame: Default::default(),
            was_fullscreen: false,
            fullscreen_anim: None,
            fullscreen_seq: 0,
            focus: cx.focus_handle(),
            share: None,
            viewer: None,
        };

        let weak = cx.entity().downgrade();
        let _opener = weak.clone();

        cx.set_global(Overlays {
            share: std::rc::Rc::new({
                let weak = weak.clone();
                move |target, window, cx| {
                    let _ = weak.update(cx, |this, cx| this.show_share(target, window, cx));
                }
            }),
            image: std::rc::Rc::new(move |images, index, window, cx| {
                let _ = weak.update(cx, |this, cx| this.show_viewer(images, index, window, cx));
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

    fn show_viewer(&mut self, images: Vec<ViewedImage>, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = cx.new(|cx| ImageViewer::new(self.store.clone(), images, index, window, cx));
        cx.subscribe_in(&viewer, window, |this, _, _: &DismissEvent, window, cx| {
            this.viewer = None;
            this.focus.focus(window, cx);
            cx.notify();
        })
        .detach();
        self.viewer = Some(viewer);
        cx.notify();
    }

    /// 处理阶段视图发出的事件
    fn on_stage(&mut self, event: &StageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            StageEvent::Fullscreen(on) => Fullscreen::set(*on, cx),
            StageEvent::OpenExportCenter => self.open_export(window, cx),
            StageEvent::SwitchStage(stage) => self.set_stage(*stage, cx),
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

    /// 处理对话栏发出的事件：点击记录定位到对象，项目菜单的操作
    fn on_chat(&mut self, event: &ChatEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            ChatEvent::Locate { kind, key, .. } => match kind.as_str() {
                "script" => self.set_stage(Stage::Script, cx),
                "asset" => self.open_asset(key, None, false, cx),
                "shot" => {
                    self.set_stage(Stage::Storyboard, cx);
                    let key = key.clone();
                    self.store.update(cx, |store, cx| store.focus_shot(&key, cx));
                }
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

    pub fn stage(&self) -> Stage {
        self.stage
    }

    /// 切换阶段：退出全屏、回到居中位置
    pub fn set_stage(&mut self, stage: Stage, cx: &mut Context<Self>) {
        if self.stage == stage {
            return;
        }

        self.stage = stage;
        self.stage_seq += 1;
        self.pan = point(0., 0.);
        self.pan_anim = None;
        Fullscreen::set(false, cx);
        // 切换阶段时退出全屏不带过渡
        self.was_fullscreen = false;
        self.fullscreen_anim = None;
        cx.notify();
    }

    /// 居中：当前视图回到画布中央，带过渡
    fn recenter(&mut self, cx: &mut Context<Self>) {
        if self.pan == point(0., 0.) {
            return;
        }

        self.pan_seq += 1;
        self.pan_anim = Some((self.pan_seq, self.pan));
        self.pan = point(0., 0.);

        let seq = self.pan_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(PAN_MS + 40)).await;
            let _ = this.update(cx, |this, cx| {
                if this.pan_anim.is_some_and(|(id, _)| id == seq) {
                    this.pan_anim = None;
                    cx.notify();
                }
            });
        })
        .detach();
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

    fn header(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .h(px(TITLE_BAR))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .bg(p.surface)
            .shadow(ring(p))
            .window_control_area(WindowControlArea::Drag)
            .child(div().flex_1())
            .child(stage_tabs(p, self.stage, cx, |this: &mut Self, stage, cx| this.set_stage(stage, cx)))
            .when(chrome::WINDOW_CONTROLS > 0., |header| header.child(window_controls()))
    }

    /// 画布右下角的视图组：适应画布、缩放百分比（桌面版画面不缩放，固定 100%）与帮助
    fn view_controls(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let button = |id: &'static str, name: &str, label: String| {
            div()
                .id(id)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|item| item.bg(p.alpha1))
                .child(icon(name, 16, p.tertiary))
                .tooltip(crate::ui::tooltip::text(label))
        };

        div()
            .absolute()
            .right(px(16.))
            .bottom(px(16.))
            .h(px(36.))
            .h_flex()
            .items_center()
            .gap(px(2.))
            .px(px(4.))
            .rounded_full()
            .bg(p.background)
            .occlude()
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
                    .rounded_full()
                    .t_caption()
                    .text_color(p.tertiary)
                    .cursor_pointer()
                    .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                    .tooltip(crate::ui::tooltip::text(t("agent.workspace.actualSize")))
                    .child("100%")
                    .on_click(cx.listener(|this, _, _, cx| this.recenter(cx))),
            )
            .child(button("view-help", "help", t("agent.workspace.help")).on_click(|_, _, cx| {
                let mut site = shotpoet_core::config::site();
                site.set_path("/help");
                cx.open_url(site.as_str());
            }))
    }

    /// 点阵底纹：间距 12、半径 1 的 `alpha2` 圆点，随平移移动
    fn dots(&self, p: Palette, fullscreen: bool) -> impl IntoElement {
        let pan = self.pan;
        let color = p.alpha2;

        canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let (step, radius) = (12., 1.);
                let origin_x = f32::from(bounds.origin.x) + pan.x.rem_euclid(step) + 6.;
                let origin_y = f32::from(bounds.origin.y) + pan.y.rem_euclid(step) + 6.;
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
        let stage = self.stage;
        let stage_seq = self.stage_seq;
        let pan = self.pan;
        let anim = self.pan_anim;
        let margin_y = card_margin_y(stage);

        let wrapper = div().absolute().w_full().h_full().flex().items_center().justify_center();
        let content = if fullscreen {
            wrapper.top(px(0.)).left(px(0.)).child(div().size_full().child(self.card()))
        } else {
            wrapper.px(px(CARD_MARGIN_X)).py(px(margin_y)).child(
                div()
                    .w_full()
                    .max_w(px(stage.width()))
                    .min_w(px(CARD_MIN_WIDTH))
                    .h_full()
                    .min_h(px(CARD_MIN_HEIGHT))
                    .occlude()
                    .child(self.card()),
            )
        };

        let frame = self.frame.get().size;
        let (fw, fh) = (f32::from(frame.width), f32::from(frame.height));

        let positioned = match (self.fullscreen_anim, anim) {
            // 进出全屏：卡片的位置与尺寸在居中的卡片与整个画布区域之间过渡
            (Some((seq, entering)), _) if fw > 0. => {
                let cw = stage.width().min(fw - CARD_MARGIN_X * 2.).max(CARD_MIN_WIDTH);
                let ch = (fh - margin_y * 2.).max(CARD_MIN_HEIGHT);
                let normal = ((fw - cw) / 2. + pan.x, (fh - ch) / 2. + pan.y, cw, ch);
                let full = (0., 0., fw, fh);
                let (from, to) = if entering { (normal, full) } else { (full, normal) };
                let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;

                div()
                    .absolute()
                    .left(px(from.0))
                    .top(px(from.1))
                    .w(px(from.2))
                    .h(px(from.3))
                    .child(div().size_full().occlude().child(self.card()))
                    .with_animation(
                        SharedString::from(format!("fullscreen-{seq}")),
                        Animation::new(Duration::from_millis(FULLSCREEN_MS)).with_easing(spring),
                        move |el, t| {
                            el.left(px(lerp(from.0, to.0, t)))
                                .top(px(lerp(from.1, to.1, t)))
                                .w(px(lerp(from.2, to.2, t)))
                                .h(px(lerp(from.3, to.3, t)))
                        },
                    )
                    .into_any_element()
            }
            (_, Some((seq, from))) if !fullscreen => content
                .with_animation(
                    SharedString::from(format!("pan-{seq}")),
                    Animation::new(Duration::from_millis(PAN_MS)).with_easing(spring),
                    move |el, delta| el.left(px(from.x * (1. - delta))).top(px(from.y * (1. - delta))),
                )
                .into_any_element(),
            _ if fullscreen => content.into_any_element(),
            _ => content.left(px(pan.x)).top(px(pan.y)).into_any_element(),
        };
        let measure = self.frame.clone();

        div()
            .id("canvas")
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(if fullscreen { p.surface } else { p.background })
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                if Fullscreen::get(cx) {
                    return;
                }

                let delta = event.delta.pixel_delta(window.line_height());
                this.pan = point(this.pan.x + f32::from(delta.x), this.pan.y + f32::from(delta.y));
                this.pan_anim = None;
                cx.notify();
            }))
            .child(canvas(move |bounds, _, _| measure.set(bounds), |_, _, _, _| ()).absolute().size_full())
            .child(
                div()
                    .id("canvas-blank")
                    .absolute()
                    .size_full()
                    .when(self.drag.is_none() && !fullscreen, |blank| blank.cursor(CursorStyle::OpenHand))
                    .when(matches!(self.drag, Some(Drag::Pan { .. })), |blank| blank.cursor(CursorStyle::ClosedHand))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _, cx| {
                            if Fullscreen::get(cx) {
                                return;
                            }
                            this.drag = Some(Drag::Pan { x: f32::from(event.position.x), y: f32::from(event.position.y) });
                            this.pan_anim = None;
                            cx.notify();
                        }),
                    )
                    .child(self.dots(p, fullscreen)),
            )
            .child(div().id(SharedString::from(format!("stage-{stage_seq}"))).absolute().size_full().child(positioned).with_animation(
                SharedString::from(format!("node-in-{stage_seq}")),
                Animation::new(Duration::from_millis(NODE_IN_MS)),
                move |el, delta| el.opacity(delta.min(1.)).top(px(8. * (1. - delta))),
            ))
            .when(!fullscreen, |canvas| canvas.child(self.view_controls(p, cx)))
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
            self.was_fullscreen = fullscreen;
            self.fullscreen_seq += 1;
            let seq = self.fullscreen_seq;
            self.fullscreen_anim = Some((seq, fullscreen));
            // Esc 退出全屏要有焦点
            if fullscreen {
                let focus = self.focus.clone();
                window.defer(cx, move |window, cx| focus.focus(window, cx));
            }

            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(FULLSCREEN_MS + 60)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.fullscreen_anim.is_some_and(|(id, _)| id == seq) {
                        this.fullscreen_anim = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let layout = Layout::get(cx);
        let width = clamp_chat(self.live_width.unwrap_or(layout.chat_width))
            .min((f32::from(window.viewport_size().width) - 320.).max(CHAT_MIN_WIDTH));
        let loading = {
            let store = self.store.read(cx);
            store.board.is_none() && store.project.is_some()
        };
        let load_failed = loading && self.store.read(cx).error.is_some() && self.store.read(cx).start.loaded;
        let _ = (CHAT_MAX_WIDTH, load_failed);

        let handle = div()
            .id("chat-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-3.))
            .w(px(6.))
            .cursor(CursorStyle::ResizeLeftRight)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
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
                    .cursor(match drag {
                        Drag::Chat { .. } => CursorStyle::ResizeLeftRight,
                        Drag::Pan { .. } => CursorStyle::ClosedHand,
                    })
                    .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| match this.drag {
                        Some(Drag::Chat { x, width }) => {
                            this.live_width = Some(clamp_chat(width + f32::from(event.position.x) - x));
                            cx.notify();
                        }
                        Some(Drag::Pan { x, y }) => {
                            let (nx, ny) = (f32::from(event.position.x), f32::from(event.position.y));
                            this.pan = point(this.pan.x + nx - x, this.pan.y + ny - y);
                            this.drag = Some(Drag::Pan { x: nx, y: ny });
                            cx.notify();
                        }
                        None => {}
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let (Some(Drag::Chat { .. }), Some(width)) = (this.drag, this.live_width) {
                                Layout::set_chat_width(width, cx);
                            }
                            this.drag = None;
                            this.live_width = None;
                            cx.notify();
                        }),
                    ),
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
                    .bg(p.surface)
                    .shadow(ring(p))
                    .child(div().size_full().child(self.chat.clone()))
                    .child(handle),
            )
            .child(
                div()
                    .v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when(loading && load_failed, |column| column.child(self.failed(p)))
                    .when(!(loading && load_failed), |column| column.child(self.header(p, cx)).child(self.canvas(p, fullscreen, cx))),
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
            .children(self.viewer.clone().map(|view| div().child(view)))
    }
}
