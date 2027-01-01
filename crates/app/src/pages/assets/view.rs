//! 资产库的页面：页签、胶囊、按天分组的历史记录与资产票网格；只绘制滚动范围附近的行并读取它们的预览图

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Input;
use gpui_kit::prelude::FluentBuilder as _;

use super::*;
use crate::pages::cards::Setting;
use crate::pages::my_projects::no_match;
use crate::pages::widgets::date_heading;
use crate::theme::{ThemeExt, Typography};
use crate::ui::menu::{Entry, Item};
use crate::ui::search::search;
use crate::ui::tabs::{Art, Chip, chips, empty, icon_button, tabs};
use crate::ui::wash::Wash as _;
use crate::ui::{button, dialog, motion, paper, stub};
use crate::workspace::chrome::{GUTTER, PAGE_TOP, page_bar, page_width};

/// 历史记录方图的最小边长与间距
const TILE: f32 = 148.;
const TILE_GAP: f32 = 10.;
/// 可见范围之外提前绘制的距离
const AHEAD: f32 = 600.;

/// 网格里的一行：内容与相对网格顶部的位置
enum Row {
    Heading(String),
    Tiles(Vec<Asset>),
    Cards(Vec<Cell>),
}

enum Cell {
    Folder(crate::store::shelf::Folder),
    Asset(Asset),
}

impl AssetLibrary {
    fn filter_menu(&mut self, cx: &mut Context<Self>) {
        let item = |label: &str, checked: bool, apply: fn(&mut Self), cx: &mut Context<Self>| {
            let page = cx.weak_entity();

            Entry::Item(
                Item::new(t(label), move |_, cx| {
                    let _ = page.update(cx, |this, cx| {
                        apply(this);
                        this.scroll.set_offset(point(px(0.), px(0.)));
                        cx.notify();
                    });
                })
                .checked(checked),
            )
        };
        let mut entries = vec![
            item(
                "desktop.assets.newest",
                !self.oldest && (!self.by_name || self.tab == Tab::History),
                |this| (this.oldest, this.by_name) = (false, false),
                cx,
            ),
            item(
                "desktop.assets.oldest",
                self.oldest && (!self.by_name || self.tab == Tab::History),
                |this| (this.oldest, this.by_name) = (true, false),
                cx,
            ),
        ];
        if self.tab != Tab::History {
            entries.push(item("desktop.assets.byName", self.by_name, |this| this.by_name = true, cx));
        }
        entries.push(Entry::Separator);
        entries.push(item("desktop.assets.onlyFavorites", self.favorites, |this| this.favorites = !this.favorites, cx));
        self.show_menu("filter".into(), entries, cx);
    }

    /// 标签胶囊的右键菜单：改名与删除
    fn tag_menu(&mut self, cx: &mut Context<Self>) {
        let pick = self.picks[self.slot()];
        let Some((key, name)) = pick.checked_sub(1 + CATEGORIES.len()).and_then(|index| self.tags(cx).into_iter().nth(index)) else {
            return;
        };
        let (page, store, target) = (cx.weak_entity(), self.store.clone(), key.clone());
        let rename = Item::new(t("desktop.assets.renameTag"), move |window, cx| {
            let _ = page.update(cx, |this, cx| this.name_tag(Some(key.clone()), &name, None, window, cx));
        })
        .icon("edit");
        let delete =
            Item::new(t("desktop.assets.deleteTag"), move |_, cx| store.update(cx, |store, cx| store.delete_tag(target.clone(), cx)))
                .icon("delete");
        self.show_menu("tag".into(), vec![Entry::Item(rename), Entry::Item(delete)], cx);
    }

    fn categories(&self, assets: &[Asset], tags: &[(String, String)], window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = cx.theme();
        let slot = self.slot();
        let counted = self.tab == Tab::History;
        let labels: Vec<String> = match self.tab {
            Tab::Personal => std::iter::once(t("desktop.assets.all"))
                .chain(CATEGORIES.iter().map(|(_, key, _)| t(key)))
                .chain(tags.iter().map(|(_, name)| name.clone()))
                .collect(),
            _ => ["all", "image", "video", "audio"].iter().map(|key| t(&format!("desktop.assets.{key}"))).collect(),
        };
        let items = labels
            .into_iter()
            .enumerate()
            .map(|(pick, label)| Chip {
                label: label.into(),
                count: counted.then(|| assets.iter().filter(|asset| self.matches(pick, asset, tags)).count()),
            })
            .collect::<Vec<_>>();
        let selected = self.picks[slot].min(items.len() - 1);
        let page = cx.weak_entity();
        let id = ["asset-history", "asset-personal", "asset-uploads"][slot];
        let row = chips(id, items, selected, window, cx, move |index, _, cx| {
            let _ = page.update(cx, |this, cx| {
                this.picks[slot] = index;
                this.folder = None;
                this.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            });
        });
        let custom = self.tab == Tab::Personal && selected > CATEGORIES.len();

        div()
            .h(px(36.))
            .h_flex()
            .items_center()
            .gap(px(1.))
            .child(div().id("asset-chips").min_w_0().overflow_x_scroll().child(row))
            .when(custom, |bar| {
                bar.child(
                    icon_button("tag-options", "more-dots", t("desktop.assets.tagOptions"), false, cx, {
                        let page = cx.weak_entity();
                        move |_, cx| {
                            let _ = page.update(cx, |this, cx| this.tag_menu(cx));
                        }
                    })
                    .child(self.cells.get("tag").track())
                    .children(self.overlay("tag", window, cx)),
                )
            })
            .when(self.tab == Tab::Personal, |bar| {
                bar.child(
                    div()
                        .id("tag-new")
                        .h(px(36.))
                        .flex_none()
                        .pl(px(8.))
                        .pr(px(16.))
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .rounded(px(18.))
                        .t_body()
                        .text_color(p.secondary)
                        .cursor_pointer()
                        .wash(p.alpha1)
                        .child(crate::ui::icon("plus", 20, p.secondary))
                        .child(t("desktop.assets.newTag"))
                        .on_click(cx.listener(|this, _, window, cx| this.name_tag(None, "", None, window, cx))),
                )
            })
            .child(div().flex_1())
            .child(
                icon_button("asset-filter", "sliders", t("desktop.assets.filter"), self.oldest || self.by_name || self.favorites, cx, {
                    let page = cx.weak_entity();
                    move |_, cx| {
                        let _ = page.update(cx, |this, cx| this.filter_menu(cx));
                    }
                })
                .child(self.cells.get("filter").track())
                .children(self.overlay("filter", window, cx)),
            )
    }

    /// 把资产排成行，返回各行与它们的顶部位置和高度，以及总高
    fn rows(&self, assets: Vec<Asset>, folders: Vec<crate::store::shelf::Folder>, area: f32) -> (Vec<(f32, f32, Row)>, f32, f32) {
        let mut rows = Vec::new();
        let mut y = 0.;
        if self.tab == Tab::History {
            let columns = (((area + TILE_GAP) / (TILE + TILE_GAP)) as usize).max(1);
            let side = (area - TILE_GAP * (columns as f32 - 1.)) / columns as f32;
            let mut day = String::new();
            let mut line: Vec<Asset> = Vec::new();
            let flush = |line: &mut Vec<Asset>, y: &mut f32, rows: &mut Vec<(f32, f32, Row)>| {
                if !line.is_empty() {
                    rows.push((*y, side, Row::Tiles(std::mem::take(line))));
                    *y += side + TILE_GAP;
                }
            };
            for asset in assets {
                let heading = date_heading(asset.at);
                if heading != day {
                    flush(&mut line, &mut y, &mut rows);
                    if !day.is_empty() {
                        y += 10.;
                    }
                    rows.push((y, 20., Row::Heading(heading.clone())));
                    y += 40.;
                    day = heading;
                }
                line.push(asset);
                if line.len() == columns {
                    flush(&mut line, &mut y, &mut rows);
                }
            }
            flush(&mut line, &mut y, &mut rows);

            return (rows, y, side);
        }
        let (columns, width) = paper::columns(area);
        let (height, gap) = (stub::height(width), if self.tab == Tab::Uploads { 12. } else { 20. });
        let mut cells = folders.into_iter().map(Cell::Folder).chain(assets.into_iter().map(Cell::Asset)).peekable();
        while cells.peek().is_some() {
            rows.push((y, height, Row::Cards(cells.by_ref().take(columns).collect())));
            y += height + gap;
        }

        (rows, y, width)
    }

    fn naming_dialog(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let naming = self.naming.as_ref()?;
        let p = cx.theme();
        let empty = naming.input.read(cx).value().trim().is_empty();
        let title = t(if naming.key.is_some() { "desktop.assets.renameTag" } else { "desktop.assets.newTag" });
        let close = |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.naming = None;
            cx.notify();
        };
        let panel = div()
            .w(px(400.))
            .v_flex()
            .gap(px(16.))
            .p(px(24.))
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .on_key_down(cx.listener(move |_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    dialog::leave_in(window, cx, close);
                }
            }))
            .child(div().t_title().child(title.clone()))
            .child(
                div()
                    .h(px(40.))
                    .flex()
                    .items_center()
                    .px(px(4.))
                    .rounded(px(12.))
                    .bg(p.background)
                    .border_1()
                    .border_color(p.accent)
                    .child(Input::new(&naming.input).appearance(false).bordered(false).focus_bordered(false).aria_label(title)),
            )
            .child(
                div()
                    .h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button::outline("tag-cancel", t("common.cancel"))
                            .wide()
                            .on_click(cx.listener(move |_, _, window, cx| dialog::leave_in(window, cx, close))),
                    )
                    .child(
                        button::dark("tag-save", t("common.save"))
                            .wide()
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, _, cx| this.save_tag(cx))),
                    ),
            );
        let page = cx.weak_entity();

        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = page.update(cx, |_, cx| dialog::leave_in(window, cx, close));
        }))
    }
}

impl Render for AssetLibrary {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let area = page_width(window, cx);
        let (loaded, failed, uploading, shelf) = {
            let store = self.store.read(cx);
            (store.library.loaded, store.library.failed, store.library.uploading, store.shelf.clone())
        };
        let space = self.tab.space();
        let folder = self.folder.as_ref().and_then(|id| shelf.folders_in(space).find(|folder| folder.id == *id)).cloned();
        if folder.is_none() {
            self.folder = None;
        }
        let searching = !self.query.read(cx).value().trim().is_empty();
        let all = self.assets(cx);
        let tags = self.tags(cx);
        let slot = self.slot();
        if self.tab == Tab::Personal {
            self.picks[slot] = self.picks[slot].min(CATEGORIES.len() + tags.len());
        }
        let list = self.visible(&all, &tags, cx);
        let folders = if self.tab == Tab::History || folder.is_some() || self.picks[slot] != 0 || self.favorites {
            Vec::new()
        } else {
            let query = self.query.read(cx).value().trim().to_lowercase();
            shelf.folders_in(space).filter(|folder| query.is_empty() || folder.name.to_lowercase().contains(&query)).cloned().collect()
        };
        let nothing = list.is_empty() && folders.is_empty();
        let categories = self.categories(&all, &tags, window, cx);
        let (rows, height, width) = self.rows(list, folders, area);

        let top = -f32::from(self.scroll.offset().y) - 180.;
        let bottom = top + f32::from(window.viewport_size().height);
        let rows = rows.into_iter().filter(|(y, h, _)| y + h > top - AHEAD && *y < bottom + AHEAD).collect::<Vec<_>>();
        let paths = rows
            .iter()
            .flat_map(|(_, _, row)| match row {
                Row::Heading(_) => Vec::new(),
                Row::Tiles(assets) => assets.iter().filter_map(|asset| asset.image.clone()).collect(),
                Row::Cards(cells) => cells
                    .iter()
                    .filter_map(|cell| match cell {
                        Cell::Asset(asset) => asset.image.clone(),
                        Cell::Folder(_) => None,
                    })
                    .collect(),
            })
            .filter(|path| self.store.read(cx).images.get(path).is_none())
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            let store = self.store.clone();
            cx.defer(move |cx| store.update(cx, |store, cx| store.prefetch_paths(paths, cx)));
        }
        let scope = format!("{slot}-{}", folder.as_ref().map_or("", |folder| folder.id.as_str()));
        let history = self.tab == Tab::History;
        let rows = rows
            .into_iter()
            .map(|(y, h, row)| {
                let first = y < 900.;
                let line = div().absolute().left_0().top(px(y)).h(px(h)).w(px(area)).h_flex().items_start();
                let enter = |index: usize, key: String, cell: AnyElement| match first {
                    true => motion::enter(SharedString::from(format!("{scope}-{key}")), index, cell),
                    false => cell,
                };
                match row {
                    Row::Heading(text) => line.child(div().t_body_strong().text_color(p.primary).child(text)),
                    Row::Tiles(assets) => line.gap(px(TILE_GAP)).children(
                        assets.iter().enumerate().map(|(index, asset)| enter(index, asset.id.clone(), self.tile(asset, width, window, cx))),
                    ),
                    Row::Cards(cells) => line.gap(px(paper::GAP)).children(cells.iter().enumerate().map(|(index, cell)| match cell {
                        Cell::Asset(asset) => enter(index, asset.id.clone(), self.stub(asset, width, window, cx)),
                        Cell::Folder(folder) => {
                            let (page, id) = (cx.weak_entity(), folder.id.clone());
                            let open = move |_: &mut Window, cx: &mut App| {
                                let _ = page.update(cx, |this, cx| {
                                    this.folder = Some(id.clone());
                                    this.scroll.set_offset(point(px(0.), px(0.)));
                                    cx.notify();
                                });
                            };
                            let size = (width, stub::height(width));
                            let card = self.cards.update(cx, |cards, cx| cards.folder(folder, size, Setting::default(), open, window, cx));
                            enter(index, folder.id.clone(), card)
                        }
                    })),
                }
            })
            .collect::<Vec<_>>();

        let heading = match &folder {
            None => tabs("asset-tabs", TABS.iter().map(|tab| t(tab.label())).collect(), slot, cx, {
                let page = cx.weak_entity();
                move |index, _, cx| {
                    let _ = page.update(cx, |this, cx| this.select(TABS[index], cx));
                }
            }),
            Some(folder) => div()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .min_w_0()
                .child(icon_button("asset-back", "chevron-left", t(self.tab.label()), false, cx, {
                    let page = cx.weak_entity();
                    move |_, cx| {
                        let _ = page.update(cx, |this, cx| {
                            this.folder = None;
                            cx.notify();
                        });
                    }
                }))
                .child(div().min_w_0().truncate().t_display().child(folder.name.clone())),
        };
        let blank = if failed {
            div().v_flex().items_center().gap(px(12.)).t_body().child(t("desktop.assets.loadFailed")).child(
                button::outline("asset-retry", t("common.retry"))
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.pull_library(cx)))),
            )
        } else if searching {
            no_match(t("desktop.assets.noMatch"), cx)
        } else {
            empty(Art::Ticket, t("desktop.assets.empty"), cx)
        };
        let skeletons = !loaded && !failed;

        div()
            .id("asset-library")
            .v_flex()
            .size_full()
            .when(self.tab == Tab::Uploads, |page| {
                page.on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                    let paths = paths.paths().to_vec();
                    this.store.update(cx, |store, cx| store.upload_assets(paths, cx));
                }))
            })
            .children(page_bar())
            .child(
                div().id("asset-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll).child(
                    div().w_full().min_h_full().v_flex().px(px(GUTTER)).pt(px(PAGE_TOP)).pb(px(48.)).child(
                        div()
                            .w(px(area))
                            .mx_auto()
                            .flex_1()
                            .v_flex()
                            .child(
                                div()
                                    .h(px(36.))
                                    .h_flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .child(heading)
                                    .child(div().flex_1())
                                    .child(search("asset-search", &self.query, 192., t("desktop.assets.search"), window, cx))
                                    .when(self.tab == Tab::Uploads, |bar| {
                                        bar.child(
                                            button::outline("asset-upload", t("desktop.assets.upload"))
                                                .icon("upload")
                                                .busy(uploading > 0)
                                                .on_click(cx.listener(|this, _, _, cx| this.upload(cx))),
                                        )
                                    })
                                    .when(!history && folder.is_none(), |bar| {
                                        bar.child(button::dark("asset-folder", t("desktop.folder.new")).icon("plus").on_click(cx.listener(
                                            |this, _, window, cx| {
                                                let space = this.tab.space();
                                                this.picks[this.slot()] = 0;
                                                this.cards.update(cx, |cards, cx| cards.add_folder(space, window, cx));
                                            },
                                        )))
                                    }),
                            )
                            .child(div().mt(px(16.)).child(categories))
                            .map(|page| {
                                if skeletons {
                                    let columns = ((area + TILE_GAP) / (TILE + TILE_GAP)) as usize;
                                    let side = (area - TILE_GAP * (columns as f32 - 1.)) / columns as f32;

                                    return page.child(div().mt(px(64.)).h_flex().gap(px(TILE_GAP)).children((0..columns).map(|index| {
                                        paper::pulse(("asset-skeleton", index), div().size(px(side)).rounded(px(12.)).bg(p.surface_hover))
                                    })));
                                }
                                if nothing || failed {
                                    return page.child(div().flex_1().flex().items_center().justify_center().pb(px(79.)).child(blank));
                                }
                                page.child(div().relative().mt(px(24.)).w(px(area)).h(px(height)).children(rows))
                            }),
                    ),
                ),
            )
            .children(self.naming_dialog(window, cx))
            .children(self.lightbox(window, cx))
    }
}
