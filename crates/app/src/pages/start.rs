//! 首页：创作区（新建画布、输入框与导入文件）与最近项目；项目可按类型与名称筛选，卡片可改名与删除

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, SelectAll};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Project;

use super::canvas_projects::CanvasProjects;
use super::composer::StartComposer;
use super::nav;
use super::projects::{self, Kind};
use super::ticket;
use super::widgets::first_cover;
use crate::chat::time::ago;
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::dialog::{Confirm, confirm};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView, show};
use crate::ui::paper::{self, Paper};
use crate::ui::popup::{Align, CellMap, Place, Side};
use crate::ui::{icon, search::search};
use crate::workspace::chrome::{GUTTER, PAGE_TOP, page_bar, page_width};

pub struct StartPage {
    store: Entity<AppStore>,
    composer: Entity<StartComposer>,
    /// 按名称搜索项目
    query: Entity<InputState>,
    /// 正在改名的项目与它的输入框
    editing: Option<(String, Entity<InputState>)>,
    /// 打开了选项菜单的项目
    menu: Option<(String, Entity<MenuView>)>,
    /// 各项目选项按钮的位置，菜单据此定位
    cells: CellMap,
    removing: Vec<String>,
    saving: bool,
    canvases: Entity<CanvasProjects>,
    pub(crate) filter: Option<Kind>,
}

impl StartPage {
    pub fn new(store: Entity<AppStore>, canvases: Entity<CanvasProjects>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| StartComposer::new(store.clone(), Rc::new(nav::go_project), window, cx));
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.home.search")));
        cx.observe(&query, |_, _, cx| cx.notify()).detach();
        cx.observe(&canvases, |_, _, cx| cx.notify()).detach();
        cx.observe(&store, |_, _, cx| cx.notify()).detach();

        Self {
            store,
            composer,
            query,
            editing: None,
            menu: None,
            cells: CellMap::default(),
            removing: Vec::new(),
            saving: false,
            canvases,
            filter: None,
        }
    }

    fn start_rename(&mut self, key: &str, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let value = name.to_owned();
        let state = cx.new(|cx| InputState::new(window, cx).default_value(value));
        let owner = key.to_owned();

        cx.subscribe_in(&state, window, move |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.save_name(&owner, true, window, cx),
            InputEvent::Blur => this.save_name(&owner, false, window, cx),
            _ => {}
        })
        .detach();
        state.update(cx, |state, cx| state.focus(window, cx));
        window.dispatch_action(SelectAll.boxed_clone(), cx);
        self.editing = Some((key.to_owned(), state));
        self.menu = None;
        cx.notify();
    }

    /// 回车或失焦保存：名称为空或没有变化时直接收起；回车保存失败时留在输入框
    fn save_name(&mut self, key: &str, keep: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some((editing, state)) = self.editing.clone() else { return };
        if editing != key || self.saving {
            return;
        }

        let name = state.read(cx).value().trim().to_owned();
        let current =
            self.store.read(cx).projects.iter().find(|project| project.key == key).map(|project| project.name.clone()).unwrap_or_default();

        if name.is_empty() || name == current {
            self.editing = None;
            cx.notify();
            return;
        }

        self.saving = true;
        let entity = cx.entity();
        let _ = window;

        self.store.update(cx, |store, cx| {
            store.rename_project(
                key,
                name,
                move |ok, cx| {
                    entity.update(cx, |this, cx| {
                        this.saving = false;
                        if ok || !keep {
                            this.editing = None;
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
        cx.notify();
    }

    fn ask_delete(&mut self, project: &Project, cx: &mut Context<Self>) {
        let key = project.key.clone();
        let entity = cx.entity();

        self.menu = None;
        confirm(
            cx,
            Confirm {
                title: t("agent.projects.delete").into(),
                text: t_with("agent.projects.deleteText", &[("name", project.name.clone())]).into(),
                ok: t("common.delete").into(),
                danger: true,
                on_ok: std::rc::Rc::new(move |_, cx| {
                    let key = key.clone();
                    entity.update(cx, |this, cx| this.remove(&key, cx));
                }),
            },
        );
        cx.notify();
    }

    /// 打开项目的选项菜单：重命名、删除
    fn open_menu(&mut self, project: &Project, cx: &mut Context<Self>) {
        if self.menu.take().is_some_and(|(key, _)| key == project.key) {
            return cx.notify();
        }
        let page = cx.entity().downgrade();
        let (key, name, owned) = (project.key.clone(), project.name.clone(), project.clone());
        let rename = {
            let page = page.clone();
            Item::new(t("agent.projects.rename"), move |window, cx| {
                let (key, name) = (key.clone(), name.clone());
                let _ = page.update(cx, |this, cx| this.start_rename(&key, &name, window, cx));
            })
            .icon("edit")
        };
        let delete = Item::new(t("common.delete"), move |_, cx| {
            let owned = owned.clone();
            let _ = page.update(cx, |this, cx| this.ask_delete(&owned, cx));
        })
        .icon("delete");
        let view = cx.new(|_| MenuView::new(vec![Entry::Item(rename), Entry::Separator, Entry::Item(delete)], 196.));

        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((project.key.clone(), view));
        cx.notify();
    }

    fn remove(&mut self, key: &str, cx: &mut Context<Self>) {
        let entity = cx.entity();
        let target = key.to_owned();

        self.removing.push(key.to_owned());
        self.store.update(cx, |store, cx| {
            store.delete_project(
                key,
                move |_, cx| {
                    entity.update(cx, |this, cx| {
                        this.removing.retain(|key| *key != target);
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }

    fn card(&self, p: Palette, project: &Project, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let key = project.key.clone();
        let editing = self.editing.as_ref().filter(|(editing, _)| *editing == project.key).map(|(_, state)| state.clone());
        let title = match editing {
            Some(state) => rename_field(
                &state,
                t("agent.projects.name"),
                p,
                cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.editing = None;
                        cx.notify();
                    }
                }),
            ),
            None => paper::title(project.name.clone()),
        };
        let cell = self.cells.get(&project.key);
        let menu = self.menu.as_ref().filter(|(key, _)| *key == project.key).map(|(_, view)| view.clone()).map(|view| {
            let page = cx.entity().downgrade();

            show(window, cx, &view, cell.get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        });
        let open_menu = {
            let (page, project) = (cx.weak_entity(), project.clone());

            move |_: &mut Window, cx: &mut App| {
                let _ = page.update(cx, |this, cx| this.open_menu(&project, cx));
            }
        };
        let info = [Kind::Agent.label(), project.resolution.clone()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>();
        let white = rgb(0xFFFFFF);
        let card = Paper::new(format!("project-card-{}", project.key), width, title)
            .cover(first_cover(&self.store.read(cx).images, &project.covers))
            .info(info.join(" · "), ago(&project.updated_at))
            .menu(cell, t_with("agent.projects.options", &[("name", project.name.clone())]), menu, open_menu)
            .dimmed(self.removing.contains(&project.key))
            .on_open(move |_, cx| nav::go_project(&key, cx));

        if project.ratio.contains(':') {
            card.tag(paper::ratio_glyph(&project.ratio, white), project.ratio.clone()).into_any_element()
        } else {
            card.tag(icon(Kind::Agent.glyph(), 14, white), Kind::Agent.label()).into_any_element()
        }
    }

    fn project_filter(&self, cx: &Context<Self>) -> Div {
        let view = cx.weak_entity();
        let options = vec![
            (None, t("canvas.list.allKinds").into()),
            (Some(Kind::Canvas), Kind::Canvas.label().into()),
            (Some(Kind::Agent), Kind::Agent.label().into()),
        ];
        let tabs = crate::ui::segmented::segmented("project-type", options, &self.filter, cx, move |choice, _, cx| {
            let _ = view.update(cx, |this, cx| {
                this.filter = choice;
                cx.notify();
            });
        });

        div().w(px(216.)).flex_none().child(tabs.compact())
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
}

/// 卡片里的改名输入框：文字与名称对齐，描边为强调色
pub(super) fn rename_field(
    state: &Entity<InputState>,
    label: String,
    p: Palette,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .relative()
        .h(px(22.))
        .w_full()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(on_key)
        .child(
            div()
                .absolute()
                .left(px(-7.))
                .right(px(-2.))
                .top(px(-3.))
                .h(px(26.))
                .flex()
                .items_center()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.panel())
                .border_1()
                .border_color(p.accent)
                .child(
                    div()
                        .w_full()
                        .mx(px(-4.))
                        .child(Input::new(state).text_size(px(16.)).appearance(false).bordered(false).aria_label(label)),
                ),
        )
        .into_any_element()
}

impl Render for StartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (projects, loaded, failed, agent) = {
            let store = self.store.read(cx);
            (store.projects.clone(), store.start.loaded, store.start.failed, store.agent_available())
        };
        if !agent && self.filter == Some(Kind::Agent) {
            self.filter = None;
        }
        let area = page_width(window, cx);
        let (_, card_width) = paper::columns(area);
        let query = self.query.read(cx).value().trim().to_lowercase();
        let found = |name: &str| query.is_empty() || name.to_lowercase().contains(&query);
        let canvases = self.canvases.read(cx);
        let order = projects::recent(&projects, canvases.projects())
            .into_iter()
            .filter(|&(kind, index)| {
                self.filter.is_none_or(|chosen| chosen == kind)
                    && match kind {
                        Kind::Agent => agent && found(&projects[index].name),
                        Kind::Canvas => found(&canvases.projects()[index].name),
                    }
            })
            .collect::<Vec<_>>();
        let canvas_failed = canvases.failed && self.filter != Some(Kind::Agent);
        let agent_failed = agent && failed && self.filter != Some(Kind::Canvas);
        let busy = {
            let start = &self.store.read(cx).start;
            start.creating || start.sending || canvases.saving()
        };
        let searching = !query.is_empty();
        let missing = searching && order.is_empty() && loaded;
        let mut cards = Vec::new();
        if !searching {
            let card = paper::create("project-new", card_width, t("agent.projects.new"), window, cx, |_, cx| nav::new_project(None, cx));
            cards.push(div().when(busy, |card| card.opacity(0.5)).child(card).into_any_element());
        }
        for (kind, index) in order {
            cards.push(match kind {
                Kind::Agent => self.card(p, &projects[index], card_width, window, cx),
                Kind::Canvas => self.canvases.update(cx, |page, cx| page.project_card(index, card_width, window, cx)),
            });
        }
        if agent && !loaded && self.filter != Some(Kind::Canvas) {
            cards.extend((0..3usize).map(|index| paper::skeleton(("project-skeleton", index), card_width, p).into_any_element()));
        }
        let failures = [(agent_failed, Kind::Agent), (canvas_failed, Kind::Canvas)]
            .into_iter()
            .filter(|(failed, _)| *failed)
            .map(|(_, kind)| {
                let (id, label) = match kind {
                    Kind::Agent => ("projects-retry", "agent.projects.loadFailed"),
                    Kind::Canvas => ("canvas-retry", "canvas.projects.loadFailed"),
                };
                div()
                    .h_flex()
                    .items_center()
                    .mt(px(12.))
                    .gap(px(10.))
                    .text_color(p.secondary)
                    .t_body()
                    .child(kind.badge(p))
                    .child(t(label))
                    .child(crate::ui::button::outline(id, t("common.retry")).small().on_click(cx.listener(
                        move |this, _, _, cx| match kind {
                            Kind::Agent => this.store.update(cx, |store, cx| store.reload_projects(cx)),
                            Kind::Canvas => this.canvases.update(cx, |page, cx| page.reload(cx)),
                        },
                    )))
            })
            .collect::<Vec<_>>();
        let bar = div()
            .h_flex()
            .items_center()
            .gap(px(12.))
            .child(div().flex_1().min_w_0().truncate().t_display().child(t("desktop.home.recent")))
            .when(agent, |bar| bar.child(self.project_filter(cx)))
            .child(search("project-search", &self.query, 192., t("desktop.home.search"), window, cx));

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
                        div()
                            .w(px(area))
                            .mx_auto()
                            .v_flex()
                            .child(self.hero(agent, area, window, cx))
                            .child(div().mt(px(40.)).child(bar))
                            .children(failures)
                            .when(missing, |page| {
                                page.child(
                                    div()
                                        .mt(px(56.))
                                        .v_flex()
                                        .items_center()
                                        .gap(px(12.))
                                        .t_body()
                                        .text_color(p.tertiary)
                                        .child(icon("search", 24, p.tertiary))
                                        .child(t("desktop.home.noMatch")),
                                )
                            })
                            .child(div().mt(px(20.)).h_flex().items_start().flex_wrap().gap(px(paper::GAP)).children(cards)),
                    ),
                ),
            )
    }
}
