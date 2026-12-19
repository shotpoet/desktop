//! 登录后的框架：左侧为导航侧栏，右侧为项目列表（新建项目起始页）或项目的工作台；会话失效时由根视图回到登录页

use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::pages::StartPage;
use crate::pages::widgets::TipExt as _;
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{account_name, compact_credits, icon};
use crate::workspace::chrome::{sidebar_toggle, traffic_lights};
use crate::workspace::layout::{Layout, SIDEBAR_WIDTH, sidebar_duration, spring};
use crate::workspace::{WorkspaceView, chrome};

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
    start: Entity<StartPage>,
    page: Page,
    /// 提示条：文字与序号，序号用来让较早的计时器失效
    toast: Option<(String, u32)>,
    toast_seq: u32,
    sign_out: Box<dyn Fn(&mut App)>,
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

        cx.observe(&store, |this, store, cx| {
            if let Some(message) = store.update(cx, |store, _| store.take_toast()) {
                this.show_toast(message, cx);
            }
            cx.notify();
        })
        .detach();
        store.update(cx, |store, cx| store.load_start(cx));
        start.update(cx, |start, _| start.set_opener(Box::new(move |key, cx| {
            let _ = shell.update(cx, |this, cx| this.open_project(key, cx));
        })));

        Self { store, workspace, start, page: Page::Projects, toast: None, toast_seq: 0, sign_out: Box::new(sign_out) }
    }

    pub fn store(&self) -> &Entity<AppStore> {
        &self.store
    }

    /// 提示条：至少显示 1.6 秒，较长的提示按每字 80ms 延长，最长 5 秒
    pub fn show_toast(&mut self, message: String, cx: &mut Context<Self>) {
        self.toast_seq += 1;
        let seq = self.toast_seq;
        let millis = (message.chars().count() as u64 * 80).clamp(1600, 5000);
        self.toast = Some((message, seq));
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(millis)).await;
            let _ = this.update(cx, |this, cx| {
                if this.toast.as_ref().is_some_and(|(_, id)| *id == seq) {
                    this.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.page = Page::Workspace;
        self.workspace.update(cx, |workspace, cx| workspace.set_stage(crate::stages::Stage::Script, cx));
        self.store.update(cx, |store, cx| store.select_project(key, cx));
        cx.notify();
    }

    /// 进入「新建项目」起始页，并重新读取项目列表
    fn new_project(&mut self, cx: &mut Context<Self>) {
        self.page = Page::Projects;
        self.store.update(cx, |store, cx| {
            store.clear_project();
            store.reload_projects(cx);
        });
        cx.notify();
    }

    fn new_session(&mut self, key: &str, cx: &mut Context<Self>) {
        let shell = cx.entity().downgrade();
        let key = key.to_owned();
        let target = key.clone();

        self.store.update(cx, |store, cx| {
            store.new_session_in(&key, move |cx| {
                let _ = shell.update(cx, |this, cx| {
                    this.page = Page::Workspace;
                    cx.notify();
                });
            }, cx)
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
                account: source.account.clone(),
                project: source.project.clone(),
            }
        };
        let current = if self.page == Page::Workspace { store.project.clone() } else { None };
        let new_active = self.page == Page::Projects;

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
                                    .tip(t("agent.chat.newSession"), p)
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
                    .child(div().mt(px(16.)).mb(px(4.)).px(px(8.)).t_caption().text_color(p.tertiary).child(t("desktop.sidebar.projects")))
                    .children(projects),
            )
            // 新版本提示的挂载位置：账户区域在这里插入更新提示
            .child(self.account_footer(p, &store.account, cx));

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

    /// 侧栏底部的用户信息：头像与名称打开账户菜单，右侧为积分余额；菜单与积分抽屉由账户区域接入
    fn account_footer(&self, p: Palette, account: &shotpoet_core::api::Account, cx: &mut Context<Self>) -> impl IntoElement {
        let name = account_name(&account.name, &account.email);
        let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();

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
            )
    }

    /// 提示条：窗口底部、侧栏右侧的内容区内居中
    fn toast_view(&self, p: Palette, layout: &Layout) -> Option<AnyElement> {
        let (message, seq) = self.toast.as_ref()?;
        let left = if layout.sidebar_collapsed { 0. } else { SIDEBAR_WIDTH };

        Some(
            div()
                .id(SharedString::from(format!("toast-{seq}")))
                .absolute()
                .left(px(left))
                .right_0()
                .bottom(px(16.))
                .flex()
                .justify_center()
                .px(px(16.))
                .child(div().min_h(px(40.)).max_w_full().flex().items_center().px(px(16.)).py(px(10.)).rounded(px(20.)).bg(p.surface).shadow(p.popover()).t_body().text_color(p.primary).child(message.clone()))
                .with_animation(SharedString::from(format!("toast-in-{seq}")), Animation::new(Duration::from_millis(200)), |el, delta| el.opacity(delta))
                .into_any_element(),
        )
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let layout = Layout::get(cx);
        let toast = self.toast_view(p, &layout);

        div()
            .id("shell")
            .h_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.primary)
            .child(self.sidebar(p, &layout, cx))
            .child(div().relative().flex_1().min_w_0().h_full().child(match self.page {
                Page::Projects => self.start.clone().into_any_element(),
                Page::Workspace => self.workspace.clone().into_any_element(),
            }))
            .children(toast)
    }
}
