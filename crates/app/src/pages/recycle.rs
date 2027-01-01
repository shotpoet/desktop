//! 回收站：本机移除的文件夹与项目，可恢复或从云端彻底删除，支持批量选择

use std::collections::HashSet;
use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::cards::{ProjectCards, Setting};
use super::projects::Kind;
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::store::shelf::{Folder, item_id};
use crate::theme::{ThemeExt, Typography};
use crate::ui::dialog::{Confirm, confirm};
use crate::ui::motion::enter;
use crate::ui::tabs::{Art, empty};
use crate::ui::{button, icon, paper};
use crate::workspace::chrome::{GUTTER, PAGE_TOP, page_bar, page_width};

pub struct RecycleBin {
    store: Entity<AppStore>,
    cards: Entity<ProjectCards>,
    /// 批量选择时选中的项
    picking: Option<HashSet<String>>,
}

enum Entry {
    Folder(Folder),
    Project(Kind, usize),
}

impl RecycleBin {
    pub fn new(store: Entity<AppStore>, cards: Entity<ProjectCards>, cx: &mut Context<Self>) -> Self {
        cx.observe(&cards, |_, _, cx| cx.notify()).detach();

        Self { store, cards, picking: None }
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.picking = None;
        cx.notify();
    }

    /// 回收站里仍存在的文件夹与项目，新移入的在前
    fn entries(&self, cx: &App) -> Vec<(String, Entry)> {
        let store = self.store.read(cx);
        let canvases = self.cards.read(cx).canvases().read(cx).projects();

        store
            .shelf
            .recycled
            .iter()
            .filter_map(|recycled| {
                let item = &recycled.item;
                let entry = if item.starts_with("folder:") {
                    Entry::Folder(store.shelf.folders.iter().find(|folder| folder.item() == *item)?.clone())
                } else if item.starts_with("canvas:") {
                    Entry::Project(Kind::Canvas, canvases.iter().position(|project| item_id(Kind::Canvas, &project.key) == *item)?)
                } else {
                    Entry::Project(Kind::Agent, store.projects.iter().position(|project| item_id(Kind::Agent, &project.key) == *item)?)
                };
                Some((item.clone(), entry))
            })
            .collect()
    }

    fn ask_purge(&mut self, items: Vec<String>, cx: &mut Context<Self>) {
        let page = cx.entity();

        confirm(
            cx,
            Confirm {
                title: t("desktop.recycle.purge").into(),
                text: t_with("desktop.recycle.purgeText", &[("count", items.len().to_string())]).into(),
                ok: t("desktop.recycle.purge").into(),
                danger: true,
                on_ok: Rc::new(move |_, cx| {
                    let items = items.clone();
                    page.update(cx, |this, cx| {
                        this.picking = None;
                        this.cards.update(cx, |cards, cx| cards.purge(&items, cx));
                        cx.notify();
                    });
                }),
            },
        );
    }
}

impl Render for RecycleBin {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let area = page_width(window, cx);
        let (_, width) = paper::columns(area);
        let entries = self.entries(cx);
        let items = entries.iter().map(|(item, _)| item.clone()).collect::<Vec<_>>();
        if let Some(picking) = &mut self.picking {
            picking.retain(|item| items.contains(item));
        }
        if items.is_empty() {
            self.picking = None;
        }
        let cells = entries
            .into_iter()
            .map(|(item, entry)| {
                let setting = Setting {
                    recycled: true,
                    picked: self.picking.as_ref().map(|picking| picking.contains(&item)),
                    on_pick: self.picking.is_some().then(|| {
                        let (page, item) = (cx.weak_entity(), item.clone());
                        let pick: crate::ui::WindowCallback = Rc::new(move |_, cx| {
                            let _ = page.update(cx, |this, cx| {
                                if let Some(picking) = &mut this.picking
                                    && !picking.remove(&item)
                                {
                                    picking.insert(item.clone());
                                }
                                cx.notify();
                            });
                        });
                        pick
                    }),
                    ..Default::default()
                };
                let card = self.cards.update(cx, |cards, cx| match entry {
                    Entry::Folder(folder) => cards.folder(&folder, (width, paper::height(width)), setting, |_, _| {}, window, cx),
                    Entry::Project(kind, index) => cards.card(kind, index, width, setting, window, cx),
                });
                (item, card)
            })
            .collect::<Vec<_>>();
        let picked = self.picking.as_ref().map(|picking| picking.iter().cloned().collect::<Vec<_>>());
        let actions = match picked {
            None => div().when(!items.is_empty(), |bar| {
                bar.child(
                    div()
                        .id("recycle-pick")
                        .h(px(36.))
                        .px(px(10.))
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .rounded(px(12.))
                        .t_body_strong()
                        .text_color(p.secondary)
                        .cursor_pointer()
                        .hover(|button| button.bg(p.surface_hover))
                        .active(|button| button.bg(p.surface_pressed))
                        .child(icon("select-many", 20, p.secondary))
                        .child(t("desktop.recycle.pick"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.picking = Some(HashSet::new());
                            cx.notify();
                        })),
                )
            }),
            Some(picked) => {
                let all = picked.len() == items.len();
                let (restore, purge, none) = (picked.clone(), picked.clone(), picked.is_empty());

                div()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .mr(px(4.))
                            .t_body()
                            .text_color(p.secondary)
                            .child(t_with("desktop.recycle.picked", &[("count", picked.len().to_string())])),
                    )
                    .child(
                        button::outline("recycle-all", t(if all { "desktop.recycle.pickNone" } else { "desktop.recycle.pickAll" }))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.picking = Some(if all { HashSet::new() } else { items.iter().cloned().collect() });
                                cx.notify();
                            })),
                    )
                    .child(button::outline("recycle-restore", t("desktop.recycle.restore")).disabled(none).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.picking = None;
                            this.store.update(cx, |store, cx| store.restore_items(&restore, cx));
                            cx.notify();
                        },
                    )))
                    .child(
                        button::danger("recycle-purge", t("desktop.recycle.purge"))
                            .disabled(none)
                            .on_click(cx.listener(move |this, _, _, cx| this.ask_purge(purge.clone(), cx))),
                    )
                    .child(button::outline("recycle-cancel", t("common.cancel")).on_click(cx.listener(|this, _, _, cx| {
                        this.picking = None;
                        cx.notify();
                    })))
            }
        };

        div().id("recycle-bin").v_flex().size_full().children(page_bar()).child(
            div().id("recycle-scroll").flex_1().min_h_0().overflow_y_scroll().child(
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
                                .gap(px(12.))
                                .child(div().flex_none().t_display().child(t("desktop.nav.recycle")))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(16.))
                                        .line_height(px(24.))
                                        .child(t("desktop.recycle.hint")),
                                )
                                .child(actions),
                        )
                        .map(|page| {
                            if cells.is_empty() {
                                return page.child(div().flex_1().flex().items_center().justify_center().pb(px(60.)).child(empty(
                                    Art::Folio,
                                    t("desktop.recycle.empty"),
                                    cx,
                                )));
                            }
                            page.child(
                                div().h_flex().items_start().flex_wrap().gap(px(paper::GAP)).children(
                                    cells
                                        .into_iter()
                                        .enumerate()
                                        .map(|(index, (item, cell))| enter(SharedString::from(format!("recycle-{item}")), index, cell)),
                                ),
                            )
                        }),
                ),
            ),
        )
    }
}
