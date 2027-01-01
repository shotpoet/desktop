//! 影视指导的素材库弹窗：推荐或官方内容与最近使用，支持搜索、筛选与多选

use gpui_kit::component::input::{InputEvent, InputState};

use super::guide::{EFFECTS, PALETTES, ROLES, Topic};
use super::*;
use crate::pages::widgets::cover;
use crate::ui::menu;
use crate::ui::motion::enter;
use crate::ui::paper::pulse;
use crate::ui::picker::{GAP, INSET, Sheet, Tile, dropdown, sunken_search};
use crate::ui::popup::CellMap;
use crate::ui::wash::Wash as _;

const EFFECT_KINDS: [&str; 4] = ["light", "particle", "dream", "material"];
const ROLE_TAGS: [(&str, &[&str]); 3] =
    [("gender", &["female", "male"]), ("age", &["young", "middle", "senior"]), ("region", &["eastAsia", "africa", "middleEast", "europe"])];
/// 最近使用的时间范围，单位为天，0 为不限
const PERIODS: [(i64, &str); 3] = [(7, "week"), (30, "month"), (0, "ever")];

/// 确认后的名称，清空选择时为空
pub(super) struct Picked(pub(super) Vec<String>);

#[derive(Clone)]
struct Entry {
    /// 最近使用记录的标识
    id: String,
    name: String,
    note: Option<String>,
    image: Option<String>,
    colors: Option<[u32; 5]>,
    tags: Vec<&'static str>,
}

/// 弹窗与图片格的尺寸
struct Shape {
    width: f32,
    height: f32,
    columns: usize,
    ratio: f32,
}

pub(in crate::canvas) struct Library {
    store: Entity<AppStore>,
    topic: Topic,
    picked: Vec<String>,
    recent: Vec<(String, i64)>,
    /// 官方内容的名称在图片下方，可筛选
    official: bool,
    tab: usize,
    query: Entity<InputState>,
    focus: FocusHandle,
    /// 各筛选项当前的值，空为不限
    filters: [&'static str; 3],
    sorted: bool,
    period: i64,
    cells: CellMap,
    menu: Option<(BoundsCell, Entity<MenuView>, Subscription)>,
}

impl EventEmitter<Picked> for Library {}
impl EventEmitter<DismissEvent> for Library {}

impl Library {
    pub(super) fn new(
        store: Entity<AppStore>,
        topic: Topic,
        picked: Vec<String>,
        recent: Vec<(String, i64)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let official = matches!(topic, Topic::Role | Topic::Effect | Topic::Camera);
        let hint = t_with(if official { "desktop.guide.searchName" } else { "desktop.guide.search" }, &[("topic", topic.shelf())]);
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        if topic == Topic::Style {
            store.update(cx, |store, cx| store.load_styles(false, cx));
        }
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self {
            store,
            topic,
            picked,
            recent,
            official,
            tab: 0,
            query,
            focus,
            filters: [""; 3],
            sorted: false,
            period: 30,
            cells: CellMap::default(),
            menu: None,
        }
    }

    fn shape(&self) -> Shape {
        match self.topic {
            Topic::Role => Shape { width: 1024., height: 760., columns: 6, ratio: 270. / 152. },
            Topic::Effect => Shape { width: 1024., height: 760., columns: 6, ratio: 1. },
            Topic::Camera => Shape { width: 784., height: 804., columns: 4, ratio: 1. },
            _ => Shape { width: 960., height: 738., columns: 3, ratio: 0.5625 },
        }
    }

    fn accept(&mut self, cx: &mut Context<Self>) {
        cx.emit(Picked(self.picked.clone()));
        cx.emit(DismissEvent);
    }

    fn toggle(&mut self, name: &str, cx: &mut Context<Self>) {
        match self.picked.iter().position(|other| other == name) {
            Some(index) => drop(self.picked.remove(index)),
            None => {
                if !self.topic.multiple() {
                    self.picked.clear();
                }
                self.picked.push(name.to_owned());
            }
        }
        cx.notify();
    }

    fn entries(&self, cx: &App) -> Vec<Entry> {
        let topic = self.topic;
        let mut entries: Vec<_> = if topic == Topic::Style {
            let styles = self.store.read(cx).start.styles.iter().flatten();
            styles
                .map(|style| Entry {
                    id: style.name.clone(),
                    name: style.name.clone(),
                    note: None,
                    image: (!style.cover.is_empty()).then(|| style.cover.clone()),
                    colors: None,
                    tags: vec![],
                })
                .collect()
        } else {
            let tags = |key: &str| match topic {
                Topic::Effect => EFFECTS.iter().filter(|(other, _)| *other == key).map(|(_, kind)| *kind).collect(),
                Topic::Role => ROLES.iter().filter(|(other, _)| *other == key).flat_map(|(_, tags)| *tags).collect(),
                _ => vec![],
            };
            topic
                .keys()
                .into_iter()
                .map(|key| Entry {
                    id: key.to_owned(),
                    name: topic.name(key),
                    note: topic.note(key),
                    image: topic.art(key),
                    colors: PALETTES.iter().find(|(other, _)| topic == Topic::Palette && *other == key).map(|(_, colors)| *colors),
                    tags: tags(key),
                })
                .collect()
        };
        if self.tab == 1 {
            let since = if self.topic.multiple() && self.period > 0 { chrono::Utc::now().timestamp() - self.period * 86_400 } else { 0 };
            let recent = self.recent.iter().filter(|(_, at)| *at >= since);
            return recent.filter_map(|(id, _)| entries.iter().find(|entry| entry.id == *id).cloned()).collect();
        }
        entries.retain(|entry| self.filters.iter().all(|tag| tag.is_empty() || entry.tags.contains(tag)));
        if self.sorted {
            entries.sort_by(|a, b| a.name.cmp(&b.name));
        }
        entries
    }

    fn open_menu(&mut self, at: BoundsCell, entries: Vec<menu::Entry>, width: f32, window: &mut Window, cx: &mut Context<Self>) {
        let view = cx.new(|_| MenuView::new(entries, width));
        let closed = cx.subscribe_in(&view, window, |this, _, _, window, cx| {
            this.menu = None;
            this.focus.focus(window, cx);
            cx.notify();
        });
        self.menu = Some((at, view, closed));
        cx.notify();
    }

    fn choice(&self, label: String, checked: bool, cx: &Context<Self>, apply: impl Fn(&mut Self) + 'static) -> menu::Entry {
        let page = cx.weak_entity();
        menu::Entry::Item(
            menu::Item::new(label, move |_, cx| {
                let _ = page.update(cx, |this, cx| {
                    apply(this);
                    cx.notify();
                });
            })
            .checked(checked),
        )
    }

    /// 搜索框左侧的筛选
    fn filter_bar(&self, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let field = |id: &'static str, label: String, build: fn(&Self, &Context<Self>) -> Vec<menu::Entry>| {
            let at = self.cells.get(id);
            let bounds = at.clone();
            dropdown(id, label, p)
                .child(at.track())
                .on_click(cx.listener(move |this, _, window, cx| {
                    let entries = build(this, cx);
                    this.open_menu(bounds.clone(), entries, 176., window, cx);
                }))
                .into_any_element()
        };
        let tag = |value: &str| t(&format!("desktop.guide.tags.{value}"));
        if self.tab == 1 && self.topic.multiple() {
            let name = PERIODS.iter().find(|(days, _)| *days == self.period).map_or("ever", |(_, name)| *name);
            let list = |this: &Self, cx: &Context<Self>| {
                PERIODS
                    .iter()
                    .map(|&(days, name)| {
                        this.choice(t(&format!("desktop.guide.tags.{name}")), this.period == days, cx, move |this| this.period = days)
                    })
                    .collect()
            };
            return vec![
                field("guide-period", tag(name), list),
                div().flex_none().t_caption().text_color(p.secondary).child(t("desktop.guide.byTime")).into_any_element(),
            ];
        }
        fn tags(this: &Library, cx: &Context<Library>, slot: usize, all: &str, values: &'static [&'static str]) -> Vec<menu::Entry> {
            let mut entries = vec![this.choice(t(all), this.filters[slot].is_empty(), cx, move |this| this.filters[slot] = "")];
            entries.extend(values.iter().map(|&value| {
                this.choice(t(&format!("desktop.guide.tags.{value}")), this.filters[slot] == value, cx, move |this| {
                    this.filters[slot] = value
                })
            }));
            entries
        }
        let shown = |slot: usize, empty: &str| {
            let value = self.filters[slot];
            if value.is_empty() { tag(empty) } else { tag(value) }
        };
        match self.topic {
            Topic::Effect => vec![
                field("guide-kind", shown(0, "allEffects"), |this, cx| tags(this, cx, 0, "desktop.guide.tags.allEffects", &EFFECT_KINDS)),
                field("guide-sort", tag(if self.sorted { "byName" } else { "byPick" }), |this, cx| {
                    vec![
                        this.choice(t("desktop.guide.tags.byPick"), !this.sorted, cx, |this| this.sorted = false),
                        this.choice(t("desktop.guide.tags.byName"), this.sorted, cx, |this| this.sorted = true),
                    ]
                }),
            ],
            Topic::Role => vec![
                field("guide-gender", shown(0, ROLE_TAGS[0].0), |this, cx| tags(this, cx, 0, "desktop.guide.tags.any", ROLE_TAGS[0].1)),
                field("guide-age", shown(1, ROLE_TAGS[1].0), |this, cx| tags(this, cx, 1, "desktop.guide.tags.any", ROLE_TAGS[1].1)),
                field("guide-region", shown(2, ROLE_TAGS[2].0), |this, cx| tags(this, cx, 2, "desktop.guide.tags.any", ROLE_TAGS[2].1)),
            ],
            _ => vec![],
        }
    }

    /// 特效左上角的更多按钮：单独应用与复制提示词
    fn more(&self, name: &str, p: Palette, cx: &Context<Self>) -> AnyElement {
        let at = self.cells.get(name);
        let bounds = at.clone();
        let name = name.to_owned();
        div()
            .id(SharedString::from(format!("guide-more-{name}")))
            .relative()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .bg(rgb(0x34332F))
            .cursor_pointer()
            .wash(rgb(0x4A4842))
            .child(at.track())
            .child(icon("more", 16, p.on_image))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                let (page, only) = (cx.weak_entity(), name.clone());
                let line = this.topic.line(std::slice::from_ref(&name));
                let entries = vec![
                    menu::Entry::Item(menu::Item::new(t("desktop.guide.only"), move |_, cx| {
                        let _ = page.update(cx, |this, cx| {
                            this.picked = vec![only.clone()];
                            this.accept(cx);
                        });
                    })),
                    menu::Entry::Item(menu::Item::new(t("desktop.guide.copy"), move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(line.clone()));
                        toast::show(cx, t("common.copied"), true);
                    })),
                ];
                this.open_menu(bounds.clone(), entries, 168., window, cx);
            }))
            .into_any_element()
    }

    fn message(&self, text: &str, p: Palette) -> Div {
        div().pt(px(120.)).flex().justify_center().t_body().text_color(p.tertiary).child(t(text))
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (topic, official, shape) = (self.topic, self.official, self.shape());
        let styled = topic == Topic::Style;
        let (loading, failed, images) = {
            let store = self.store.read(cx);
            (styled && store.start.styles.is_none(), store.start.styles_failed, store.images.clone())
        };
        let keyword = self.query.read(cx).value().trim().to_lowercase();
        let entries = self.entries(cx);
        let blank = self.tab == 1 && self.recent.is_empty();
        let shown: Vec<_> =
            entries.into_iter().filter(|entry| keyword.is_empty() || entry.name.to_lowercase().contains(&keyword)).collect();
        let width = Sheet::width(window, shape.width);
        let columns = shape.columns as f32;
        let cell = ((width - INSET * 2. - GAP * (columns - 1.)) / columns * 50.).floor() / 50.;
        let size = (cell, (cell * shape.ratio).round());
        let grid = || {
            let rows = if topic == Topic::Effect { 12. } else { GAP };
            div().h_flex().items_start().flex_wrap().gap_x(px(GAP)).gap_y(px(rows))
        };
        let body = if loading && failed {
            div()
                .v_flex()
                .items_center()
                .gap(px(16.))
                .child(self.message("agent.styles.loadFailed", p))
                .child(
                    button::outline("guide-retry", t("common.retry"))
                        .wide()
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.load_styles(true, cx)))),
                )
                .into_any_element()
        } else if loading {
            grid()
                .children(
                    (0..9usize).map(|index| {
                        pulse(("guide-skeleton", index), div().w(px(size.0)).h(px(size.1)).rounded(px(12.)).bg(p.surface_hover))
                    }),
                )
                .into_any_element()
        } else if shown.is_empty() {
            self.message(if blank { "desktop.guide.noRecent" } else { "desktop.guide.none" }, p).into_any_element()
        } else {
            let tab = self.tab;
            let tiles = shown
                .into_iter()
                .enumerate()
                .map(|(index, entry)| {
                    let Entry { name, note, image, colors, .. } = entry;
                    let picture = match image {
                        Some(path) if !styled => {
                            img(path).w(px(size.0)).h(px(size.1)).rounded(px(12.)).object_fit(ObjectFit::Cover).into_any_element()
                        }
                        other => cover(&images, other.as_deref()).into_any_element(),
                    };
                    let page = cx.weak_entity();
                    let mut tile = Tile::new(format!("guide-{}-{name}", topic.id()), size, picture).selected(self.picked.contains(&name));
                    tile = match topic {
                        Topic::Role => tile.title(name.clone(), note, 12.),
                        Topic::Effect => tile.title(name.clone(), None, 12.).corner(self.more(&name, p, cx)),
                        Topic::Camera => tile.title(name.clone(), None, 8.).badge(Some(
                            div().size(px(24.)).flex().items_center().justify_center().rounded_full().bg(rgba(0x00000099)).child(icon(
                                "play-line",
                                16,
                                p.on_image,
                            )),
                        )),
                        _ => tile.caption(name.clone()).swatches(colors),
                    };
                    let tile = tile.show(window, cx, move |clicks, _, cx| {
                        let _ = page.update(cx, |this, cx| {
                            if clicks > 1 && !this.topic.multiple() {
                                this.picked = vec![name.clone()];
                                return this.accept(cx);
                            }
                            this.toggle(&name, cx);
                        });
                    });
                    enter(("guide-tile", tab * 1000 + index), index / shape.columns, tile)
                })
                .collect::<Vec<_>>();
            grid().children(tiles).into_any_element()
        };
        let (tab, close, accept) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let first = t_with(if official { "desktop.guide.official" } else { "desktop.guide.recommended" }, &[("topic", topic.shelf())]);
        let status = match self.picked.len() {
            0 => String::new(),
            count if topic.multiple() => t_with("desktop.assets.picked", &[("count", count.to_string())]),
            _ if official => t_with("desktop.guide.chosen", &[("name", self.picked[0].clone())]),
            _ => self.picked[0].clone(),
        };
        let mut bar = self.filter_bar(p, cx);
        let narrow = (!bar.is_empty()).then(|| {
            bar.push(div().flex_1().into_any_element());
            240.
        });
        bar.push(sunken_search("guide-search", &self.query, narrow, p).into_any_element());
        let ok = if official { t(&format!("desktop.guide.{}.apply", topic.id())) } else { t("common.confirm") };
        let ready = topic != Topic::Role || !self.picked.is_empty();
        let sheet = Sheet::new((width, shape.height), self.focus.clone(), body, move |_, cx| {
            let _ = close.update(cx, |_, cx| cx.emit(DismissEvent));
        })
        .tall(official)
        .tabs(vec![first, t("desktop.guide.recent")], self.tab, move |index, _, cx| {
            let _ = tab.update(cx, |this, cx| {
                this.tab = index;
                cx.notify();
            });
        })
        .bar(bar)
        .status(status)
        .ok(ok, ready, move |_, cx| {
            let _ = accept.update(cx, |this, cx| this.accept(cx));
        })
        .show(window, cx);
        let menu = self.menu.as_ref().map(|(at, view, _)| (at.get(), view.clone()));
        let menu = menu.map(|(at, view)| {
            let page = cx.weak_entity();
            menu::show(window, cx, &view, at, Place::new(Side::Below, Align::Start, 4.).menu(), move |window, cx| {
                let _ = page.update(cx, |this, cx| {
                    this.menu = None;
                    this.focus.focus(window, cx);
                    cx.notify();
                });
            })
        });
        div().child(sheet).children(menu)
    }
}
