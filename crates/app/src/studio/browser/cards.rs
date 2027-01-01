//! 工程卡片、列表操作和空状态

use super::*;
use crate::chat::time::{ago_of, now_millis};
use crate::ui::menu::{Entry as Action, Item};
use crate::ui::paper::{self, Cover as PaperCover, Paper};
use crate::ui::search::search;
use gpui_kit::component::scroll::ScrollableElement as _;

impl From<studio::ProjectPreview> for Cover {
    fn from(preview: studio::ProjectPreview) -> Self {
        let duration = (preview.seconds > 0.).then(|| {
            let seconds = preview.seconds.ceil() as u64;
            let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
            if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
        });
        Self {
            audio_only: preview.audio_only,
            duration,
            title: preview.title,
            jpeg: preview.jpeg.map(|data| Arc::new(Image::from_bytes(ImageFormat::Jpeg, data))),
        }
    }
}

/// 空时间线用轨道和播放头表示，文字工程保留实际标题
fn timeline(p: Palette) -> impl IntoElement {
    div()
        .relative()
        .w(px(100.))
        .h(px(62.))
        .children(
            [
                (0., 9., 56., p.border_strong),
                (60., 9., 40., p.border),
                (14., 25., 34., p.accent),
                (52., 25., 42., p.border_strong),
                (0., 41., 66., p.border),
            ]
            .into_iter()
            .map(|(x, y, w, fill)| div().absolute().left(px(x)).top(px(y)).h(px(12.)).w(px(w)).rounded(px(4.)).bg(fill)),
        )
        .child(div().absolute().left(px(35.)).top_0().w(px(2.)).h_full().bg(p.primary))
        .child(div().absolute().left(px(32.)).top_0().size(px(8.)).rounded(px(3.)).bg(p.primary))
}

impl ProjectBrowser {
    fn menu(&mut self, key: String, items: Vec<Action>, window: &mut Window, cx: &mut Context<Self>) {
        let menu = cx.new(|_| MenuView::new(items, 218.));
        cx.subscribe_in(&menu, window, |this, _, _: &MenuEvent, window, cx| {
            this.dismiss_menu(window, cx);
        })
        .detach();
        self.menu = Some((key, menu));
        cx.notify();
    }

    fn dismiss_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.take().is_some() {
            if self.form.is_none() && self.editing.is_none() {
                window.focus(&self.focus, cx);
            }
            cx.notify();
        }
    }

    fn sort(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let actions = [(false, "studio.recent"), (true, "studio.byName")]
            .into_iter()
            .map(|(by_name, label)| {
                let page = cx.weak_entity();
                Action::Item(
                    Item::new(t(label), move |_, cx| {
                        let _ = page.update(cx, |this, cx| {
                            this.by_name = by_name;
                            this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                            this.selected = None;
                            cx.notify();
                        });
                    })
                    .checked(self.by_name == by_name),
                )
            })
            .collect();
        self.menu("order".into(), actions, window, cx);
    }

    fn options(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let key = path.to_string_lossy().into_owned();
        let mut actions = Vec::new();
        if self.projects.iter().any(|e| e.path == path && e.available) {
            let open = cx.weak_entity();
            let target = path.clone();
            actions.push(Action::Item(
                Item::new(t("studio.open"), move |window, cx| {
                    let _ = open.update(cx, |this, cx| this.open(target.clone(), window, cx));
                })
                .icon("agent-editing"),
            ));
            let edit = cx.weak_entity();
            let target = path.clone();
            actions.push(Action::Item(
                Item::new(t("studio.rename"), move |window, cx| {
                    let _ = edit.update(cx, |this, cx| this.show_form(Some(target.clone()), window, cx));
                })
                .icon("edit"),
            ));
        }
        actions.push(Action::Item(Item::new(t("studio.reveal"), move |_, cx| cx.reveal_path(&path)).icon("nav-library")));
        self.menu(key, actions, window, cx);
    }

    fn card(&self, entry: &Entry, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let key = entry.path.to_string_lossy().into_owned();
        let cover = self.covers.get(&entry.path);
        let picture = if !entry.available {
            PaperCover::Custom(icon("nav-library", 32, p.tertiary).into_any_element())
        } else if cover.is_some_and(|c| c.audio_only) {
            PaperCover::Custom(icon("music", 40, p.accent).into_any_element())
        } else if let Some(image) = cover.and_then(|c| c.jpeg.clone()) {
            PaperCover::Image(image)
        } else if let Some(title) = cover.and_then(|c| c.title.as_ref()) {
            PaperCover::Custom(
                div().px(px(24.)).max_w_full().truncate().t_heading().text_color(p.primary).child(title.clone()).into_any_element(),
            )
        } else {
            PaperCover::Blank
        };
        let at = entry.modified.timestamp_millis();
        let (info, trail) = if entry.available {
            (entry.spec.to_string(), ago_of((now_millis() - at).max(0) / 1000, at))
        } else {
            (t("studio.damaged"), String::new())
        };
        let menu = self.overlay(&key, window, cx);
        let (open, options) = (cx.weak_entity(), cx.weak_entity());
        let (target, actions) = (entry.path.clone(), entry.path.clone());
        let mut card = Paper::new(format!("studio-card-{key}"), width, paper::title(entry.name.clone()))
            .cover(picture)
            .info(info, trail)
            .menu(self.cells.get(&key), t("studio.options"), menu, move |window, cx| {
                let _ = options.update(cx, |this, cx| this.options(actions.clone(), window, cx));
            })
            .selected(self.selected.as_ref() == Some(&entry.path))
            .warning(!entry.available)
            .on_open(move |window, cx| {
                let _ = open.update(cx, |this, cx| this.open(target.clone(), window, cx));
            });
        if let Some(duration) = cover.and_then(|c| c.duration.clone()) {
            card = card.tag(icon("agent-editing", 14, p.on_image), duration);
        }

        card.into_any_element()
    }

    /// `key` 名下已打开的菜单
    fn overlay(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (_, view) = self.menu.as_ref().filter(|(owner, _)| owner == key)?;
        let page = cx.weak_entity();

        Some(menu::show(window, cx, view, self.cells.get(key).get(), Place::new(Side::Below, Align::End, 4.), move |window, cx| {
            let _ = page.update(cx, |this, cx| this.dismiss_menu(window, cx));
        }))
    }

    fn filters(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let open = self.menu.as_ref().is_some_and(|(owner, _)| owner == "order");
        let sort = div()
            .id("studio-sort")
            .relative()
            .h(px(36.))
            .pl(px(10.))
            .pr(px(8.))
            .h_flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(12.))
            .border_1()
            .border_color(if open { p.border_strong } else { p.panel_border() })
            .bg(p.panel())
            .t_body()
            .cursor_pointer()
            .hover(|button| button.border_color(p.border_strong))
            .active(|button| button.bg(p.surface_hover))
            .child(self.cells.get("order").track())
            .child(icon(if self.by_name { "view-list" } else { "time" }, 18, p.secondary))
            .child(t(if self.by_name { "studio.byName" } else { "studio.recent" }))
            .child(icon("chevron-down", 14, p.tertiary))
            .on_click(cx.listener(|this, _, window, cx| this.sort(window, cx)))
            .children(self.overlay("order", window, cx));

        div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .child(search("studio-search", &self.query, 208., t("studio.search"), window, cx))
            .child(sort)
            .into_any_element()
    }
}

impl Render for ProjectBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let width = chrome::page_width(window, cx);
        let (columns, card) = paper::columns(width);
        let wide = width >= 720.;
        let restore = self.loading.is_none() && std::mem::take(&mut self.returning);
        if restore
            && let Some(path) = &self.selected
            && !self.filtered(cx).iter().any(|&i| &self.projects[i].path == path)
        {
            self.clear_search(window, cx);
        }
        let filtered = self.filtered(cx);
        if restore {
            window.focus(&self.focus, cx);
            if let Some(index) = filtered.iter().position(|&i| Some(&self.projects[i].path) == self.selected.as_ref()) {
                self.scroll.scroll_to_item(index / columns, ScrollStrategy::Nearest);
            }
        }
        let header = div().flex_none().px(px(chrome::GUTTER)).pt(px(chrome::PAGE_TOP)).child(
            div()
                .w(px(width))
                .mx_auto()
                .v_flex()
                .gap(px(12.))
                .child(
                    div()
                        .h(px(36.))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .child(crate::ui::tabs::tabs(
                            "project-tabs",
                            vec![t("desktop.nav.projects"), t("nav.editing")],
                            1,
                            cx,
                            |_, _, cx| crate::pages::nav::go_page(1, cx),
                        ))
                        .child(div().flex_1())
                        .when(wide && !self.projects.is_empty(), |d| d.child(self.filters(window, cx)))
                        .child(
                            button::dark("studio-new", t("studio.newProject"))
                                .icon("plus")
                                .disabled(self.loading.is_some() || self.writing)
                                .on_click(cx.listener(|this, _, window, cx| this.show_form(None, window, cx))),
                        ),
                )
                .when(!wide && !self.projects.is_empty(), |d| d.child(self.filters(window, cx))),
        );
        let body = if self.failed {
            div()
                .mt(px(84.))
                .v_flex()
                .items_center()
                .gap_3()
                .child(t("studio.loadFailed"))
                .child(button::outline("studio-load-retry", t("common.retry")).on_click(cx.listener(|this, _, _, cx| this.reload(cx))))
                .into_any_element()
        } else if self.projects.is_empty() && self.loading.is_some() {
            div()
                .px(px(chrome::GUTTER))
                .pt(px(24.))
                .child(
                    div()
                        .w(px(width))
                        .mx_auto()
                        .h_flex()
                        .gap(px(paper::GAP))
                        .children((0..columns).map(|index| paper::skeleton(("studio-skeleton", index), card, paper::Look::Bound, p))),
                )
                .into_any_element()
        } else if self.projects.is_empty() {
            div()
                .flex_1()
                .v_flex()
                .items_center()
                .justify_center()
                .pb(px(84.))
                .gap_2()
                .child(div().mb(px(12.)).child(timeline(p)))
                .child(div().t_heading().child(t("studio.empty")))
                .child(div().t_body().text_color(p.secondary).child(t("studio.local")))
                .into_any_element()
        } else if filtered.is_empty() {
            div()
                .mt(px(88.))
                .v_flex()
                .items_center()
                .gap_3()
                .child(icon("search", 28, p.secondary))
                .child(div().t_lead().child(t("studio.noMatch")))
                .child(
                    button::outline("studio-reset", t("studio.clearSearch"))
                        .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx))),
                )
                .into_any_element()
        } else {
            let rows = filtered.len().div_ceil(columns);
            let render =
                cx.processor(move |this, range: std::ops::Range<usize>, window, cx| {
                    let start = (range.start * columns).min(filtered.len());
                    let end = (range.end * columns).min(filtered.len());
                    let visible = &filtered[start..end];
                    this.load_visible(visible, cx);
                    visible
                        .chunks(columns)
                        .map(|row| {
                            div().w_full().px(px(chrome::GUTTER)).pt(px(8.)).pb(px(paper::GAP - 8.)).child(
                                div().w(px(width)).mx_auto().h_flex().items_start().gap(px(paper::GAP)).children(
                                    row.iter().filter_map(|&i| this.projects.get(i)).map(|entry| this.card(entry, card, window, cx)),
                                ),
                            )
                        })
                        .collect::<Vec<_>>()
                });
            div()
                .size_full()
                .pt(px(16.))
                .overflow_hidden()
                .child(uniform_list("studio-grid", rows, render).track_scroll(&self.scroll).size_full())
                .vertical_scrollbar(&self.scroll)
                .into_any_element()
        };
        let page = div()
            .id("studio-browser")
            .track_focus(&self.focus)
            .v_flex()
            .size_full()
            .text_color(p.primary)
            .t_body()
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| this.key(e, columns, window, cx)));
        #[cfg(target_os = "macos")]
        let page = page.on_action(cx.listener(|this, _: &crate::platform::menu::NewProject, window, cx| {
            this.show_form(None, window, cx);
            cx.stop_propagation();
        }));
        page.children(chrome::page_bar()).child(header).child(div().v_flex().min_h_0().flex_1().child(body)).children(self.form.clone())
    }
}
