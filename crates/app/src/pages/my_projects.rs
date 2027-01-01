//! 我的项目：文件夹与全部项目，可按名称搜索；打开文件夹后只显示里面的项目

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::cards::{ProjectCards, Setting};
use super::nav;
use super::projects::{self, Kind};
use crate::i18n::t;
use crate::store::AppStore;
use crate::store::shelf::{Space, item_id};
use crate::theme::{ThemeExt, Typography};
use crate::ui::motion::enter;
use crate::ui::paper::{self, Look};
use crate::ui::search::search;
use crate::ui::tabs::{Art, empty, icon_button, tabs};
use crate::ui::{button, icon};
use crate::workspace::chrome::{GUTTER, PAGE_TOP, page_bar, page_width};

pub struct MyProjects {
    store: Entity<AppStore>,
    cards: Entity<ProjectCards>,
    query: Entity<InputState>,
    /// 打开的文件夹
    folder: Option<String>,
}

impl MyProjects {
    pub fn new(store: Entity<AppStore>, cards: Entity<ProjectCards>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.home.search")));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        cx.observe(&cards, |_, _, cx| cx.notify()).detach();

        Self { store, cards, query, folder: None }
    }

    /// 回到文件夹列表
    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.folder = None;
        cx.notify();
    }
}

/// 读取失败的提示与重试按钮
pub(super) fn failures(cards: &Entity<ProjectCards>, store: &Entity<AppStore>, cx: &App) -> Vec<AnyElement> {
    let p = cx.theme();
    let canvases = cards.read(cx).canvases().clone();
    let state = store.read(cx);

    [
        (state.agent_available() && state.start.failed, Kind::Agent, "projects-retry", "agent.projects.loadFailed"),
        (canvases.read(cx).failed, Kind::Canvas, "canvas-retry", "canvas.projects.loadFailed"),
    ]
    .into_iter()
    .filter(|(failed, ..)| *failed)
    .map(|(_, kind, id, label)| {
        let (store, canvases) = (store.clone(), canvases.clone());

        div()
            .h_flex()
            .items_center()
            .mb(px(12.))
            .gap(px(10.))
            .text_color(p.secondary)
            .t_body()
            .child(kind.badge(p))
            .child(t(label))
            .child(button::outline(id, t("common.retry")).small().on_click(move |_, _, cx| match kind {
                Kind::Agent => store.update(cx, |store, cx| store.reload_projects(cx)),
                Kind::Canvas => canvases.update(cx, |page, cx| page.reload(cx)),
            }))
            .into_any_element()
    })
    .collect()
}

/// 搜索没有结果
pub(super) fn no_match(text: String, cx: &App) -> Div {
    let p = cx.theme();

    div().v_flex().items_center().gap(px(12.)).t_body().text_color(p.tertiary).child(icon("search", 24, p.tertiary)).child(text)
}

impl Render for MyProjects {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let area = page_width(window, cx);
        let (_, width) = paper::columns(area);
        let canvases = self.cards.read(cx).canvases().clone();
        let (agent, loaded, shelf) = {
            let store = self.store.read(cx);
            (store.agent_available(), store.start.loaded, store.shelf.clone())
        };
        let folder = self.folder.as_ref().and_then(|id| shelf.folders_in(Space::Projects).find(|folder| folder.id == *id)).cloned();
        if folder.is_none() {
            self.folder = None;
        }
        let query = self.query.read(cx).value().trim().to_lowercase();
        let searching = !query.is_empty();
        let found = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let order = {
            let store = self.store.read(cx);
            let canvases = canvases.read(cx).projects();

            projects::recent(&store.projects, canvases)
                .into_iter()
                .filter(|&(kind, index)| {
                    let (key, name) = match kind {
                        Kind::Agent => (&store.projects[index].key, &store.projects[index].name),
                        Kind::Canvas => (&canvases[index].key, &canvases[index].name),
                    };
                    let item = item_id(kind, key);
                    let place = shelf.folder_of(Space::Projects, &item).map(|folder| &folder.id);

                    (kind == Kind::Canvas || agent)
                        && found(name)
                        && !shelf.is_recycled(&item)
                        && match &folder {
                            Some(folder) => place == Some(&folder.id),
                            None => searching || place.is_none(),
                        }
                })
                .collect::<Vec<_>>()
        };
        let folders = match &folder {
            Some(_) => Vec::new(),
            None => shelf.folders_in(Space::Projects).filter(|folder| found(&folder.name)).cloned().collect::<Vec<_>>(),
        };
        let waiting = (agent && !loaded) || (canvases.read(cx).loading() && canvases.read(cx).projects().is_empty());
        let nothing = order.is_empty() && folders.is_empty() && !waiting;
        let scope = folder.as_ref().map_or("root".to_owned(), |folder| folder.id.clone());

        let mut cells: Vec<AnyElement> = Vec::new();
        if !searching && folder.is_none() && !nothing {
            cells.push(
                paper::create("project-new", width, t("agent.projects.new"), window, cx, |_, cx| nav::new_project(None, cx))
                    .into_any_element(),
            );
        }
        for folder in &folders {
            let page = cx.weak_entity();
            let id = folder.id.clone();
            let open = move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, cx| {
                    this.folder = Some(id.clone());
                    cx.notify();
                });
            };
            cells.push(
                self.cards
                    .update(cx, |cards, cx| cards.folder(folder, (width, paper::height(width)), Setting::default(), open, window, cx)),
            );
        }
        for (kind, index) in order {
            let setting = Setting { look: Look::Bound, ..Default::default() };
            cells.push(self.cards.update(cx, |cards, cx| cards.card(kind, index, width, setting, window, cx)));
        }
        if waiting {
            cells.extend((0..3usize).map(|index| paper::skeleton(("project-skeleton", index), width, Look::Bound, p).into_any_element()));
        }

        let heading = match &folder {
            None => tabs("project-tabs", vec![t("desktop.nav.projects"), t("nav.editing")], 0, cx, |_, _, cx| nav::go_page(4, cx)),
            Some(folder) => div()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(icon_button("folder-back", "chevron-left", t("desktop.nav.projects"), false, cx, {
                    let page = cx.weak_entity();
                    move |_, cx| {
                        let _ = page.update(cx, |this, cx| this.enter(cx));
                    }
                }))
                .child(div().min_w_0().truncate().t_display().child(folder.name.clone())),
        };
        let blank = if searching {
            no_match(t("desktop.home.noMatch"), cx)
        } else {
            empty(Art::Folio, t(if folder.is_some() { "desktop.folder.empty" } else { "desktop.home.empty" }), cx)
        };

        div().id("my-projects").v_flex().size_full().children(page_bar()).child(
            div().id(SharedString::from(format!("my-projects-{scope}"))).flex_1().min_h_0().overflow_y_scroll().child(
                div().w_full().min_h_full().v_flex().px(px(GUTTER)).pt(px(PAGE_TOP)).pb(px(48.)).child(
                    div()
                        .w(px(area))
                        .mx_auto()
                        .flex_1()
                        .v_flex()
                        .child(
                            div()
                                .h(px(36.))
                                .mb(px(24.))
                                .h_flex()
                                .items_center()
                                .gap(px(8.))
                                .child(heading)
                                .child(div().flex_1())
                                .child(search("my-project-search", &self.query, 192., t("desktop.home.search"), window, cx))
                                .when(folder.is_none(), |bar| {
                                    bar.child(button::dark("folder-new", t("desktop.folder.new")).icon("plus").on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.cards.update(cx, |cards, cx| cards.add_folder(Space::Projects, window, cx));
                                        },
                                    )))
                                }),
                        )
                        .children(failures(&self.cards, &self.store, cx))
                        .map(|page| {
                            if nothing {
                                return page.child(div().flex_1().flex().items_center().justify_center().pb(px(60.)).child(blank));
                            }
                            page.child(
                                div().h_flex().items_start().flex_wrap().gap(px(paper::GAP)).children(
                                    cells
                                        .into_iter()
                                        .enumerate()
                                        .map(|(index, cell)| enter(SharedString::from(format!("my-{scope}-{index}")), index, cell)),
                                ),
                            )
                        }),
                ),
            ),
        )
    }
}
