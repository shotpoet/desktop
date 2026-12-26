//! 登录后的导航与项目页面，原生画布占满窗口，关闭时回到原页面

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::canvas::{Canvas, CloseCanvas};
use crate::i18n::t;
use crate::pages::StartPage;
use crate::pages::canvas_projects::CanvasProjects;
use crate::store::{AppStore, OpenCanvas};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::workspace::chrome::{sidebar_toggle, traffic_lights};
use crate::workspace::layout::{Layout, SIDEBAR_WIDTH, sidebar_duration, spring};
use crate::workspace::{WorkspaceView, chrome};

/// 渲染侧栏时用到的存储快照，避免渲染期间一直借用上下文
struct Snapshot {
    projects: Vec<shotpoet_core::agent::Project>,
    sessions: Vec<shotpoet_core::agent::Session>,
    session: Option<shotpoet_core::agent::Session>,
    project: Option<String>,
}

enum Page {
    /// 项目列表与「新建项目」起始页
    Projects,
    Workspace,
    Canvases(Entity<CanvasProjects>),
}

pub struct Shell {
    store: Entity<AppStore>,
    workspace: Entity<WorkspaceView>,
    start: Entity<StartPage>,
    footer: Entity<crate::account::Footer>,
    page: Page,
    canvas: Option<Entity<Canvas>>,
}

impl Shell {
    pub fn new(store: Entity<AppStore>, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.new(|cx| WorkspaceView::new(store.clone(), window, cx));
        let start = cx.new(|cx| StartPage::new(store.clone(), window, cx));
        let shell = cx.entity().downgrade();

        cx.set_global(crate::pages::nav::Nav {
            projects: std::rc::Rc::new({
                let shell = shell.clone();
                move |cx| {
                    let _ = shell.update(cx, |this, cx| this.new_project(cx));
                }
            }),
            project: std::rc::Rc::new({
                let shell = shell.clone();
                move |key, cx| {
                    let _ = shell.update(cx, |this, cx| this.open_project(key, cx));
                }
            }),
        });

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&store, window, |this, _, target: &OpenCanvas, window, cx| {
            this.open_canvas(target, window, cx);
        })
        .detach();
        let collapsed = Layout::get(cx).sidebar_collapsed;
        crate::ui::toast::set_inset(cx, if collapsed { 0. } else { SIDEBAR_WIDTH });
        store.update(cx, |store, cx| store.load_start(cx));
        start.update(cx, |start, _| {
            start.set_opener(Box::new(move |key, cx| {
                let _ = shell.update(cx, |this, cx| this.open_project(key, cx));
            }))
        });

        let sign_out: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(sign_out);
        let footer = cx.new(|cx| crate::account::Footer::new(store.clone(), sign_out, cx));

        Self { store, workspace, start, footer, page: Page::Projects, canvas: None }
    }

    pub fn canvas_busy(&self, cx: &App) -> bool {
        self.canvas.is_some() || matches!(&self.page, Page::Canvases(page) if page.read(cx).saving())
    }

    fn canvas_projects(&mut self, cx: &mut Context<Self>) {
        if let Page::Canvases(page) = &self.page {
            page.update(cx, |page, cx| page.reload(cx));
            return;
        }

        self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
        self.store.update(cx, |store, cx| store.clear_project(cx));
        self.page = Page::Canvases(cx.new(|cx| CanvasProjects::new(self.store.clone(), cx)));
        cx.notify();
    }

    fn open_canvas(&mut self, target: &OpenCanvas, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_some() {
            return;
        }

        let canvas = cx.new(|cx| Canvas::new(self.store.clone(), target, window, cx));
        cx.subscribe(&canvas, |this, _, event: &CloseCanvas, cx| {
            this.canvas = None;
            this.footer.update(cx, |footer, cx| footer.set_dialog_only(false, cx));
            let collapsed = Layout::get(cx).sidebar_collapsed;
            crate::ui::toast::set_inset(cx, if collapsed { 0. } else { SIDEBAR_WIDTH });
            if let Some(key) = &event.0 {
                this.open_project(key, cx);
            } else if let Page::Canvases(page) = &this.page {
                page.update(cx, |page, cx| page.reload(cx));
            }
            cx.notify();
        })
        .detach();

        self.canvas = Some(canvas);
        self.footer.update(cx, |footer, cx| footer.set_dialog_only(true, cx));
        crate::ui::toast::set_inset(cx, 0.);
        cx.notify();
    }

    pub fn open_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.page = Page::Workspace;
        self.footer.update(cx, |footer, cx| footer.set_in_project(true, cx));
        self.workspace.update(cx, |workspace, cx| workspace.set_stage(crate::stages::Stage::Script, cx));
        self.store.update(cx, |store, cx| store.select_project(key, cx));
        cx.notify();
    }

    /// 进入「新建项目」起始页，并重新读取项目列表
    fn new_project(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Projects;
        self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
        self.store.update(cx, |store, cx| {
            store.clear_project(cx);
            store.reload_projects(cx);
        });
        cx.notify();
    }

    fn new_session(&mut self, key: &str, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        let key = key.to_owned();
        let target = key.clone();

        self.store.update(cx, |store, cx| {
            store.new_session_in(
                &key,
                move |cx| {
                    let _ = shell.update(cx, |this, cx| {
                        this.page = Page::Workspace;
                        cx.notify();
                    });
                },
                cx,
            )
        });
        let _ = target;
    }

    fn sidebar(&self, p: Palette, layout: &Layout, cx: &mut Context<Self>) -> impl IntoElement {
        let store = {
            let source = self.store.read(cx);

            Snapshot {
                projects: source.projects.clone(),
                sessions: source.sessions.clone(),
                session: source.session.clone(),
                project: source.project.clone(),
            }
        };
        let current = if matches!(self.page, Page::Workspace) { store.project.clone() } else { None };
        let new_active = matches!(self.page, Page::Projects);
        let canvas_active = matches!(self.page, Page::Canvases(_));

        let projects = store
            .projects
            .iter()
            .map(|project| {
                let key = project.key.clone();
                let active = current.as_deref() == Some(project.key.as_str());
                let group = SharedString::from(format!("project-group-{}", project.key));
                let add_key = project.key.clone();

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
                                .child(div().flex_1().min_w_0().truncate().child(if session.title.is_empty() {
                                    t("agent.chat.sessionTitle")
                                } else {
                                    session.title.clone()
                                }))
                                .when(session.status != "idle", |item| {
                                    item.child(div().size(px(6.)).flex_none().rounded_full().bg(p.accent))
                                })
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
                        div()
                            .group(group.clone())
                            .relative()
                            .child(
                                div()
                                    .id(SharedString::from(format!("project-{key}")))
                                    .h(px(32.))
                                    .min_w_0()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .px(px(8.))
                                    .rounded(px(8.))
                                    .t_body()
                                    .cursor_pointer()
                                    .group_hover(group.clone(), |row| row.pr(px(36.)))
                                    .text_color(if active { p.primary } else { p.secondary })
                                    .when(active, |row| row.font_weight(FontWeight::MEDIUM))
                                    .when(!active, |row| row.group_hover(group.clone(), |row| row.bg(p.alpha1).text_color(p.primary)))
                                    .child(icon("agent-storyboard", 16, if active { p.primary } else { p.secondary }))
                                    .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                                    .on_click(cx.listener({
                                        let key = key.clone();
                                        move |this, _, _, cx| this.open_project(&key, cx)
                                    })),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("project-add-{key}")))
                                    .absolute()
                                    .top(px(4.))
                                    .right(px(4.))
                                    .size(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .cursor_pointer()
                                    .opacity(0.)
                                    .group_hover(group, |button| button.opacity(1.))
                                    .hover(|button| button.bg(p.alpha1))
                                    .child(icon("plus", 16, p.secondary))
                                    .tooltip(crate::ui::tooltip::text(t("agent.chat.newSession")))
                                    .on_click(cx.listener(move |this, _, _, cx| this.new_session(&add_key, cx))),
                            ),
                    )
                    .children(sessions.into_iter().flatten())
            })
            .collect::<Vec<_>>();

        let target = if layout.sidebar_collapsed { 0. } else { SIDEBAR_WIDTH };
        let from = if layout.sidebar_collapsed { SIDEBAR_WIDTH } else { 0. };

        let frame = div().id("sidebar").v_flex().h_full().flex_none().overflow_hidden().bg(p.surface_hover.opacity(0.6));
        let content = div()
            .v_flex()
            .h_full()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .child(
                div()
                    .h(px(chrome::TITLE_BAR))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(12.))
                    .window_control_area(WindowControlArea::Drag)
                    .child(traffic_lights())
                    .child(sidebar_toggle(p, false)),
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
                    .child(
                        div()
                            .id("canvas-projects")
                            .h(px(32.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .t_body()
                            .cursor_pointer()
                            .text_color(if canvas_active { p.primary } else { p.secondary })
                            .when(canvas_active, |item| item.bg(p.alpha1))
                            .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                            .child(icon(
                                if canvas_active { "nav-canvas-solid" } else { "nav-canvas" },
                                16,
                                if canvas_active { p.primary } else { p.secondary },
                            ))
                            .child(div().truncate().child(t("nav.canvas")))
                            .on_click(cx.listener(|this, _, _, cx| this.canvas_projects(cx))),
                    )
                    .child(div().mt(px(16.)).mb(px(4.)).px(px(8.)).t_caption().text_color(p.tertiary).child(t("desktop.sidebar.projects")))
                    .children(projects),
            )
            // 新版本提示的挂载位置：账户区域在这里插入更新提示
            .child(self.footer.clone());

        if layout.toggles == 0 {
            frame.w(px(target)).child(content).into_any_element()
        } else {
            frame
                .child(content)
                .with_animation(
                    SharedString::from(format!("sidebar-{}", layout.toggles)),
                    Animation::new(sidebar_duration()).with_easing(spring),
                    move |el, delta| el.w(px((from + (target - from) * delta).max(0.))),
                )
                .into_any_element()
        }
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let layout = Layout::get(cx);

        div()
            .id("shell")
            .h_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.primary)
            .font_family(crate::theme::FONT)
            .map(|shell| {
                if let Some(canvas) = &self.canvas {
                    return shell.child(canvas.clone()).child(self.footer.clone());
                }
                shell.child(self.sidebar(p, &layout, cx)).child(div().relative().flex_1().min_w_0().h_full().child(match &self.page {
                    Page::Projects => self.start.clone().into_any_element(),
                    Page::Workspace => self.workspace.clone().into_any_element(),
                    Page::Canvases(page) => page.clone().into_any_element(),
                }))
            })
            .child(crate::ui::overlays(cx))
    }
}
