//! 窗口标题栏的部件：红绿灯占位、侧栏开关、Windows 与 Linux 窗口按钮的占位、阶段页签；标题栏高 52，整行可拖动窗口

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::layout::Layout;
use crate::i18n::t;
use crate::stages::Stage;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{TRAFFIC_LIGHTS, icon};

/// 标题栏高度：`h-13`
pub const TITLE_BAR: f32 = 52.;

/// Windows 与 Linux 的窗口按钮占位：`w-36`
pub const WINDOW_CONTROLS: f32 = if cfg!(target_os = "macos") { 0.0 } else { 144.0 };

/// macOS 红绿灯的占位，与标题栏左内边距 12 合计 80
pub fn traffic_lights() -> Div {
    div().w(px(TRAFFIC_LIGHTS)).h(px(1.)).flex_none()
}

/// Windows 与 Linux 窗口按钮的占位
pub fn window_controls() -> Div {
    div().w(px(WINDOW_CONTROLS)).h(px(1.)).flex_none()
}

/// 侧栏开关：36 的圆形按钮，收起时图标为展开
pub fn sidebar_toggle(p: Palette, collapsed: bool) -> impl IntoElement {
    div()
        .id("sidebar-toggle")
        .size(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .cursor_pointer()
        .hover(|item| item.bg(p.alpha1))
        .child(icon(if collapsed { "panel-expand" } else { "panel-collapse" }, 20, p.secondary))
        .tooltip(crate::ui::tooltip::text(t(if collapsed { "desktop.sidebar.show" } else { "desktop.sidebar.hide" })))
        .on_click(|_, _, cx| Layout::toggle_sidebar(cx))
}

/// 最左侧一栏标题栏开头的部件：红绿灯的占位与侧栏开关；导航侧栏展开时它们在侧栏顶部，这里不显示
pub fn window_start(cx: &App) -> Option<AnyElement> {
    let layout = Layout::get(cx);
    let p = cx.theme();

    layout
        .sidebar_collapsed
        .then(|| div().h_flex().items_center().flex_none().child(traffic_lights()).child(sidebar_toggle(p, true)).into_any_element())
}

/// 标题栏右侧的阶段页签：`surface_hover` 底的胶囊，当前阶段为 `surface` 底、带阴影
pub fn stage_tabs<V: 'static>(
    p: Palette,
    current: Stage,
    cx: &mut Context<V>,
    on_stage: impl Fn(&mut V, Stage, &mut Context<V>) + Clone + 'static,
) -> impl IntoElement {
    div().h(px(40.)).flex_none().h_flex().items_center().gap(px(2.)).p(px(4.)).rounded_full().bg(p.surface_hover).children(
        Stage::ALL.into_iter().map(|stage| {
            let active = stage == current;
            let on_stage = on_stage.clone();

            div()
                .id(SharedString::from(format!("stage-{}", stage.label_key())))
                .h(px(32.))
                .h_flex()
                .items_center()
                .gap(px(6.))
                .pl(px(10.))
                .pr(px(14.))
                .rounded_full()
                .t_body()
                .cursor_pointer()
                .text_color(if active { p.primary } else { p.secondary })
                .when(active, |tab| tab.bg(p.surface).shadow(p.popover()))
                .when(!active, |tab| tab.hover(|tab| tab.text_color(p.primary)))
                .child(icon(stage.icon(), 20, if active { p.primary } else { p.secondary }))
                .child(t(stage.label_key()))
                .on_click(cx.listener(move |this, _, _, cx| on_stage(this, stage, cx)))
        }),
    )
}
