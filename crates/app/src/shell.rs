//! 登录后的导航与各页面：侧栏悬浮在页面左侧，页面顶部铺纸纹；原生画布占满窗口，关闭时回到原页面

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::canvas::{Canvas, CloseCanvas};
use crate::i18n::t;
use crate::pages::assets::AssetLibrary;
use crate::pages::canvas_projects::CanvasProjects;
use crate::pages::cards::ProjectCards;
use crate::pages::my_projects::MyProjects;
use crate::pages::recycle::RecycleBin;
use crate::pages::{
    StartPage, nav,
    projects::{self, Kind},
};
use crate::store::{AppStore, OpenCanvas};
use crate::studio::ProjectBrowser;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{dialog::leave_in, icon, motion};
use crate::workspace::WorkspaceView;
use crate::workspace::layout::{Layout, SIDEBAR_PANEL, SIDEBAR_RAIL};

mod sidebar;
pub(crate) use sidebar::{rail_icon, rail_row, reveal};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Home,
    /// 我的项目
    Projects,
    /// 剪辑工程
    Editing,
    Assets,
    Recycle,
    /// 打开的 Agent 项目
    Workspace,
}

pub struct Shell {
    store: Entity<AppStore>,
    workspace: Entity<WorkspaceView>,
    start: Entity<StartPage>,
    projects: Entity<MyProjects>,
    assets: Entity<AssetLibrary>,
    recycle: Entity<RecycleBin>,
    footer: Entity<crate::account::Footer>,
    page: Page,
    canvases: Entity<CanvasProjects>,
    editing: Entity<ProjectBrowser>,
    choosing: Option<Kind>,
    chooser_focus: FocusHandle,
    canvas: Option<Entity<Canvas>>,
    /// 最近选中的导航项，离开导航页时选中底块在原处淡出
    last_slot: std::cell::Cell<usize>,
}

impl Shell {
    pub fn new(store: Entity<AppStore>, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let workspace = cx.new(|cx| WorkspaceView::new(store.clone(), window, cx));
        let canvases = cx.new(|cx| CanvasProjects::new(store.clone(), cx));
        let editing = cx.new(|cx| ProjectBrowser::new(store.clone(), window, cx));
        cx.observe(&canvases, |_, _, cx| cx.notify()).detach();
        let cards = cx.new(|cx| ProjectCards::new(store.clone(), canvases.clone(), cx));
        let start = cx.new(|cx| StartPage::new(store.clone(), cards.clone(), window, cx));
        let projects = cx.new(|cx| MyProjects::new(store.clone(), cards.clone(), window, cx));
        let assets = cx.new(|cx| AssetLibrary::new(store.clone(), cards.clone(), window, cx));
        let recycle = cx.new(|cx| RecycleBin::new(store.clone(), cards, cx));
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
            page: std::rc::Rc::new({
                let shell = shell.clone();
                let window = window.window_handle();
                move |index, cx| {
                    let shell = shell.clone();
                    let _ = window.update(cx, |_, window, cx| {
                        let _ = shell.update(cx, |this, cx| {
                            if this.canvas.is_none() {
                                this.visit(index, window, cx);
                            }
                        });
                    });
                }
            }),
        });

        cx.observe(&store, |this, store, cx| {
            if !store.read(cx).agent_available() && matches!(this.page, Page::Workspace) {
                this.page = Page::Home;
                this.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
            }
            cx.notify();
        })
        .detach();
        cx.subscribe_in(&store, window, |this, _, target: &OpenCanvas, window, cx| {
            this.open_canvas(target, window, cx);
        })
        .detach();
        let inset = Layout::get(cx).inset();
        crate::ui::toast::set_inset(cx, inset);
        store.update(cx, |store, cx| {
            store.load_start(cx);
            store.pull_library(cx);
        });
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
            projects,
            assets,
            recycle,
            footer,
            page: Page::Home,
            canvas: None,
            canvases,
            editing,
            choosing: None,
            chooser_focus: cx.focus_handle(),
            last_slot: Default::default(),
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
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => leave_in(window, cx, Self::dismiss_choice),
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
                        .rounded(px(8.))
                        .p(px(5.))
                        .wash(p.surface_hover)
                        .child(icon("close", 16, p.secondary))
                        .tooltip(crate::ui::tooltip::text(t("common.close")))
                        .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, Self::dismiss_choice))),
                ),
            )
            .child(div().h(px(136.)).child(projects::choices(p, Some(selected), false, self.store.read(cx).agent_access())))
            .child(
                div()
                    .id("canvas-link")
                    .mt(px(-4.))
                    .h(px(36.))
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(6.))
                    .rounded(px(12.))
                    .t_body()
                    .text_color(p.secondary)
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .child(icon("link", 18, p.secondary))
                    .child(t("canvasLink.open"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.choosing = None;
                        let link = this.canvases.read(cx).link();
                        link.update(cx, |link, cx| link.open(window, cx));
                        cx.notify();
                    })),
            );
        let shell = cx.weak_entity();
        Some(crate::ui::dialog::modal(window, p, panel, move |window, cx| {
            let _ = shell.update(cx, |_, cx| leave_in(window, cx, Self::dismiss_choice));
        }))
    }

    fn dismiss_choice(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.choosing = None;
        cx.notify();
    }

    /// 切换到 `page`，离开打开的 Agent 项目；正在移除设备时不响应
    fn turn(&mut self, page: Page, cx: &mut Context<Self>) -> bool {
        if self.store.read(cx).acct.removing_devices {
            return false;
        }
        self.choosing = None;
        self.store.update(cx, |store, _| store.start.navigation += 1);
        if self.page != page {
            self.page = page;
            self.footer.update(cx, |footer, cx| footer.set_in_project(false, cx));
            self.store.update(cx, |store, cx| store.clear_project(cx));
        }
        cx.notify();

        true
    }

    fn refresh_projects(&mut self, cx: &mut Context<Self>) {
        self.canvases.update(cx, CanvasProjects::reload);
        self.store.update(cx, |store, cx| store.reload_projects(cx));
    }

    fn my_projects(&mut self, cx: &mut Context<Self>) {
        if self.turn(Page::Projects, cx) {
            self.projects.update(cx, MyProjects::enter);
            self.refresh_projects(cx);
        }
    }

    fn asset_library(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.turn(Page::Assets, cx) {
            self.assets.update(cx, AssetLibrary::enter);
        }
    }

    fn recycle_bin(&mut self, cx: &mut Context<Self>) {
        if self.turn(Page::Recycle, cx) {
            self.recycle.update(cx, RecycleBin::enter);
            self.refresh_projects(cx);
        }
    }

    fn editing_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.turn(Page::Editing, cx) {
            self.editing.update(cx, |page, cx| page.enter(window, cx));
        }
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
            let inset = Layout::get(cx).inset();
            crate::ui::toast::set_inset(cx, inset);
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

    /// 首页
    fn all_projects(&mut self, cx: &mut Context<Self>) {
        if self.turn(Page::Home, cx) {
            self.refresh_projects(cx);
            self.store.update(cx, |store, cx| store.pull_library(cx));
        }
    }

    /// 页面顶部的纸纹：首页较深，其余页面较淡；按窗口宽度等比缩放
    fn texture(&self, p: Palette, width: f32) -> Option<Img> {
        let (file, height) = match (&self.page, p.dark) {
            (Page::Workspace, _) => return None,
            (Page::Home, false) => ("images/texture-home-light.webp", 362.),
            (Page::Home, true) => ("images/texture-home-dark.webp", 362.),
            (_, false) => ("images/texture-page-light.webp", 260.),
            (_, true) => ("images/texture-page-dark.webp", 260.),
        };

        Some(img(file).absolute().top_0().left_0().w(px(width)).h(px(width * height / 1440.)))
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
        let inset = {
            let layout = Layout { sidebar_expanded: false, ..Layout::get(cx) }.inset();

            layout + (SIDEBAR_PANEL - SIDEBAR_RAIL) * Layout::expansion(window, cx)
        };
        let width = f32::from(window.viewport_size().width);
        let lights = match &self.canvas {
            Some(canvas) => canvas.update(cx, |canvas, _| canvas.lights(window)),
            None => crate::workspace::chrome::lights_at(Layout::expansion(window, cx)),
        };
        crate::workspace::chrome::place_lights(lights, window);

        div()
            .id("shell")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .text_color(p.primary)
            .font_family(crate::theme::FONT)
            .map(|shell| {
                if let Some(canvas) = &self.canvas {
                    return shell.child(canvas.clone()).child(self.footer.clone());
                }
                shell
                    .children(self.texture(p, width))
                    .child(div().size_full().pl(px(inset)).child(motion::page(
                        ("page", self.page as usize),
                        match self.page {
                            Page::Home => self.start.clone().into_any_element(),
                            Page::Projects => self.projects.clone().into_any_element(),
                            Page::Editing => self.editing.clone().into_any_element(),
                            Page::Assets => self.assets.clone().into_any_element(),
                            Page::Recycle => self.recycle.clone().into_any_element(),
                            Page::Workspace => self.workspace.clone().into_any_element(),
                        },
                    )))
                    .child(self.canvases.read(cx).link())
                    .child(self.sidebar(p, window, cx))
            })
            .children(self.chooser(window, cx))
            .child(crate::ui::overlays(cx))
    }
}
