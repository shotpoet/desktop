//! 悬浮侧栏：收起时为 64 宽的图标栏，展开时为 240 宽的面板，另显示名称与项目列表；
//! 两种形态里图标在窗口中的位置相同，切换时面板加宽、名称淡入

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Page, Shell};
use crate::i18n::t;
use crate::pages::canvas_projects::CanvasProjects;
use crate::pages::projects::{self, Kind};
use crate::theme::{Palette, Typography};
use crate::ui::motion::{spring, tween};
use crate::ui::{icon, tooltip};
use crate::workspace::layout::{Layout, SIDEBAR_GAP, SIDEBAR_PANEL, SIDEBAR_RAIL};

/// 图标按钮的边长与相邻导航项的间隔
const CELL: f32 = 40.;
const STEP: f32 = 48.;
/// 按钮与面板边缘的距离
const INSET: f32 = 12.;
/// 标志到第一个导航项的距离
const NAV_TOP: f32 = 76.;
/// macOS 红绿灯占用的高度：收起的侧栏从它下方开始，展开时包住它
const LIGHTS: f32 = if cfg!(target_os = "macos") { 36. } else { 0. };

/// 导航项：名称、图标、选中时的图标与快捷键
struct Destination {
    id: &'static str,
    label: &'static str,
    glyph: &'static str,
    solid: &'static str,
    key: &'static str,
}

const DESTINATIONS: [Destination; 3] = [
    Destination { id: "all-projects", label: "desktop.nav.home", glyph: "nav-home", solid: "nav-home-solid", key: "1" },
    Destination { id: "canvas-projects", label: "nav.canvas", glyph: "nav-canvas", solid: "nav-canvas-solid", key: "2" },
    Destination { id: "sidebar-editing", label: "nav.editing", glyph: "agent-editing", solid: "nav-editing-solid", key: "3" },
];

/// 快捷键的写法：macOS 为 `⌘1`，其他平台为 `Ctrl 1`
pub(crate) fn shortcut(key: &str) -> String {
    if cfg!(target_os = "macos") { format!("⌘{key}") } else { format!("Ctrl {key}") }
}

/// 侧栏里的一行：左侧 40 的图标格，右侧内容随展开淡入；悬停底色铺满整行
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
        .then(|| child().absolute().top_0().bottom_0().left(px(left)).right_0().opacity(((expansion - 0.35) / 0.65).clamp(0., 1.)))
}

impl Shell {
    pub(super) fn sidebar(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let expansion = Layout::expansion(window, cx);
        let lights = if window.is_fullscreen() { 0. } else { LIGHTS };
        // 展开时面板上移包住红绿灯，内容随之下移同样的距离，图标在窗口中的位置不变
        let top = SIDEBAR_GAP + lights * (1. - expansion);
        let lead = lights * expansion;
        let width = SIDEBAR_RAIL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion;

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
            .shadow(p.floating(4.))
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
                    .child(self.mark(p, expansion, cx))
                    .child(div().h(px(NAV_TOP - INSET - CELL)).flex_none())
                    .child(self.navigation(p, expansion, window, cx))
                    .child(div().flex_1().min_h_0().v_flex().when(expansion > 0.02, |column| {
                        column.child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .w(px(SIDEBAR_PANEL - INSET * 2.))
                                .v_flex()
                                .opacity(((expansion - 0.35) / 0.65).clamp(0., 1.))
                                .child(self.project_list(p, cx)),
                        )
                    }))
                    .child(self.footer.clone()),
            )
    }

    /// 标志：点击回到首页
    fn mark(&self, p: Palette, expansion: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let (edge, shade) = if p.dark { (rgba(0xFFFFFF1A), 0x0000007A) } else { (rgba(0x0000000F), 0x0000001F) };

        rail_row("brand", expansion, CELL)
            .child(
                div()
                    .size(px(CELL))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(if p.dark { p.surface_pressed } else { p.inverse })
                    .border_1()
                    .border_color(edge)
                    .shadow(vec![BoxShadow {
                        color: rgba(shade).into(),
                        offset: point(px(0.), px(4.)),
                        blur_radius: px(10.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                    .child(icon("logo", 36, p.primary)),
            )
            .children(reveal(expansion, CELL + 12., || {
                div().flex().items_center().font_family(crate::theme::SERIF).text_size(px(18.)).text_color(p.primary).child("ShotPoet")
            }))
            .on_click(cx.listener(|this, _, _, cx| this.all_projects(cx)))
    }

    /// 当前页面对应的导航项，打开项目时没有选中项
    fn current(&self) -> Option<usize> {
        match self.page {
            Page::Projects => Some(0),
            Page::Canvases => Some(1),
            Page::Editing => Some(2),
            Page::Workspace => None,
        }
    }

    fn navigation(&self, p: Palette, expansion: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.current();
        // 选中底块滑到目标项；离开导航页时原地淡出
        let slot = current.unwrap_or(self.last_slot.get());
        self.last_slot.set(slot);
        let y = tween(window, "nav-slot", slot as f32 * STEP, 320, spring);
        let shown = tween(window, "nav-shown", if current.is_some() { 1. } else { 0. }, 160, crate::ui::motion::ease_out);
        let width = CELL + (SIDEBAR_PANEL - SIDEBAR_RAIL) * expansion;

        div()
            .relative()
            .flex_none()
            .h(px(STEP * DESTINATIONS.len() as f32))
            .child(
                div()
                    .absolute()
                    .top(px(y))
                    .left_0()
                    .h(px(CELL))
                    .w(px(width))
                    .rounded(px(10.))
                    .bg(p.accent.opacity(if p.dark { 0.16 } else { 0.1 }))
                    .opacity(shown),
            )
            .children(DESTINATIONS.iter().enumerate().map(|(index, item)| {
                let active = current == Some(index);
                let label = t(item.label);
                let color = if active { p.accent } else { p.secondary };

                div().absolute().top(px(index as f32 * STEP)).left_0().child(
                    rail_row(item.id, expansion, CELL)
                        .group(item.id)
                        .when(!active, |row| row.hover(|row| row.bg(p.alpha1)).active(|row| row.bg(p.alpha2)))
                        .child(div().size(px(CELL)).flex().items_center().justify_center().child(icon(
                            if active { item.solid } else { item.glyph },
                            22,
                            color,
                        )))
                        .children(reveal(expansion, CELL + 4., || {
                            div()
                                .h_flex()
                                .items_center()
                                .pr(px(12.))
                                .t_body()
                                .text_color(if active { p.primary } else { p.secondary })
                                .when(active, |row| row.font_weight(FontWeight::MEDIUM))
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
            1 => self.canvas_projects(cx),
            _ => self.editing_projects(window, cx),
        }
    }

    /// 项目与它的对话：按更新时间排列，当前项目下列出对话
    fn project_list(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (agents, sessions, session, project) = {
            let store = self.store.read(cx);

            (
                if store.agent_available() { store.projects.clone() } else { Vec::new() },
                store.sessions.clone(),
                store.session.as_ref().map(|session| session.key.clone()),
                store.project.clone(),
            )
        };
        let current = if matches!(self.page, Page::Workspace) { project } else { None };
        let canvases = Rc::new(
            self.canvases
                .read(cx)
                .projects()
                .iter()
                .map(|project| (project.key.clone(), project.slug.clone(), project.name.clone(), project.updated_at))
                .collect::<Vec<_>>(),
        );
        let order = projects::recent(&agents, self.canvases.read(cx).projects());

        let rows = order.into_iter().map(|(kind, index)| {
            if kind == Kind::Canvas {
                let (key, slug, name, _) = canvases[index].clone();

                return self
                    .line(format!("sidebar-canvas-{key}"), p, false)
                    .child(icon(kind.glyph(), 16, p.tertiary))
                    .child(div().flex_1().min_w_0().truncate().child(name))
                    .on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.canvases.update(cx, |page, cx| CanvasProjects::open(page, slug.clone(), cx))
                        }),
                    )
                    .into_any_element();
            }

            let project = &agents[index];
            let key = project.key.clone();
            let active = current.as_deref() == Some(project.key.as_str());
            let group = SharedString::from(format!("project-group-{key}"));
            let add = key.clone();
            let talks = active.then(|| sessions.iter().map(|item| self.session_line(item, session.as_deref(), p, cx)).collect::<Vec<_>>());

            div()
                .v_flex()
                .gap(px(2.))
                .child(
                    div()
                        .group(group.clone())
                        .relative()
                        .child(
                            self.line(format!("project-{key}"), p, active)
                                .child(icon(kind.glyph(), 16, if active { p.accent } else { p.tertiary }))
                                .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                                .on_click(cx.listener(move |this, _, _, cx| this.open_project(&key, cx))),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("project-add-{add}")))
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(6.))
                                .bg(p.panel())
                                .cursor_pointer()
                                .opacity(0.)
                                .group_hover(group, |button| button.opacity(1.))
                                .child(icon("plus", 16, p.secondary))
                                .tooltip(tooltip::text(t("agent.chat.newSession")))
                                .on_click(cx.listener(move |this, _, _, cx| this.new_session(&add, cx))),
                        ),
                )
                .children(talks.into_iter().flatten())
                .into_any_element()
        });
        let rows: Vec<AnyElement> = rows.collect();

        div()
            .flex_1()
            .min_h_0()
            .v_flex()
            .child(
                div()
                    .h(px(32.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .pl(px(12.))
                    .pr(px(4.))
                    .t_caption()
                    .text_color(p.tertiary)
                    .child(t("desktop.sidebar.projects"))
                    .child(
                        div()
                            .id("new-project")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|button| button.bg(p.alpha1))
                            .active(|button| button.bg(p.alpha2))
                            .child(icon("plus", 16, p.secondary))
                            .tooltip(tooltip::keyed(t("agent.projects.new"), shortcut("N")))
                            .on_click(cx.listener(|this, _, _, cx| this.create(None, cx))),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .v_flex()
                    .child(
                        div()
                            .id("sidebar-project-list")
                            .flex_1()
                            .min_h_0()
                            .track_scroll(&self.list_scroll)
                            .overflow_y_scroll()
                            .child(div().v_flex().gap(px(2.)).pb(px(24.)).children(rows)),
                    )
                    // 列表下沿渐隐，与底部的工具分开
                    .child(div().absolute().left_0().right_0().bottom_0().h(px(28.)).bg(linear_gradient(
                        0.,
                        linear_color_stop(p.panel(), 0.15),
                        linear_color_stop(Rgba { a: 0., ..p.panel() }, 1.),
                    )))
                    .vertical_scrollbar(&self.list_scroll),
            )
    }

    /// 列表里的一行：高 32，选中时为浅底与主文字色
    fn line(&self, id: String, p: Palette, active: bool) -> Stateful<Div> {
        div()
            .id(SharedString::from(id))
            .h(px(32.))
            .min_w_0()
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(16.))
            .px(px(12.))
            .rounded(px(8.))
            .t_small()
            .cursor_pointer()
            .text_color(if active { p.primary } else { p.secondary })
            .when(active, |row| row.bg(p.alpha1).font_weight(FontWeight::MEDIUM))
            .hover(|row| row.bg(p.alpha1).text_color(p.primary))
            .active(|row| row.bg(p.alpha2))
    }

    fn session_line(
        &self,
        session: &shotpoet_core::agent::Session,
        current: Option<&str>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = session.key.clone();
        let selected = current == Some(session.key.as_str());

        self.line(format!("session-{}", session.key), p, false)
            .pl(px(44.))
            .when(selected, |row| row.text_color(p.primary))
            .child(div().flex_1().min_w_0().truncate().child(if session.title.is_empty() {
                t("agent.chat.sessionTitle")
            } else {
                session.title.clone()
            }))
            .when(session.status != "idle", |row| row.child(div().size(px(6.)).flex_none().rounded_full().bg(p.accent)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let key = key.clone();
                this.store.update(cx, |store, cx| {
                    store.start.navigation += 1;
                    store.select_session(&key, cx);
                });
            }))
            .into_any_element()
    }
}
