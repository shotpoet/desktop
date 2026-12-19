//! 登录后的框架：左侧为导航侧栏，右侧为项目列表（新建项目起始页）或项目的工作台

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{TRAFFIC_LIGHTS, account_name, compact_credits, icon};
use crate::workspace::WorkspaceView;

/// 侧栏宽度：`w-62`
const SIDEBAR_WIDTH: f32 = 248.;

/// 渲染侧栏时用到的存储快照，避免渲染期间一直借用上下文
struct Snapshot {
    projects: Vec<shotpoet_core::agent::Project>,
    sessions: Vec<shotpoet_core::agent::Session>,
    session: Option<shotpoet_core::agent::Session>,
    account: shotpoet_core::api::Account,
    project: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// 项目列表与「新建项目」起始页
    Projects,
    Workspace,
}

pub struct Shell {
    store: Entity<AppStore>,
    workspace: Entity<WorkspaceView>,
    page: Page,
    collapsed: bool,
    sign_out: Box<dyn Fn(&mut App)>,
}

impl Shell {
    pub fn new(store: Entity<AppStore>, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.new(|cx| WorkspaceView::new(store.clone(), window, cx));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self { store, workspace, page: Page::Projects, collapsed: false, sign_out: Box::new(sign_out) }
    }

    pub fn store(&self) -> &Entity<AppStore> {
        &self.store
    }

    fn open_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.page = Page::Workspace;
        self.store.update(cx, |store, cx| store.select_project(key, cx));
        cx.notify();
    }

    fn new_project(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Projects;
        cx.notify();
    }

    fn create_project(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Workspace;
        self.store.update(cx, |store, cx| store.create_project(cx));
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        cx.notify();
    }

    fn sidebar(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let store = {
            let source = self.store.read(cx);

            Snapshot {
                projects: source.projects.clone(),
                sessions: source.sessions.clone(),
                session: source.session.clone(),
                account: source.account.clone(),
                project: source.project.clone(),
            }
        };
        let current = if self.page == Page::Workspace { store.project.clone() } else { None };
        let row = |id: &'static str| div().id(id).h(px(32.)).min_w_0().h_flex().items_center().gap(px(8.)).px(px(8.)).rounded(px(8.)).t_body().cursor_pointer();

        let projects = store.projects.iter().map(|project| {
            let key = project.key.clone();
            let active = current.as_deref() == Some(project.key.as_str());
            let sessions = active.then(|| {
                store
                    .sessions
                    .iter()
                    .map(|session| {
                        let session_key = session.key.clone();
                        let selected = store.session.as_ref().is_some_and(|item| item.key == session.key);

                        div()
                            .id(SharedString::from(format!("session-{}", session.key)))
                            .h(px(32.))
                            .min_w_0()
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .pr(px(8.))
                            .pl(px(32.))
                            .rounded(px(8.))
                            .t_body()
                            .cursor_pointer()
                            .text_color(if selected { p.primary } else { p.secondary })
                            .when(selected, |item| item.bg(p.alpha1))
                            .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                            .child(div().flex_1().min_w_0().truncate().child(if session.title.is_empty() { t("agent.chat.sessionTitle") } else { session.title.clone() }))
                            .when(session.status != "idle", |item| item.child(div().size(px(6.)).flex_none().rounded_full().bg(p.accent)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let key = session_key.clone();
                                this.store.update(cx, |store, cx| store.select_session(&key, cx));
                            }))
                    })
                    .collect::<Vec<_>>()
            });

            div()
                .v_flex()
                .gap(px(2.))
                .child(
                    row_for(&key)
                        .text_color(if active { p.primary } else { p.secondary })
                        .when(active, |item| item.font_weight(FontWeight::MEDIUM))
                        .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                        .child(icon("agent-storyboard", 16, if active { p.primary } else { p.secondary }))
                        .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_project(&key, cx))),
                )
                .children(sessions.into_iter().flatten())
        }).collect::<Vec<_>>();
        let _ = row;

        let account = store.account.clone();
        let name = account_name(&account.name, &account.email);
        let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
        let new_active = self.page == Page::Projects;

        div()
            .v_flex()
            .h_full()
            .w(px(if self.collapsed { 0. } else { SIDEBAR_WIDTH }))
            .flex_none()
            .overflow_hidden()
            .bg(p.surface_hover.opacity(0.6))
            .child(
                div()
                    .v_flex()
                    .h_full()
                    .w(px(SIDEBAR_WIDTH))
                    .flex_none()
                    .child(
                        div()
                            .h(px(52.))
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .px(px(12.))
                            .window_control_area(WindowControlArea::Drag)
                            .child(div().w(px(TRAFFIC_LIGHTS)).flex_none())
                            .child(self.sidebar_toggle(p, cx)),
                    )
                    .child(
                        div()
                            .id("sidebar-nav")
                            .v_flex()
                            .flex_1()
                            .min_h_0()
                            .gap(px(2.))
                            .px(px(8.))
                            .pb(px(8.))
                            .overflow_y_scroll()
                            .child(
                                div()
                                    .id("new-project")
                                    .h(px(32.))
                                    .h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(8.))
                                    .rounded(px(8.))
                                    .t_body()
                                    .cursor_pointer()
                                    .text_color(if new_active { p.primary } else { p.secondary })
                                    .when(new_active, |item| item.bg(p.alpha1))
                                    .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                                    .child(icon("edit", 16, if new_active { p.primary } else { p.secondary }))
                                    .child(div().truncate().child(t("agent.projects.new")))
                                    .on_click(cx.listener(|this, _, _, cx| this.new_project(cx))),
                            )
                            .child(div().mt(px(16.)).mb(px(4.)).px(px(8.)).t_caption().text_color(p.tertiary).child(t("desktop.sidebar.projects")))
                            .children(projects),
                    )
                    .child(
                        div()
                            .h_flex()
                            .flex_none()
                            .items_center()
                            .gap(px(4.))
                            .p(px(8.))
                            .border_t_1()
                            .border_color(p.alpha1)
                            .child(
                                div()
                                    .id("account")
                                    .flex_1()
                                    .min_w_0()
                                    .h(px(44.))
                                    .h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(8.))
                                    .rounded(px(8.))
                                    .cursor_pointer()
                                    .hover(|item| item.bg(p.alpha1))
                                    .child(div().size(px(28.)).flex_none().rounded_full().bg(p.tertiary).flex().items_center().justify_center().t_body().text_color(p.surface).child(initial))
                                    .child(div().flex_1().min_w_0().truncate().t_body().text_color(p.primary).child(name))
                                    .on_click(cx.listener(|this, _, _, cx| (this.sign_out)(cx))),
                            )
                            .child(
                                div()
                                    .id("credits")
                                    .h(px(32.))
                                    .flex_none()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .px(px(8.))
                                    .rounded_full()
                                    .t_caption_strong()
                                    .text_color(p.secondary)
                                    .cursor_pointer()
                                    .hover(|item| item.bg(p.alpha1))
                                    .child(icon("credit-solid", 16, p.accent))
                                    .child(compact_credits(account.credits)),
                            ),
                    ),
            )
    }

    fn sidebar_toggle(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("sidebar-toggle")
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .text_color(p.secondary)
            .cursor_pointer()
            .hover(|item| item.bg(p.alpha1).text_color(p.primary))
            .child(icon(if self.collapsed { "panel-expand" } else { "panel-collapse" }, 20, p.secondary))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
    }

    /// 起始页：新建项目
    fn projects_page(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .v_flex()
            .size_full()
            .child(
                div()
                    .h(px(52.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(12.))
                    .window_control_area(WindowControlArea::Drag)
                    .when(self.collapsed, |header| header.child(div().w(px(TRAFFIC_LIGHTS)).flex_none()).child(self.sidebar_toggle(p, cx))),
            )
            .child(
                div().flex_1().flex().items_center().justify_center().child(
                    div()
                        .id("create-project")
                        .h(px(40.))
                        .px(px(24.))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(p.primary)
                        .text_color(p.inverse)
                        .t_body_strong()
                        .cursor_pointer()
                        .hover(|item| item.opacity(0.88))
                        .child(t("agent.projects.new"))
                        .on_click(cx.listener(|this, _, _, cx| this.create_project(cx))),
                ),
            )
    }
}

fn row_for(key: &str) -> Stateful<Div> {
    div().id(SharedString::from(format!("project-{key}"))).h(px(32.)).min_w_0().h_flex().items_center().gap(px(8.)).px(px(8.)).rounded(px(8.)).t_body().cursor_pointer()
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();

        div()
            .h_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.primary)
            .child(self.sidebar(p, cx))
            .child(div().relative().flex_1().min_w_0().h_full().child(match self.page {
                Page::Projects => self.projects_page(p, cx).into_any_element(),
                Page::Workspace => self.workspace.clone().into_any_element(),
            }))
    }
}
