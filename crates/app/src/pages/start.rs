//! 首页：创作区（新建画布、输入框与导入文件）、最近项目、创作历程与片场提醒

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::cards::{ProjectCards, Setting};
use super::composer::StartComposer;
use super::my_projects::{failures, no_match};
use super::projects::{self, Kind};
use super::{nav, ticket};
use crate::i18n::t;
use crate::store::AppStore;
use crate::store::shelf::item_id;
use crate::theme::{ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween, enter};
use crate::ui::paper::{self, Look};
use crate::ui::search::search;
use crate::ui::tabs::{Art, empty, icon_button};
use crate::workspace::chrome::{GUTTER, PAGE_TOP, page_bar, page_width};

mod journey;
use journey::Journey;

/// 右栏的宽度、与左栏的距离，以及显示右栏所需的最小内容宽度
const ASIDE: f32 = 351.;
const ASIDE_GAP: f32 = 39.;
const ASIDE_MIN: f32 = 980.;
/// 场记板卡的最小宽度
const CARD_MIN: f32 = 232.;
/// 未搜索时显示的项目数
const RECENT: usize = 12;

pub struct StartPage {
    store: Entity<AppStore>,
    composer: Entity<StartComposer>,
    cards: Entity<ProjectCards>,
    journey: Entity<Journey>,
    /// 按名称搜索项目，搜索框收起时为空
    query: Entity<InputState>,
    searching: bool,
}

impl StartPage {
    pub fn new(store: Entity<AppStore>, cards: Entity<ProjectCards>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| StartComposer::new(store.clone(), Rc::new(nav::go_project), window, cx));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.home.search")));
        let journey = cx.new(|cx| Journey::new(store.clone(), cards.clone(), cx));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        cx.observe(&cards, |_, _, cx| cx.notify()).detach();

        Self { store, composer, cards, journey, query, searching: false }
    }

    /// 创作区：没有 Agent 权限时只有新建画布
    fn hero(&self, agent: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let composer = agent.then(|| self.composer.clone().into_any_element());
        let source = self.composer.clone();

        ticket::ticket(
            width,
            composer,
            move |side| {
                ticket::import(side, p, move |window, cx| source.update(cx, |composer, cx| composer.browse(window, cx))).into_any_element()
            },
            window,
            cx,
            |_, cx| nav::new_project(Some(Kind::Canvas), cx),
        )
        .into_any_element()
    }

    /// 搜索按钮，点击后展开为搜索框，失焦且没有内容时收起
    fn finder(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let focused = self.query.read(cx).focus_handle(cx).is_focused(window);
        if self.searching && !focused && self.query.read(cx).value().is_empty() {
            self.searching = false;
        }
        let grow = element_tween(window, cx, "recent-search", if self.searching { 1. } else { 0. }, 320, cubic_out);
        if grow <= 0. {
            return icon_button("recent-search-open", "search", t("desktop.home.search"), false, cx, {
                let page = cx.weak_entity();
                move |window, cx| {
                    let _ = page.update(cx, |this, cx| {
                        this.searching = true;
                        this.query.update(cx, |query, cx| query.focus(window, cx));
                        cx.notify();
                    });
                }
            })
            .into_any_element();
        }

        div()
            .opacity(grow)
            .child(search("project-search", &self.query, 36. + 156. * grow, t("desktop.home.search"), window, cx))
            .into_any_element()
    }

    fn recent(&mut self, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.theme();
        let (_, card) = paper::columns_of(width, CARD_MIN);
        let canvases = self.cards.read(cx).canvases().clone();
        let query = self.query.read(cx).value().trim().to_lowercase();
        let (order, waiting) = {
            let store = self.store.read(cx);
            let canvases = canvases.read(cx);
            let agent = store.agent_available();
            let order = projects::recent(&store.projects, canvases.projects())
                .into_iter()
                .filter(|&(kind, index)| {
                    let (key, name) = match kind {
                        Kind::Agent => (&store.projects[index].key, &store.projects[index].name),
                        Kind::Canvas => (&canvases.projects()[index].key, &canvases.projects()[index].name),
                    };

                    (kind == Kind::Canvas || agent)
                        && !store.shelf.is_recycled(&item_id(kind, key))
                        && (query.is_empty() || name.to_lowercase().contains(&query))
                })
                .take(if query.is_empty() { RECENT } else { usize::MAX })
                .collect::<Vec<_>>();

            (order, (agent && !store.start.loaded) || (canvases.loading() && canvases.projects().is_empty()))
        };
        let nothing = order.is_empty() && !waiting;
        let mut cells = order
            .into_iter()
            .enumerate()
            .map(|(slot, (kind, index))| {
                let setting = Setting { look: Look::Slate, ..Default::default() };
                let cell = self.cards.update(cx, |cards, cx| cards.card(kind, index, card, setting, window, cx));
                enter(("recent", slot), slot, cell)
            })
            .collect::<Vec<_>>();
        if waiting && query.is_empty() {
            cells.extend((0..3usize).map(|index| paper::skeleton(("project-skeleton", index), card, Look::Slate, p).into_any_element()));
        }

        div()
            .v_flex()
            .child(
                div()
                    .h(px(36.))
                    .mb(px(14.))
                    .h_flex()
                    .items_center()
                    .child(div().flex_1().min_w_0().truncate().t_display().child(t("desktop.home.recent")))
                    .child(self.finder(window, cx)),
            )
            .children(failures(&self.cards, &self.store, cx))
            .map(|list| match nothing {
                true if query.is_empty() => {
                    list.child(div().pt(px(98.)).flex().justify_center().child(empty(Art::Folio, t("desktop.home.empty"), cx)))
                }
                true => list.child(div().pt(px(72.)).flex().justify_center().child(no_match(t("desktop.home.noMatch"), cx))),
                false => list.child(div().h_flex().items_start().flex_wrap().gap(px(paper::GAP)).children(cells)),
            })
    }
}

impl Render for StartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let agent = self.store.read(cx).agent_available();
        let area = page_width(window, cx);
        let blank = self.store.read(cx).start.loaded
            && self.store.read(cx).projects.is_empty()
            && self.cards.read(cx).canvases().read(cx).projects().is_empty();
        let aside = area >= ASIDE_MIN && !blank;
        let main = if aside { area - ASIDE - ASIDE_GAP } else { area };
        let hero = self.hero(agent, area, window, cx);
        let recent = self.recent(main, window, cx);

        div()
            .id("start-page")
            .v_flex()
            .size_full()
            .when(agent, |page| {
                page.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                    let paths = paths.paths().to_vec();
                    this.composer.update(cx, |composer, cx| composer.import(paths, window, cx));
                }))
            })
            .children(page_bar())
            .child(
                div().id("start-scroll").flex_1().min_h_0().overflow_y_scroll().child(
                    div().w_full().px(px(GUTTER)).pt(px(PAGE_TOP)).pb(px(48.)).child(
                        div().w(px(area)).mx_auto().v_flex().child(hero).child(
                            div()
                                .mt(px(26.))
                                .h_flex()
                                .items_start()
                                .gap(px(ASIDE_GAP))
                                .child(recent.w(px(main)).flex_none())
                                .when(aside, |row| row.child(div().w(px(ASIDE)).flex_none().child(self.journey.clone()))),
                        ),
                    ),
                ),
            )
    }
}
