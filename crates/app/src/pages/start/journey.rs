//! 首页右栏：创作历程统计项目与生成数量，片场提醒列出近期失败的生成

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::library::MediaKind;

use crate::chat::time::{now_millis, parse_millis};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::pages::cards::ProjectCards;
use crate::pages::nav;
use crate::pages::widgets::when;
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::menu::{Entry, Item, MenuEvent, MenuView, show};
use crate::ui::motion::{enter, tween_int};
use crate::ui::popup::{Align, BoundsCell, Place, Side};
use crate::ui::tabs::{Art, empty};

const DAY: i64 = 86_400_000;
/// 统计的时间范围：天数与文案
const RANGES: [(i64, &str); 3] = [(365, "desktop.home.year"), (30, "desktop.home.month"), (7, "desktop.home.week")];
/// 提醒覆盖的天数与最多条数
const RECENT: i64 = 7;
const MOST: usize = 5;

pub struct Journey {
    store: Entity<AppStore>,
    cards: Entity<ProjectCards>,
    range: usize,
    menu: Option<Entity<MenuView>>,
    cell: BoundsCell,
}

/// 同一项目近期失败的生成
struct Reminder {
    project: Option<(String, String)>,
    count: usize,
    at: String,
    cover: Option<String>,
}

impl Journey {
    pub fn new(store: Entity<AppStore>, cards: Entity<ProjectCards>, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.observe(&cards, |_, _, cx| cx.notify()).detach();

        Self { store, cards, range: 0, menu: None, cell: BoundsCell::default() }
    }

    fn figures(&self, cx: &App) -> [i64; 3] {
        let since = now_millis() - RANGES[self.range].0 * DAY;
        let store = self.store.read(cx);
        let recent = |value: &str| parse_millis(value).is_some_and(|at| at >= since);
        let agents = store.projects.iter().filter(|project| recent(&project.updated_at)).count();
        let canvases = self.cards.read(cx).canvases().read(cx).projects().iter().filter(|project| project.updated_at >= since).count();
        let made = |kind: MediaKind| {
            store
                .library
                .generations
                .iter()
                .filter(|generation| recent(&generation.created_at))
                .flat_map(|generation| &generation.outputs)
                .filter(|output| output.kind == kind && output.status == "succeeded" && output.deleted_at.is_none())
                .count()
        };

        [agents + canvases, made(MediaKind::Image), made(MediaKind::Video)].map(|count| count as i64)
    }

    fn reminders(&self, cx: &App) -> Vec<Reminder> {
        let since = now_millis() - RECENT * DAY;
        let store = self.store.read(cx);
        let mut list: Vec<Reminder> = Vec::new();
        for generation in store.library.generations.iter() {
            let failed = generation.outputs.iter().filter(|output| output.status == "failed").count();
            if failed == 0 || parse_millis(&generation.created_at).is_none_or(|at| at < since) {
                continue;
            }
            let project = generation.agent.as_ref().map(|project| (project.key.clone(), project.name.clone()));
            match list.iter_mut().find(|item| item.project == project) {
                Some(item) => item.count += failed,
                None => {
                    let cover = project
                        .as_ref()
                        .and_then(|(key, _)| store.projects.iter().find(|item| item.key == *key))
                        .and_then(|item| item.covers.iter().find_map(|output| output.image.clone()));
                    list.push(Reminder { project, count: failed, at: generation.created_at.clone(), cover });
                }
            }
        }
        list.truncate(MOST);

        list
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            return cx.notify();
        }
        let entries = RANGES
            .iter()
            .enumerate()
            .map(|(index, (_, label))| {
                let page = cx.weak_entity();
                Entry::Item(
                    Item::new(t(label), move |_, cx| {
                        let _ = page.update(cx, |this, cx| {
                            this.range = index;
                            cx.notify();
                        });
                    })
                    .checked(index == self.range),
                )
            })
            .collect();
        let view = cx.new(|_| MenuView::new(entries, 160.));
        cx.subscribe(&view, |this, _, _: &MenuEvent, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some(view);
        cx.notify();
    }

    fn reminder(&self, p: Palette, index: usize, item: &Reminder, last: bool, cx: &App) -> AnyElement {
        let image = item.cover.as_deref().and_then(|path| match self.store.read(cx).images.get(path) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        });
        let key = item.project.as_ref().map(|(key, _)| key.clone());
        let name = item.project.as_ref().map_or_else(|| t("desktop.home.standalone"), |(_, name)| name.clone());

        div()
            .id(("reminder", index))
            .group("reminder")
            .relative()
            .h(px(73.))
            .mx(px(1.))
            .px(px(11.))
            .h_flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .hover(|row| row.bg(p.alpha1))
            .when(index == 0, |row| row.rounded_t(px(15.)))
            .when(last, |row| row.rounded_b(px(15.)))
            .child(
                div()
                    .relative()
                    .size(px(48.))
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.surface_hover)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(match image {
                        Some(image) => {
                            img(ImageSource::Image(image)).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover).into_any_element()
                        }
                        None => icon("clapper", 20, p.tertiary).into_any_element(),
                    })
                    .child(div().absolute().inset_0().rounded(px(8.)).border_1().border_color(rgba(0x24190226))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(p.primary)
                            .child(
                                div()
                                    .truncate()
                                    .t_body()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(t_with("desktop.home.failedTasks", &[("count", item.count.to_string())])),
                            )
                            .child(icon("chevron-right", 16, p.primary)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(p.primary)
                            .child(format!("{name} · {}", when(&item.at))),
                    ),
            )
            .when(!last, |row| row.child(dashes(p).absolute().left(px(11.)).right(px(11.)).bottom_0().h(px(1.))))
            .on_click(move |_, _, cx| match &key {
                Some(key) => nav::go_project(key, cx),
                None => nav::go_page(2, cx),
            })
            .into_any_element()
    }
}

/// 虚线，按元素的长边绘制
fn dashes(p: Palette) -> Canvas<()> {
    let color = if p.dark { p.border_strong } else { p.border };

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut line = PathBuilder::stroke(px(1.)).dash_array(&[px(3.), px(3.)]);
            let middle = bounds.center();
            if bounds.size.width > bounds.size.height {
                line.move_to(point(bounds.left(), middle.y));
                line.line_to(point(bounds.right(), middle.y));
            } else {
                line.move_to(point(middle.x, bounds.top()));
                line.line_to(point(middle.x, bounds.bottom()));
            }
            if let Ok(path) = line.build() {
                window.paint_path(path, color);
            }
        },
    )
}

impl Render for Journey {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let figures = self.figures(cx);
        let loaded = self.store.read(cx).library.loaded;
        let reminders = self.reminders(cx);
        let covers = reminders.iter().filter_map(|item| item.cover.clone()).filter(|path| self.store.read(cx).images.get(path).is_none());
        let covers = covers.collect::<Vec<_>>();
        if !covers.is_empty() {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |store, cx| store.prefetch_paths(covers, cx)));
        }
        let total: usize = reminders.iter().map(|item| item.count).sum();
        let panel = || div().rounded(px(16.)).bg(p.panel()).border_1().border_color(p.panel_border());
        let title = |label: &str| div().h(px(36.)).h_flex().items_center().child(div().t_display().child(t(label)));
        let overlay = self.menu.clone().map(|view| {
            let page = cx.weak_entity();
            show(window, cx, &view, self.cell.get(), Place::new(Side::Below, Align::End, 4.), move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        });
        let columns =
            ["desktop.home.projects", "desktop.home.images", "desktop.home.videos"].into_iter().enumerate().map(|(index, label)| {
                let value = tween_int(window, ["journey-projects", "journey-images", "journey-videos"][index], figures[index]);

                div()
                    .relative()
                    .flex_1()
                    .v_flex()
                    .items_center()
                    .gap(px(4.))
                    .pt(px(15.))
                    .child(div().text_size(px(12.)).line_height(px(16.)).child(t(label)))
                    .child(div().t_figure().child(if loaded || index == 0 { value.to_string() } else { "–".into() }))
                    .when(index > 0, |cell| cell.child(dashes(p).absolute().left_0().top(px(15.)).bottom(px(15.)).w(px(1.))))
            });

        div()
            .v_flex()
            .text_color(p.primary)
            .child(
                title("desktop.home.journey").justify_between().child(
                    div()
                        .id("journey-range")
                        .relative()
                        .h(px(28.))
                        .pl(px(8.))
                        .pr(px(4.))
                        .mr(px(-4.))
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(8.))
                        .t_body()
                        .text_color(p.secondary)
                        .cursor_pointer()
                        .hover(|button| button.bg(p.surface_hover))
                        .child(self.cell.track())
                        .child(t(RANGES[self.range].1))
                        .child(icon("chevron-down", 16, p.secondary))
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx)))
                        .children(overlay),
                ),
            )
            .child(panel().mt(px(14.)).h(px(84.)).h_flex().items_stretch().children(columns))
            .child(title("desktop.home.reminders").mt(px(26.)).gap(px(8.)).when(total > 0, |title| {
                title.child(
                    div()
                        .h(px(20.))
                        .min_w(px(24.))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(p.accent)
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(0xFAF8F3))
                        .child(total.to_string()),
                )
            }))
            .map(|column| {
                if reminders.is_empty() {
                    return column.when(loaded, |column| {
                        column.child(enter(
                            "journey-calm",
                            2,
                            div().mt(px(35.)).flex().justify_center().child(empty(Art::Coffee, t("desktop.home.calm"), cx)),
                        ))
                    });
                }
                let last = reminders.len() - 1;
                column.child(
                    panel()
                        .mt(px(14.))
                        .v_flex()
                        .children(reminders.iter().enumerate().map(|(index, item)| self.reminder(p, index, item, index == last, cx))),
                )
            })
    }
}
