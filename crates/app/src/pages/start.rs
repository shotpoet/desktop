//! 起始页：新建项目的输入框、技能胶囊与项目列表；项目卡片可改名与删除

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState, SelectAll};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Project;

use super::composer::StartComposer;
use super::nav::OpenProject;
use super::widgets::{cover, date_medium};
use crate::i18n::{language, t, t_with};
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::dialog::{Confirm, confirm};
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView, show};
use crate::ui::popup::{Align, CellMap, Place, Side};
use crate::ui::{icon, tooltip};
use crate::workspace::chrome::{TITLE_BAR, window_controls, window_start};
use crate::workspace::layout::{Layout, SIDEBAR_WIDTH};

/// 项目网格：每格至少 280、间距 16 与 32；内容区最宽 1296
const CARD_MIN: f32 = 280.;
const GRID_GAP: f32 = 16.;
const GUTTER: f32 = 32.;

/// 页面登记后才有的打开项目回调，登记前为空
type Opener = Box<dyn Fn(&str, &mut App)>;
type SharedOpener = Rc<std::cell::RefCell<Option<Opener>>>;

pub struct StartPage {
    store: Entity<AppStore>,
    composer: Entity<StartComposer>,
    /// 技能行的横向滚动
    strip: ScrollHandle,
    /// 正在改名的项目与它的输入框
    editing: Option<(String, Entity<InputState>)>,
    /// 打开了选项菜单的项目
    menu: Option<(String, Entity<MenuView>)>,
    /// 各项目选项按钮的位置，菜单据此定位
    cells: CellMap,
    removing: Vec<String>,
    saving: bool,
    opener: SharedOpener,
}

impl StartPage {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let opener: SharedOpener = Rc::default();
        let shared = opener.clone();
        let open: OpenProject = Rc::new(move |key, cx| {
            if let Some(open) = shared.borrow().as_ref() {
                open(key, cx);
            }
        });
        let composer = cx.new(|cx| StartComposer::new(store.clone(), open, window, cx));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        store.update(cx, |store, cx| store.reload_projects(cx));

        Self {
            store,
            composer,
            strip: ScrollHandle::new(),
            editing: None,
            menu: None,
            cells: CellMap::default(),
            removing: Vec::new(),
            saving: false,
            opener,
        }
    }

    pub fn set_opener(&mut self, opener: Opener) {
        *self.opener.borrow_mut() = Some(opener);
    }

    fn open(&self, key: &str, cx: &mut App) {
        if let Some(open) = self.opener.borrow().as_ref() {
            open(key, cx);
        }
    }

    fn create(&mut self, cx: &mut Context<Self>) {
        let opener = self.opener.clone();

        self.store.update(cx, |store, cx| {
            store.create_blank_project(
                move |key, cx| {
                    if let Some(open) = opener.borrow().as_ref() {
                        open(key, cx);
                    }
                },
                cx,
            )
        });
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

    /// 封面：最近的至多四张产物，一张时铺满，两张并排，三张时第一张占左侧整列，四张为 2 x 2
    fn covers(&self, p: Palette, project: &Project, width: f32, height: f32, cx: &App) -> AnyElement {
        let images = self.store.read(cx).images.clone();
        let items: Vec<&str> = project.covers.iter().filter_map(|output| output.image.as_deref()).take(4).collect();

        if items.is_empty() {
            return div().size_full().flex().items_center().justify_center().child(icon("nav-agent", 20, p.tertiary)).into_any_element();
        }

        let gap = 2.;
        let half_w = (width - gap) / 2.;
        let half_h = (height - gap) / 2.;
        let tile =
            |index: usize, w: f32, h: f32| div().w(px(w)).h(px(h)).flex_none().overflow_hidden().child(cover(&images, Some(items[index])));

        match items.len() {
            1 => tile(0, width, height).into_any_element(),
            2 => div().h_flex().gap(px(gap)).child(tile(0, half_w, height)).child(tile(1, half_w, height)).into_any_element(),
            3 => div()
                .h_flex()
                .gap(px(gap))
                .child(tile(0, half_w, height))
                .child(div().v_flex().gap(px(gap)).child(tile(1, half_w, half_h)).child(tile(2, half_w, half_h)))
                .into_any_element(),
            _ => div()
                .h_flex()
                .gap(px(gap))
                .child(div().v_flex().gap(px(gap)).child(tile(0, half_w, half_h)).child(tile(2, half_w, half_h)))
                .child(div().v_flex().gap(px(gap)).child(tile(1, half_w, half_h)).child(tile(3, half_w, half_h)))
                .into_any_element(),
        }
    }

    fn card(
        &self,
        p: Palette,
        project: &Project,
        width: f32,
        window_height: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let _ = window_height;
        let height = (width * 9. / 16.).round();
        let key = project.key.clone();
        let removing = self.removing.contains(&project.key);
        let has_image = project.covers.iter().any(|output| output.image.is_some());
        let editing = self.editing.as_ref().filter(|(editing, _)| *editing == project.key).map(|(_, state)| state.clone());
        let menu_open = self.menu.as_ref().is_some_and(|(key, _)| *key == project.key);
        let cell = self.cells.get(&project.key);
        let group = SharedString::from(format!("card-name-{}", project.key));
        let name = project.name.clone();
        let date = t_with("agent.projects.updated", &[("date", date_medium(&project.updated_at))]);

        let title = match editing {
            Some(state) => div()
                .h(px(20.))
                .w_full()
                .border_b_1()
                .border_color(p.border)
                .on_key_down(cx.listener({
                    let key = key.clone();
                    move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            this.editing = None;
                            let _ = &key;
                            cx.notify();
                        }
                    }
                }))
                .child(
                    div().mx(px(-10.)).h(px(20.)).flex().items_center().child(
                        div()
                            .h(px(32.))
                            .flex_none()
                            .w_full()
                            .child(Input::new(&state).appearance(false).bordered(false).aria_label(t("agent.projects.name"))),
                    ),
                )
                .into_any_element(),
            None => div()
                .id(SharedString::from(format!("rename-{}", project.key)))
                .group(group.clone())
                .h(px(20.))
                .max_w_full()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .t_body()
                .cursor_pointer()
                .child(div().min_w_0().truncate().child(name.clone()))
                .child(div().opacity(0.).group_hover(group, |i| i.opacity(1.)).child(icon("edit", 16, p.secondary)))
                .on_click(cx.listener({
                    let key = key.clone();
                    let name = name.clone();
                    move |this, _, window, cx| this.start_rename(&key, &name, window, cx)
                }))
                .into_any_element(),
        };

        let menu_button = div()
            .relative()
            .flex_none()
            .child(
                div()
                    .id(SharedString::from(format!("options-{}", project.key)))
                    .relative()
                    .mt(px(-2.))
                    .size(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .when(menu_open, |b| b.bg(p.surface_hover))
                    .hover(|b| b.bg(p.surface_hover))
                    .child(cell.track())
                    .child(icon("menu", 16, p.secondary))
                    .on_click(cx.listener({
                        let project = project.clone();
                        move |this, _, _, cx| {
                            if this.menu.as_ref().is_some_and(|(key, _)| *key == project.key) {
                                this.menu = None;
                                cx.notify();
                            } else {
                                this.open_menu(&project, cx);
                            }
                        }
                    })),
            )
            .when_some(self.menu.as_ref().filter(|(key, _)| *key == project.key).map(|(_, view)| view.clone()), |holder, view| {
                let page = cx.entity().downgrade();

                holder.child(show(window, cx, &view, cell.get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        this.menu = None;
                        cx.notify();
                    });
                }))
            });

        div()
            .id(SharedString::from(format!("project-card-{}", project.key)))
            .v_flex()
            .w(px(width))
            .flex_none()
            .when(removing, |card| card.opacity(0.4))
            .child(
                div()
                    .id(SharedString::from(format!("cover-{}", project.key)))
                    .w(px(width))
                    .h(px(height))
                    .overflow_hidden()
                    .rounded(px(16.))
                    .bg(if has_image { p.surface } else { p.surface_hover })
                    .cursor_pointer()
                    .hover(|cover| cover.shadow(p.popover()))
                    .child(self.covers(p, project, width, height, cx))
                    .on_click(cx.listener({
                        let key = key.clone();
                        move |this, _, _, cx| this.open(&key, cx)
                    })),
            )
            .child(
                div()
                    .mt(px(12.))
                    .h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(title)
                            .child(div().mt(px(2.)).truncate().t_caption().text_color(p.tertiary).child(date)),
                    )
                    .child(menu_button),
            )
    }

    fn new_card(&self, p: Palette, width: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let creating = self.store.read(cx).start.creating;
        let height = (width * 9. / 16.).round();

        div()
            .id("project-new")
            .group("project-new")
            .v_flex()
            .items_start()
            .gap(px(12.))
            .w(px(width))
            .flex_none()
            .t_body()
            .cursor_pointer()
            .child(
                div()
                    .w(px(width))
                    .h(px(height))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(16.))
                    .bg(p.surface_hover)
                    .group_hover("project-new", |tile| tile.bg(p.surface_pressed))
                    .when(creating, |tile| tile.opacity(0.6))
                    .child(icon("plus", 20, p.secondary).size(px(24.))),
            )
            .child(t("agent.projects.new"))
            .on_click(cx.listener(|this, _, _, cx| this.create(cx)))
    }

    fn skills(&self, p: Palette, width: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let skills = self.store.read(cx).start.skills.clone();
        if skills.is_empty() {
            return None;
        }

        let offset = self.strip.offset().x;
        let max = self.strip.max_offset().x;
        let start = offset < px(-0.5);
        let end = max > px(0.5) && offset > -max + px(0.5);
        let visible = f32::from(self.strip.bounds().size.width).max(width);

        let edge = |side_end: bool, shown: bool, id: &'static str, cx: &mut Context<Self>| {
            let direction = if side_end { 1. } else { -1. };

            div()
                .absolute()
                .top_0()
                .bottom_0()
                .w(px(76.))
                .when(side_end, |e| e.right_0().justify_end())
                .when(!side_end, |e| e.left_0())
                .flex()
                .items_center()
                .when(!shown, |e| e.invisible())
                .bg(linear_gradient(
                    if side_end { 270. } else { 90. },
                    linear_color_stop(p.background, 0.37),
                    linear_color_stop(p.background.opacity(0.), 1.),
                ))
                .child(
                    div()
                        .id(id)
                        .size(px(36.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.surface)
                        .shadow(super::widgets::ring(p))
                        .cursor_pointer()
                        .hover(|b| b.bg(p.surface_hover))
                        .tooltip(tooltip::text(t(if side_end { "agent.storyboard.scrollForward" } else { "agent.storyboard.scrollBack" })))
                        .child(icon(if side_end { "chevron-right" } else { "chevron-left" }, 20, p.primary))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut offset = this.strip.offset();
                            let max = this.strip.max_offset().x;
                            offset.x = (offset.x - px(direction * visible * 0.8)).clamp(-max, px(0.));
                            this.strip.set_offset(offset);
                            cx.notify();
                        })),
                )
        };

        Some(
            div()
                .relative()
                .mt(px(16.))
                .w_full()
                .child(
                    div()
                        .id("skills-strip")
                        .track_scroll(&self.strip)
                        .w_full()
                        .h_flex()
                        .gap(px(8.))
                        .p(px(1.))
                        .overflow_x_scroll()
                        .children(skills.into_iter().map(|skill| {
                            let key = skill.key.clone();
                            let chip = div()
                                .id(SharedString::from(format!("skill-{}", skill.key)))
                                .h(px(36.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .px(px(16.))
                                .rounded_full()
                                .bg(p.surface)
                                .shadow(super::widgets::ring(p))
                                .t_body()
                                .whitespace_nowrap()
                                .cursor_pointer()
                                .hover(|chip| chip.bg(p.surface_hover))
                                .child(skill.name.clone())
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    let key = key.clone();
                                    this.composer.update(cx, |composer, cx| composer.pick_skill(&key, window, cx));
                                }));

                            if skill.description.is_empty() {
                                chip.into_any_element()
                            } else {
                                chip.tooltip(tooltip::text(skill.description.clone())).into_any_element()
                            }
                        })),
                )
                .child(edge(false, start, "skills-back", cx))
                .child(edge(true, end, "skills-forward", cx))
                .into_any_element(),
        )
    }

    fn title(&self, p: Palette) -> impl IntoElement {
        let marker = "\u{0}";
        let text = t_with("agent.start.title", &[("accent", marker.to_owned())]);
        let accent = t("agent.start.titleAccent");
        let upper = |text: &str| {
            if language() == crate::i18n::Language::En || language() == crate::i18n::Language::Es {
                text.to_uppercase()
            } else {
                text.to_owned()
            }
        };
        let mut pieces = text.split(marker);
        let before = pieces.next().unwrap_or_default().to_owned();
        let after = pieces.next().unwrap_or_default().to_owned();

        div()
            .h_flex()
            .flex_wrap()
            .justify_center()
            .mt(px(2.))
            .font_family("Times New Roman")
            .text_size(px(36.))
            .line_height(px(44.))
            .font_weight(FontWeight::BOLD)
            .text_color(p.primary)
            .child(upper(&before))
            .child(div().text_color(p.accent).child(upper(&accent)))
            .child(upper(&after))
    }
}

impl Render for StartPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let layout = Layout::get(cx);
        let (projects, loaded, failed) = {
            let store = self.store.read(cx);
            (store.projects.clone(), store.start.loaded, store.start.failed)
        };
        let rail = if layout.sidebar_collapsed { 0. } else { SIDEBAR_WIDTH };
        let area = (f32::from(window.viewport_size().width) - rail - GUTTER * 2.).clamp(280., 1296.);
        let columns = (((area + GRID_GAP) / (CARD_MIN + GRID_GAP)).floor() as usize).max(1);
        let card_width = ((area - GRID_GAP * (columns as f32 - 1.)) / columns as f32).floor();
        let height = f32::from(window.viewport_size().height);

        let grid: AnyElement = if !loaded || (failed && projects.is_empty()) {
            if failed {
                div()
                    .mt(px(48.))
                    .v_flex()
                    .items_center()
                    .gap(px(16.))
                    .text_center()
                    .child(div().t_lead().text_color(p.secondary).child(t("agent.projects.loadFailed")))
                    .child(
                        div()
                            .id("projects-retry")
                            .h(px(36.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(p.surface_hover)
                            .t_body_strong()
                            .cursor_pointer()
                            .hover(|b| b.bg(p.surface_pressed))
                            .child(t("common.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.reload_projects(cx)))),
                    )
                    .into_any_element()
            } else {
                div()
                    .h_flex()
                    .flex_wrap()
                    .gap_x(px(GRID_GAP))
                    .gap_y(px(32.))
                    .children((0..4).map(|_| {
                        div()
                            .v_flex()
                            .w(px(card_width))
                            .child(div().w(px(card_width)).h(px((card_width * 9. / 16.).round())).rounded(px(16.)).bg(p.surface_hover))
                            .child(div().mt(px(12.)).h(px(20.)).w(px(card_width * 0.4)).rounded_full().bg(p.surface_hover))
                    }))
                    .into_any_element()
            }
        } else {
            let mut cards: Vec<AnyElement> = vec![self.new_card(p, card_width, cx).into_any_element()];
            cards.extend(projects.iter().map(|project| self.card(p, project, card_width, height, window, cx).into_any_element()));

            div().h_flex().items_start().flex_wrap().gap_x(px(GRID_GAP)).gap_y(px(32.)).children(cards).into_any_element()
        };

        div()
            .id("start-page")
            .v_flex()
            .size_full()
            .bg(p.background)
            .child(
                div()
                    .h(px(TITLE_BAR))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .px(px(12.))
                    .bg(p.background)
                    .window_control_area(WindowControlArea::Drag)
                    .children(window_start(cx))
                    .child(div().flex_1())
                    .when(crate::workspace::chrome::WINDOW_CONTROLS > 0., |header| header.child(window_controls())),
            )
            .child(
                div().id("start-scroll").flex_1().min_h_0().overflow_y_scroll().child(
                    div()
                        .v_flex()
                        .px(px(GUTTER))
                        .pt(px(120.))
                        .pb(px(48.))
                        .child(
                            div()
                                .v_flex()
                                .items_center()
                                .mx_auto()
                                .w_full()
                                .max_w(px(768.))
                                .child(self.title(p))
                                .child(div().mt(px(32.)).w_full().child(self.composer.clone()))
                                .children(self.skills(p, 768., cx)),
                        )
                        .child(
                            div()
                                .mx_auto()
                                .mt(px(60.))
                                .w_full()
                                .max_w(px(1296.))
                                .child(div().t_heading().child(t("agent.start.myProjects")))
                                .child(div().mt(px(16.)).child(grid)),
                        ),
                ),
            )
    }
}
