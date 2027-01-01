//! 画布标签：本次打开过的画布、全部画布的列表与新建。切换和关闭沿用返回时的保存与确认

use super::*;
use crate::pages::projects::Kind;
use crate::store::BoardTab;
use crate::store::shelf::item_id;

/// 标签宽度
const TAB: f32 = 158.;

/// 打开画布时加入标签
pub(in crate::canvas) fn remember(store: &Entity<AppStore>, slug: &str, cx: &mut App) {
    store.update(cx, |store, _| {
        if !store.board_tabs.iter().any(|tab| tab.slug == slug) {
            store.board_tabs.push(BoardTab { slug: slug.to_owned(), name: String::new() });
        }
    });
}

impl Canvas {
    /// 离开画布前记下最新名称
    fn keep_name(&self, cx: &mut Context<Self>) {
        let (slug, name) = (self.slug.clone(), self.name.clone());
        self.store.update(cx, |store, _| {
            if let Some(tab) = store.board_tabs.iter_mut().find(|tab| tab.slug == slug) {
                tab.name = name;
            }
        });
    }

    /// 保存当前画布后打开另一块画布
    fn switch_board(&mut self, target: OpenCanvas, close_current: bool, cx: &mut Context<Self>) {
        if target.slug == self.slug {
            return;
        }
        self.keep_name(cx);
        let store = self.store.clone();
        let current = self.slug.clone();
        self.leave_for_account(
            Rc::new(move |cx| {
                let target = target.clone();
                store.update(cx, |store, cx| {
                    if close_current {
                        store.board_tabs.retain(|tab| tab.slug != current);
                    }
                    cx.emit(target);
                });
            }),
            cx,
        );
    }

    fn open_tab(&mut self, slug: &str, cx: &mut Context<Self>) {
        if let Some(target) = OpenCanvas::new(slug.to_owned(), vec![]) {
            self.switch_board(target, false, cx);
        }
    }

    /// 关闭标签：当前画布关闭后切到相邻标签，没有其他标签时返回
    fn close_tab(&mut self, slug: &str, cx: &mut Context<Self>) {
        if slug != self.slug {
            self.store.update(cx, |store, cx| {
                store.board_tabs.retain(|tab| tab.slug != slug);
                cx.notify();
            });
            return;
        }
        let tabs = &self.store.read(cx).board_tabs;
        let at = tabs.iter().position(|tab| tab.slug == slug).unwrap_or_default();
        let next = tabs.get(at + 1).or_else(|| at.checked_sub(1).and_then(|at| tabs.get(at))).map(|tab| tab.slug.clone());
        if let Some(target) = next.and_then(|slug| OpenCanvas::new(slug, vec![])) {
            return self.switch_board(target, true, cx);
        }
        let store = self.store.clone();
        let slug = slug.to_owned();
        self.leave_for_account(Rc::new(move |cx| store.update(cx, |store, _| store.board_tabs.retain(|tab| tab.slug != slug))), cx);
    }

    fn close_others(&mut self, slug: &str, cx: &mut Context<Self>) {
        let keep = [slug.to_owned(), self.slug.clone()];
        self.store.update(cx, |store, cx| {
            store.board_tabs.retain(|tab| keep.contains(&tab.slug));
            cx.notify();
        });
        self.open_tab(slug, cx);
    }

    fn new_board(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.controls.creating {
            return;
        }
        self.controls.creating = true;
        cx.notify();
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_canvas_project(&t("agent.projects.untitled")).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.controls.creating = false;
                cx.notify();
                match result {
                    Ok(Ok(project)) => {
                        if let Some(target) = OpenCanvas::new(project.slug, vec![]) {
                            this.switch_board(OpenCanvas { created: true, ..target }, false, cx);
                        }
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => toast::error(cx, t("canvas.projects.createFailed")),
                }
            });
        })
        .detach();
    }

    /// 全部画布的列表，读取完成后打开
    fn list_boards(&mut self, cx: &mut Context<Self>) {
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.canvas_projects().await }).await;
            let _ = this.update(cx, |this, cx| {
                let projects = match result {
                    Ok(Ok(projects)) => projects,
                    Ok(Err(Error::Unauthorized)) => return this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => return toast::error(cx, t("canvas.projects.loadFailed")),
                };
                this.store.update(cx, |store, _| {
                    store.board_tabs.retain_mut(|tab| {
                        let project = projects.iter().find(|project| project.slug == tab.slug);
                        if let Some(project) = project {
                            tab.name.clone_from(&project.name);
                        }
                        project.is_some() || tab.slug == this.slug
                    });
                });
                let shelf = &this.store.read(cx).shelf;
                let entries = projects
                    .iter()
                    .filter(|project| project.slug == this.slug || !shelf.is_recycled(&item_id(Kind::Canvas, &project.key)))
                    .map(|project| {
                        let slug = project.slug.clone();
                        Entry::Item(
                            Item::new(project.name.clone(), this.action(cx, move |this, _, cx| this.open_tab(&slug, cx)))
                                .icon("canvas-tab")
                                .checked(project.slug == this.slug),
                        )
                    })
                    .collect();
                this.list_menu(this.controls.boards.clone(), Place::new(Side::Below, Align::Start, 8.).menu(), 256., entries, cx);
            });
        })
        .detach();
    }

    fn tab_menu(&mut self, slug: String, anchor: BoundsCell, cx: &mut Context<Self>) {
        let current = slug == self.slug;
        let mut entries = vec![];
        if current && self.owner() && !self.title.project.is_empty() {
            let rename = self.action(cx, |this, window, cx| this.rename_project(window, cx));
            entries.push(Entry::Item(Item::new(t("common.rename"), rename).icon("edit")));
            entries.push(Entry::Separator);
        }
        let closing = slug.clone();
        entries.push(Entry::Item(
            Item::new(t("desktop.canvas.closeTab"), self.action(cx, move |this, _, cx| this.close_tab(&closing, cx))).icon("close"),
        ));
        if self.store.read(cx).board_tabs.len() > 1 {
            entries.push(Entry::Item(
                Item::new(t("desktop.canvas.closeOthers"), self.action(cx, move |this, _, cx| this.close_others(&slug, cx))).icon("remove"),
            ));
        }
        self.list_menu(anchor, Place::new(Side::Below, Align::Start, 8.).menu(), 200., entries, cx);
    }

    fn tab(&self, tab: &BoardTab, p: Palette, cx: &Context<Self>) -> AnyElement {
        let current = tab.slug == self.slug;
        let name = if current { self.name.clone() } else { tab.name.clone() };
        let (ink, press) = if current { (p.surface, p.surface.opacity(0.16)) } else { (p.primary, p.surface_pressed) };
        let part = |name: &str| SharedString::from(format!("board-tab-{name}-{}", tab.slug));
        let small = |id: SharedString, glyph: &str| {
            div()
                .id(id)
                .relative()
                .size(px(24.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .hover(move |button| button.bg(press))
                .child(icon(glyph, 16, ink))
        };
        let anchor = self.controls.tabs.get(&tab.slug);
        let (opened, closed) = (tab.slug.clone(), tab.slug.clone());
        let listed = anchor.clone();
        let menu = tab.slug.clone();

        div()
            .id(part("item"))
            .group("board-tab")
            .h_flex()
            .items_center()
            .flex_none()
            .w(px(TAB))
            .h(px(32.))
            .pl(px(10.))
            .pr(px(6.))
            .gap(px(4.))
            .rounded(px(8.))
            .when(current, |tab| tab.bg(p.primary))
            .when(!current, |tab| {
                tab.cursor_pointer()
                    .hover(|tab| tab.bg(p.surface_hover))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_tab(&opened, cx)))
            })
            .child(icon("canvas-tab", 16, ink))
            .child(div().flex_1().min_w_0().ml(px(4.)).truncate().t_body_strong().text_color(ink).child(name))
            .when(!self.guest, |item| {
                item.child(
                    div()
                        .h_flex()
                        .flex_none()
                        .gap(px(4.))
                        .when(!current, |tools| tools.opacity(0.).group_hover("board-tab", |tools| tools.opacity(1.)))
                        .child(small(part("more"), "more").child(anchor.track()).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.tab_menu(menu.clone(), listed.clone(), cx);
                        })))
                        .child(small(part("close"), "close").on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.close_tab(&closed, cx);
                        }))),
                )
            })
            .into_any_element()
    }

    pub(super) fn board_tabs(&self, p: Palette, cx: &Context<Self>) -> Div {
        let tabs = self.store.read(cx).board_tabs.clone();
        let current = BoardTab { slug: self.slug.clone(), name: self.name.clone() };
        let shown = if self.guest || !tabs.iter().any(|tab| tab.slug == self.slug) { vec![current] } else { tabs };
        let cut = self.cut.open();

        div()
            .h_flex()
            .items_center()
            .min_w_0()
            .gap(px(4.))
            .when(!self.guest, |row| {
                row.child(
                    bar_button("board-list", "canvas-list", t("desktop.canvas.list"), false, p)
                        .mr(px(4.))
                        .child(self.controls.boards.track())
                        .on_click(cx.listener(|this, _, _, cx| this.list_boards(cx))),
                )
            })
            .child(
                div()
                    .id("board-tabs")
                    .h_flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(4.))
                    .overflow_x_scroll()
                    .children(shown.iter().map(|tab| self.tab(tab, p, cx))),
            )
            .when(self.owner() && !self.board.is_empty(), |row| {
                row.child(
                    div()
                        .id("board-cut")
                        .h_flex()
                        .items_center()
                        .flex_none()
                        .h(px(32.))
                        .pl(px(10.))
                        .pr(px(14.))
                        .gap(px(8.))
                        .rounded(px(8.))
                        .t_body_strong()
                        .cursor_pointer()
                        .when(cut, |tab| tab.bg(p.surface_hover))
                        .hover(|tab| tab.bg(p.surface_hover))
                        .child(icon("cut-square", 16, p.primary))
                        .child(t("desktop.canvas.cut"))
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_cut(false, window, cx))),
                )
                .child(
                    bar_button("board-new", "plus", t("desktop.canvas.new"), false, p)
                        .when(self.controls.creating, |button| button.opacity(0.5))
                        .on_click(cx.listener(|this, _, _, cx| this.new_board(cx))),
                )
            })
    }
}
