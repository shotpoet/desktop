//! 登录后的导航与项目页面，原生画布占满窗口，关闭时回到原页面

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::canvas::{Canvas, CloseCanvas};
use crate::i18n::t;
use crate::pages::canvas_projects::CanvasProjects;
use crate::pages::{
    StartPage, nav,
    projects::{self, Kind},
};
use crate::store::{AppStore, OpenCanvas};
use crate::studio::ProjectBrowser;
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
    Canvases,
    Editing,
}

pub struct Shell {
    store: Entity<AppStore>,
    workspace: Entity<WorkspaceView>,
    start: Entity<StartPage>,
    footer: Entity<crate::account::Footer>,
    page: Page,
    canvases: Entity<CanvasProjects>,
    editing: Entity<ProjectBrowser>,
    choosing: Option<Kind>,
    chooser_focus: FocusHandle,
    canvas: Option<Entity<Canvas>>,
}

impl Shell {
    pub fn new(store: Entity<AppStore>, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.new(|cx| WorkspaceView::new(store.clone(), window, cx));
        let canvases = cx.new(|cx| CanvasProjects::new(store.clone(), cx));
        let editing = cx.new(|cx| ProjectBrowser::new(store.clone(), window, cx));
        cx.observe(&canvases, |_, _, cx| cx.notify()).detach();
        let start = cx.new(|cx| StartPage::new(store.clone(), canvases.clone(), window, cx));
        let shell = cx.entity().downgrade();

        cx.set_global(nav::Nav {
            create: std::rc::Rc::new({
                let shell = shell.clone();
                move |kind, cx| {
                    let _ = shell.update(cx, |this, cx| this.create(kind, cx));
                }
            }),
            projects: std::rc::Rc::new({
                let shell = shell.clone();
                move |cx| {
                    let _ = shell.update(cx, |this, cx| this.all_projects(cx));
                }
            }),
            project: std::rc::Rc::new({
                let shell = shell.clone();
                move |key, cx| {
                    let _ = shell.update(cx, |this, cx| this.open_project(key, cx));
                }
            }),
        });

        cx.observe(&store, |this, store, cx| {
            if !store.read(cx).agent_available() && matches!(this.page, Page::Workspace) {
                this.page = Page::Projects;
                this.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&store, window, |this, _, target: &OpenCanvas, window, cx| {
            this.open_canvas(target, window, cx);
        })
        .detach();
        let collapsed = Layout::get(cx).sidebar_collapsed;
        crate::ui::toast::set_inset(cx, if collapsed { 0. } else { SIDEBAR_WIDTH });
        store.update(cx, |store, cx| store.load_start(cx));
        let sign_out: std::rc::Rc<dyn Fn(&mut App)> = std::rc::Rc::new(sign_out);
        let footer = cx.new(|cx| crate::account::Footer::new(store.clone(), sign_out.clone(), cx));
        let switch_account = sign_out.clone();
        cx.subscribe(&store, move |this, source, request: &crate::account::SwitchAccount, cx| {
            let state = source.read(cx);
            if !state.client.has_session() || state.client.workspace_gone() {
                return;
            }
            let error = if state.agent_sending() {
                Some(t("agentExit.sending"))
            } else if this.canvas_busy(cx) || state.workspace_busy() {
                Some(t("team.busy"))
            } else {
                this.name_draft_warning(cx)
            };
            if request.confirmed && error.is_none() {
                switch_account(cx);
            } else {
                request.respond(error, cx);
            }
        })
        .detach();
        cx.subscribe(&store, |this, source, request: &crate::account::LeaveTeam, cx| {
            let state = source.read(cx);
            if !state.client.has_session() || state.client.workspace_gone() {
                return;
            }
            if state.agent_sending() {
                crate::ui::toast::error(cx, t("agentExit.sending"));
            } else if this.canvases.read(cx).saving() || state.acct.changing_team || state.acct.removing_devices {
                crate::ui::toast::error(cx, t("team.busy"));
            } else if let Some(warning) = this.name_draft_warning(cx) {
                crate::ui::toast::error(cx, warning);
            } else {
                this.footer.update(cx, |footer, cx| footer.leave_team(request, cx));
            }
        })
        .detach();
        cx.subscribe(&store, move |this, source, _: &crate::account::RemoveDevices, cx| {
            let state = source.read(cx);
            if state.acct.removing_devices || state.client.workspace_gone() {
                return;
            }
            if state.agent_sending() {
                crate::ui::toast::error(cx, t("agentExit.sending"));
                return;
            }
            if state.acct.changing_team || state.start.creating || this.canvases.read(cx).saving() {
                crate::ui::toast::error(cx, t("team.busy"));
                return;
            }
            this.footer.update(cx, crate::account::Footer::dismiss_dialog);
            let sign_out = sign_out.clone();
            if let Some(canvas) = &this.canvas {
                canvas.update(cx, |canvas, cx| canvas.remove_devices(sign_out, cx));
            } else {
                source.update(cx, |store, cx| store.remove_all_devices(move |cx| sign_out(cx), cx));
            }
        })
        .detach();

        Self {
            store,
            workspace,
            start,
            footer,
            page: Page::Projects,
            canvas: None,
            canvases,
            editing,
            choosing: None,
            chooser_focus: cx.focus_handle(),
        }
    }

    pub fn canvas_busy(&self, cx: &App) -> bool {
        self.canvas.is_some() || self.canvases.read(cx).saving()
    }

    fn name_draft_warning(&self, cx: &App) -> Option<String> {
        self.canvases
            .read(cx)
            .name_draft_project(cx)
            .map(|name| crate::i18n::t_with("account.team.join.nameDraft", &[("project", name.to_owned())]))
    }

    pub(crate) fn close_targets(&self) -> (Entity<AppStore>, Option<Entity<Canvas>>) {
        (self.store.clone(), self.canvas.clone())
    }

    fn create(&mut self, kind: Option<Kind>, cx: &mut Context<Self>) {
        let start = &self.store.read(cx).start;
        if self.store.read(cx).acct.removing_devices
            || self.canvas_busy(cx)
            || start.creating
            || start.sending
            || (kind == Some(Kind::Agent) && !self.store.read(cx).agent_available())
        {
            return;
        }
        self.choosing = None;
        if let Some(kind) = kind
            && self.start.read(cx).filter.is_some_and(|selected| selected != kind)
        {
            self.start.update(cx, |start, cx| {
                start.filter = None;
                cx.notify();
            });
        }
        match kind {
            None => self.choosing = Some(Kind::Canvas),
            Some(Kind::Canvas) => self.canvases.update(cx, CanvasProjects::create),
            Some(Kind::Agent) => self.store.update(cx, |store, cx| store.create_blank_project(nav::go_project, cx)),
        }
        cx.notify();
    }

    fn chooser(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let selected = self.choosing?;
        if !self.chooser_focus.is_focused(window) {
            self.chooser_focus.focus(window, cx);
        }
        let p = cx.theme();
        let panel = div()
            .id("project-chooser")
            .track_focus(&self.chooser_focus)
            .w(px(416.))
            .v_flex()
            .p(px(24.))
            .gap(px(20.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.dialog())
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => this.choosing = None,
                    "left" | "right" | "tab" => this.choosing = Some(if selected == Kind::Canvas { Kind::Agent } else { Kind::Canvas }),
                    "space" | "enter" => this.create(Some(selected), cx),
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div().h_flex().items_center().justify_between().child(div().t_title().child(t("agent.projects.new"))).child(
                    div()
                        .id("cancel-creation")
                        .cursor_pointer()
                        .rounded_full()
                        .p(px(5.))
                        .hover(|el| el.bg(p.surface_hover))
                        .child(icon("close", 16, p.secondary))
                        .tooltip(crate::ui::tooltip::text(t("common.close")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.choosing = None;
                            cx.notify();
                        })),
                ),
            )
            .child(div().h(px(122.)).child(projects::choices(p, Some(selected), false, self.store.read(cx).agent_access())));
        let shell = cx.weak_entity();
        Some(crate::ui::dialog::modal(window, p, panel, move |_, cx| {
            let _ = shell.update(cx, |this, cx| {
                this.choosing = None;
                cx.notify();
            });
        }))
    }

    fn canvas_projects(&mut self, cx: &mut Context<Self>) {
        self.choosing = None;
        self.store.update(cx, |store, _| store.start.navigation += 1);
        self.canvases.update(cx, CanvasProjects::reload);
        if matches!(self.page, Page::Canvases) {
            return;
        }
        self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
        self.store.update(cx, |store, cx| store.clear_project(cx));
        self.page = Page::Canvases;
        cx.notify();
    }

    fn editing_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).acct.removing_devices {
            return;
        }
        self.choosing = None;
        self.store.update(cx, |store, _| store.start.navigation += 1);
        if !matches!(self.page, Page::Editing) {
            self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
            self.store.update(cx, |store, cx| store.clear_project(cx));
            self.page = Page::Editing;
        }
        self.editing.update(cx, |page, cx| page.enter(window, cx));
        cx.notify();
    }

    fn open_canvas(&mut self, target: &OpenCanvas, window: &mut Window, cx: &mut Context<Self>) {
        if self.canvas.is_some() || self.store.read(cx).acct.removing_devices {
            return;
        }

        self.store.update(cx, |store, _| store.start.navigation += 1);
        let canvas = cx.new(|cx| Canvas::new(self.store.clone(), target, window, cx));
        cx.subscribe(&canvas, |this, _, event: &CloseCanvas, cx| {
            this.canvas = None;
            this.footer.update(cx, |footer, cx| footer.set_canvas(None, cx));
            let collapsed = Layout::get(cx).sidebar_collapsed;
            crate::ui::toast::set_inset(cx, if collapsed { 0. } else { SIDEBAR_WIDTH });
            if let Some(key) = &event.0 {
                this.open_project(key, cx);
            }
            this.canvases.update(cx, CanvasProjects::reload);
            cx.notify();
        })
        .detach();

        self.choosing = None;
        self.footer.update(cx, |footer, cx| footer.set_canvas(Some(canvas.downgrade()), cx));
        self.canvas = Some(canvas);
        crate::ui::toast::set_inset(cx, 0.);
        cx.notify();
    }

    pub fn open_project(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.store.read(cx).acct.removing_devices || !self.store.read(cx).agent_available() {
            return;
        }
        self.choosing = None;
        self.page = Page::Workspace;
        self.footer.update(cx, |footer, cx| footer.set_in_project(true, cx));
        self.workspace.update(cx, |workspace, cx| workspace.set_stage(crate::stages::Stage::Script, cx));
        self.store.update(cx, |store, cx| {
            store.start.navigation += 1;
            store.select_project(key, cx);
        });
        cx.notify();
    }

    fn all_projects(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).acct.removing_devices {
            return;
        }
        self.choosing = None;
        self.page = Page::Projects;
        self.start.update(cx, |start, cx| {
            start.filter = None;
            cx.notify();
        });
        self.canvases.update(cx, CanvasProjects::reload);
        self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
        self.store.update(cx, |store, cx| {
            store.start.navigation += 1;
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
            store.start.navigation += 1;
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
                projects: if source.agent_available() { source.projects.clone() } else { Vec::new() },
                sessions: source.sessions.clone(),
                session: source.session.clone(),
                project: source.project.clone(),
            }
        };
        let current = if matches!(self.page, Page::Workspace) { store.project.clone() } else { None };
        let all_active = matches!(self.page, Page::Projects);
        let canvas_active = matches!(self.page, Page::Canvases);
        let editing_active = matches!(self.page, Page::Editing);

        let canvases = self.canvases.read(cx).projects();
        let projects = projects::recent(&store.projects, canvases)
            .into_iter()
            .map(|(kind, index)| {
                if kind == Kind::Canvas {
                    let project = &canvases[index];
                    let slug = project.slug.clone();
                    return div().child(
                        div()
                            .id(SharedString::from(format!("sidebar-canvas-{}", project.key)))
                            .h(px(32.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .t_body()
                            .cursor_pointer()
                            .text_color(p.secondary)
                            .hover(|row| row.bg(p.alpha1).text_color(p.primary))
                            .child(icon(kind.glyph(), 16, p.accent))
                            .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                            .child(kind.badge(p))
                            .on_click(cx.listener(move |this, _, _, cx| this.canvases.update(cx, |page, cx| page.open(slug.clone(), cx)))),
                    );
                }
                let project = &store.projects[index];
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
                                    this.store.update(cx, |store, cx| {
                                        store.start.navigation += 1;
                                        store.select_session(&key, cx);
                                    });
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
                                    .text_color(if active { p.primary } else { p.secondary })
                                    .when(active, |row| row.font_weight(FontWeight::MEDIUM))
                                    .when(!active, |row| row.group_hover(group.clone(), |row| row.bg(p.alpha1).text_color(p.primary)))
                                    .child(icon(kind.glyph(), 16, if active { p.primary } else { p.secondary }))
                                    .child(div().flex_1().min_w_0().truncate().child(project.name.clone()))
                                    .child(div().flex_none().group_hover(group.clone(), |badge| badge.opacity(0.)).child(kind.badge(p)))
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
                            .text_color(p.primary)
                            .hover(|item| item.bg(p.alpha1))
                            .child(icon("plus", 16, p.primary))
                            .child(div().flex_1().truncate().child(t("agent.projects.new")))
                            .child(icon("chevron-right", 14, p.secondary))
                            .on_click(cx.listener(|this, _, _, cx| this.create(None, cx))),
                    )
                    .child(
                        div()
                            .id("all-projects")
                            .h(px(32.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .t_body()
                            .cursor_pointer()
                            .text_color(if all_active { p.primary } else { p.secondary })
                            .when(all_active, |item| item.bg(p.alpha1))
                            .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                            .child(icon("view-masonry", 16, if all_active { p.primary } else { p.secondary }))
                            .child(div().truncate().child(t("agent.workspace.allProjects")))
                            .on_click(cx.listener(|this, _, _, cx| this.all_projects(cx))),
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
                    .child(
                        div()
                            .id("sidebar-editing")
                            .h(px(32.))
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(8.))
                            .t_body()
                            .cursor_pointer()
                            .text_color(if editing_active { p.primary } else { p.secondary })
                            .when(editing_active, |item| item.bg(p.alpha1))
                            .hover(|item| item.bg(p.alpha1).text_color(p.primary))
                            .child(icon("agent-editing", 16, if editing_active { p.primary } else { p.secondary }))
                            .child(div().truncate().child(t("nav.editing")))
                            .on_click(cx.listener(|this, _, window, cx| this.editing_projects(window, cx))),
                    )
                    .child(div().mt(px(16.)).mb(px(4.)).px(px(8.)).t_caption().text_color(p.tertiary).child(t("desktop.sidebar.projects")))
                    .child(
                        div()
                            .id("sidebar-project-list")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .child(div().v_flex().gap(px(2.)).children(projects)),
                    ),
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        if self.store.read(cx).acct.removing_devices {
            if !self.chooser_focus.is_focused(window) {
                self.chooser_focus.focus(window, cx);
            }
            return div()
                .id("removing-devices")
                .track_focus(&self.chooser_focus)
                .size_full()
                .h_flex()
                .items_center()
                .justify_center()
                .bg(p.background)
                .text_color(p.secondary)
                .t_body()
                .child(t("account.profile.removingAll"));
        }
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
                    Page::Canvases => self.canvases.clone().into_any_element(),
                    Page::Editing => self.editing.clone().into_any_element(),
                }))
            })
            .children(self.chooser(window, cx))
            .child(crate::ui::overlays(cx))
    }
}
