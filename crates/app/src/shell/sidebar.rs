//! 悬浮侧栏：收起时为 60 宽的图标栏，展开时为 200 宽的面板，另显示名称；规格见 `DESIGN.md` 的「侧栏」。
//! 两种形态里图标在窗口中的位置相同，切换时面板加宽、名称淡入

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Page, Shell};
use crate::i18n::t;
use crate::theme::{Palette, Typography};
use crate::ui::motion::{cubic_out, element_tween, tween};
use crate::ui::tooltip;
use crate::ui::wash::Wash as _;
use crate::workspace::layout::{Layout, SIDEBAR_GAP, SIDEBAR_PANEL, SIDEBAR_RAIL};

/// 图标按钮的边长与相邻导航项的间隔
const CELL: f32 = 36.;
const STEP: f32 = 44.;
/// 按钮与面板边缘的距离
const INSET: f32 = 12.;
/// 面板上沿到第一个导航项的距离
const NAV_TOP: f32 = 74.;
/// macOS 窗口控制按钮占用的高度：收起的侧栏从按钮下方开始，展开时包住按钮
const LIGHTS: f32 = if cfg!(target_os = "macos") { 28. } else { 0. };

/// 导航项：名称、图标、选中时的图标与快捷键
struct Destination {
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    solid: &'static str,
    key: &'static str,
}

const DESTINATIONS: [Destination; 5] = [
    Destination { id: "nav-home", label: "desktop.nav.home", glyph: "nav-home", solid: "nav-home-solid", key: "1" },
    Destination { id: "nav-projects", label: "desktop.nav.projects", glyph: "nav-projects", solid: "nav-projects-solid", key: "2" },
    Destination { id: "nav-editing", label: "nav.editing", glyph: "nav-editing", solid: "nav-editing-solid", key: "3" },
    Destination { id: "nav-assets", label: "desktop.nav.assets", glyph: "nav-assets", solid: "nav-assets-solid", key: "4" },
    Destination { id: "nav-recycle", label: "desktop.nav.recycle", glyph: "nav-recycle", solid: "nav-recycle-solid", key: "5" },
];

/// 快捷键的写法：macOS 为 `⌘1`，其他平台为 `Ctrl 1`
pub(crate) fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘{key}") } else { format!("Ctrl {key}") }
}

/// 图标格：边长 36，图标收起时为 `size`，展开时为 20
pub(crate) fn rail_icon(name: &str, size: f32, expansion: f32, color: Rgba) -> Div {
    div().size(px(CELL)).flex_none().flex().items_center().justify_center().child(
        svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size + (20. - size) * expansion)).flex_none().text_color(color),
    )
}

/// 侧栏里的一行：左侧 36 的图标格，右侧内容随展开淡入；悬停底色铺满整行
pub(crate) fn rail_row(id: impl Into<ElementId>, expansion: f32, height: f32) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h(px(height))
        .w(px(CELL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion))
        .flex_none()
        .rounded(px(10.))
        .cursor_pointer()
}

/// 展开时显示的部分：收起时不占位，也不响应指针
pub(crate) fn reveal(expansion: f32, left: f32, child: impl FnOnce() -> Div) -> Option<Div> {
    (expansion > 0.02)
        .then(|| child().absolute().top_0().bottom_0().left(px(left)).right_0().opacity(((expansion - 0.45) / 0.55).clamp(0., 1.)))
}

impl Shell {
    pub(super) fn sidebar(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expansion = Layout::expansion(window, cx);
        let lights = if window.is_fullscreen() { 0. } else { LIGHTS };
        let width = SIDEBAR_RAIL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion;
        // 面板上沿随展开上移，内容下移同样的距离，图标在窗口中的位置不变
        let (top, lead) = (SIDEBAR_GAP + lights * (1. - expansion), lights * expansion);

        div()
            .id("sidebar")
            .absolute()
            .left(px(SIDEBAR_GAP))
            .top(px(top))
            .bottom(px(SIDEBAR_GAP))
            .w(px(width))
            .rounded(px(16.))
            .bg(p.panel())
            .border_1()
            .border_color(p.panel_border())
            .shadow(p.rail())
            .occlude()
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .size_full()
                    .overflow_hidden()
                    .v_flex()
                    .px(px(INSET - 1.))
                    .pt(px(INSET - 1. + lead))
                    .pb(px(INSET - 1.))
                    .child(self.mark(p, expansion, window, cx))
                    .child(div().h(px(NAV_TOP - INSET - CELL)).flex_none())
                    .child(self.navigation(p, expansion, window, cx))
                    .child(div().flex_1().min_h_0())
                    .child(self.footer.clone()),
            )
    }

    /// 标志：收起时悬停换成展开图标，点击展开侧栏；展开时点击回到首页，右侧为字标与收起按钮
    fn mark(&self, p: Palette, expansion: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (edge, shade) = if p.dark { (rgba(0xFFFFFF1A), 0x0000007A) } else { (rgba(0x0000000A), 0x00000014) };
        let expanded = Layout::get(cx).sidebar_expanded;
        let hovered = window.use_keyed_state("brand-hover", cx, |_, _| false);
        let over = *hovered.read(cx) && !expanded;
        let swap = element_tween(window, cx, "brand-swap", if over { 1. } else { 0. }, 220, cubic_out);
        let layer = |name: &'static str, size: f32, opacity: f32| {
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .opacity(opacity)
                .child(svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size)).flex_none().text_color(p.primary))
        };

        div()
            .relative()
            .h(px(CELL))
            .w(px(CELL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion))
            .flex_none()
            .child(
                div()
                    .id("brand")
                    .relative()
                    .size(px(CELL))
                    .rounded(px(9.))
                    .bg(if p.dark { p.surface_pressed } else { p.inverse })
                    .border_1()
                    .border_color(edge)
                    .shadow(vec![BoxShadow {
                        color: rgba(shade).into(),
                        offset: point(px(0.), px(5.)),
                        blur_radius: px(23.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .cursor_pointer()
                    .child(layer("logo", 34., 1. - swap))
                    .child(layer("panel-expand", 20., swap))
                    .when(!expanded, |mark| mark.tooltip(tooltip::keyed(t("desktop.sidebar.show"), TOGGLE)))
                    .on_hover(move |over, _, cx| {
                        hovered.update(cx, |state, cx| {
                            *state = *over;
                            cx.notify();
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| if expanded { this.all_projects(cx) } else { Layout::toggle_sidebar(cx) })),
            )
            .children(reveal(expansion, CELL + 8., || {
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(svg().path("icons/wordmark.svg").w(px(72.)).h(px(16.)).flex_none().text_color(p.primary))
                    .child(
                        div()
                            .id("sidebar-toggle")
                            .size(px(32.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .cursor_pointer()
                            .wash_press(p.surface_hover, p.surface_pressed)
                            .child(crate::ui::icon("panel-collapse", 20, p.secondary))
                            .tooltip(tooltip::keyed(t("desktop.sidebar.hide"), TOGGLE))
                            .on_click(|_, _, cx| Layout::toggle_sidebar(cx)),
                    )
            }))
    }

    /// 当前页面对应的导航项，打开项目时没有选中项
    fn current(&self) -> Option<usize> {
        match self.page {
            Page::Home => Some(0),
            Page::Projects => Some(1),
            Page::Editing => Some(2),
            Page::Assets => Some(3),
            Page::Recycle => Some(4),
            Page::Workspace => None,
        }
    }

    fn navigation(&self, p: Palette, expansion: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        // 选中底块滑到目标项；离开导航页时原地淡出
        let slot = current.unwrap_or(self.last_slot.get());
        self.last_slot.set(slot);
        let y = tween(window, "nav-slot", slot as f32 * STEP, 320, cubic_out);
        let shown = tween(window, "nav-shown", if current.is_some() { 1. } else { 0. }, 220, crate::ui::motion::ease_out);
        let width = CELL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion;

        div()
            .relative()
            .flex_none()
            .h(px(STEP * DESTINATIONS.len() as f32))
            .child(div().absolute().top(px(y)).left_0().h(px(CELL)).w(px(width)).rounded(px(10.)).bg(p.chosen()).opacity(shown))
            .children(DESTINATIONS.iter().enumerate().map(|(index, item)| {
                let active = current == Some(index);
                let label = t(item.label);
                let color = if active { p.primary } else { p.secondary };

                div().absolute().top(px(index as f32 * STEP)).left_0().child(
                    rail_row(item.id, expansion, CELL)
                        .group(item.id)
                        .when(!active, |row| row.wash_press(p.alpha1, p.alpha2))
                        .child(rail_icon(if active { item.solid } else { item.glyph }, 22., expansion, color))
                        .children(reveal(expansion, CELL, || {
                            div()
                                .h_flex()
                                .items_center()
                                .pr(px(12.))
                                .text_size(px(14.))
                                .line_height(px(22.))
                                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                .text_color(color)
                                .child(div().flex_1().min_w_0().truncate().child(label.clone()))
                                .child(
                                    div()
                                        .opacity(0.)
                                        .group_hover(item.id, |hint| hint.opacity(1.))
                                        .t_caption()
                                        .text_color(p.tertiary)
                                        .child(shortcut(item.key)),
                                )
                        }))
                        .when(expansion < 0.5, |row| row.tooltip(tooltip::keyed(label, shortcut(item.key))))
                        .on_click(cx.listener(move |this, _, window, cx| this.visit(index, window, cx))),
                )
            }))
    }

    /// 打开第 `index` 个导航页
    pub(super) fn visit(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match index {
            0 => self.all_projects(cx),
            1 => self.my_projects(cx),
            2 => self.editing_projects(window, cx),
            3 => self.asset_library(window, cx),
            _ => self.recycle_bin(cx),
        }
    }
}

/// 展开与收起侧栏的快捷键
const TOGGLE: &str = if cfg!(target_os = "macos") { "⌃⌘S" } else { "" };
