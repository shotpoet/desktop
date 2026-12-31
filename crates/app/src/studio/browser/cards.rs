//! 工程卡片、列表操作和空状态

use super::*;
use crate::chat::time::{ago_of, now_millis};
use crate::ui::menu::{Entry as Action, Item};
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

    fn anchor(&self, key: &str, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let cell = self.cells.get(key);
        let view = self.menu.as_ref().filter(|(owner, _)| owner == key);
        div().relative().flex_none().child(cell.track()).when_some(view, |d, (_, menu)| {
            let page = cx.weak_entity();
            d.child(menu::show(window, cx, menu, cell.get(), Place::new(Side::Below, Align::End, 4.), move |window, cx| {
                let _ = page.update(cx, |this, cx| this.dismiss_menu(window, cx));
            }))
        })
    }

    fn card(&self, entry: &Entry, width: f32, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let key = entry.path.to_string_lossy().into_owned();
        let target = entry.path.clone();
        let edit = target.clone();
        let actions = target.clone();
        let selected = self.selected.as_ref() == Some(&entry.path);
        let cover = self.covers.get(&entry.path);
        let has_image = cover.is_some_and(|c| c.jpeg.is_some());
        let visual = if !entry.available {
            icon("nav-library", 32, p.secondary).into_any_element()
        } else if cover.is_some_and(|c| c.audio_only) {
            icon("music", 42, p.accent).into_any_element()
        } else if let Some(image) = cover.and_then(|c| c.jpeg.clone()) {
            img(ImageSource::Image(image)).size_full().rounded(px(16.)).object_fit(ObjectFit::Cover).into_any_element()
        } else if let Some(title) = cover.and_then(|c| c.title.as_ref()) {
            div().px(px(24.)).max_w_full().truncate().t_heading().text_color(p.primary).child(title.clone()).into_any_element()
        } else {
            timeline(p).into_any_element()
        };
        let at = entry.modified.timestamp_millis();
        let info = if entry.available {
            format!("{}  ·  {}", entry.spec, ago_of((now_millis() - at).max(0) / 1000, at))
        } else {
            t("studio.damaged")
        };
        let options = self.anchor(&key, window, cx).child(
            div()
                .id(SharedString::from(format!("studio-options-{key}")))
                .size(px(26.))
                .rounded_full()
                .h_flex()
                .items_center()
                .justify_center()
                .when(self.menu.as_ref().is_some_and(|(owner, _)| owner == &key), |d| d.bg(p.surface_hover))
                .hover(|d| d.bg(p.surface_pressed))
                .cursor_pointer()
                .child(icon("more-dots", 18, p.secondary))
                .tooltip(tooltip::text(t("studio.options")))
                .on_click(cx.listener(move |this, _, window, cx| this.options(actions.clone(), window, cx))),
        );
        let name = entry.name.clone();
        let title = div()
            .id(SharedString::from(format!("studio-title-{key}")))
            .min_w_0()
            .h(px(24.))
            .group("studio-title")
            .h_flex()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().t_body_strong().child(name.clone()))
            .tooltip(tooltip::text(name.clone()))
            .when(entry.available, |d| {
                d.cursor_pointer()
                    .child(div().flex_none().opacity(0.).group_hover("studio-title", |d| d.opacity(1.)).child(icon(
                        "edit",
                        15,
                        p.secondary,
                    )))
                    .on_click(cx.listener(move |this, _, window, cx| this.show_form(Some(edit.clone()), window, cx)))
            });
        let secondary = target.clone();
        let subtitle = entry.modified.format("%Y-%m-%d %H:%M").to_string();
        let cover = div()
            .id(SharedString::from(format!("studio-cover-{key}")))
            .w_full()
            .h(px((width * 9. / 16.).round()))
            .relative()
            .flex_none()
            .rounded(px(16.))
            .bg(if has_image { p.surface } else { p.surface_hover })
            .h_flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|d| d.shadow(p.popover()))
            .tooltip(tooltip::detail(name, subtitle))
            .child(visual)
            .when_some(cover.and_then(|c| c.duration.as_ref()), |d, duration| {
                d.child(
                    div()
                        .absolute()
                        .bottom(px(10.))
                        .right(px(10.))
                        .px(px(7.))
                        .h(px(21.))
                        .rounded(px(6.))
                        .bg(p.overlay_image.alpha(0.72))
                        .h_flex()
                        .items_center()
                        .text_color(p.on_image)
                        .t_caption_strong()
                        .child(duration.clone()),
                )
            })
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(16.))
                    .border_color(if selected { p.accent } else { p.alpha2 })
                    .border(px(if selected { 2. } else { 1. })),
            )
            .on_mouse_down(MouseButton::Right, cx.listener(move |this, _, window, cx| this.options(secondary.clone(), window, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.open(target.clone(), window, cx)));
        div()
            .w(px(width))
            .v_flex()
            .flex_none()
            .child(cover)
            .child(
                div()
                    .mt(px(9.))
                    .h_flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div().v_flex().min_w_0().flex_1().gap(px(2.)).child(title).child(
                            div().truncate().t_small().text_color(if entry.available { p.secondary } else { p.warning }).child(info),
                        ),
                    )
                    .child(options),
            )
            .into_any_element()
    }

    fn filters(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let focused = self.query.read(cx).focus_handle(cx).is_focused(window);
        let search = div()
            .h(px(36.))
            .w(px(206.))
            .h_flex()
            .items_center()
            .rounded_full()
            .px(px(10.))
            .gap_1()
            .bg(p.surface)
            .border_1()
            .border_color(if focused { p.accent } else { p.border })
            .child(icon("search", 16, p.secondary))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.query).bordered(false).appearance(false).focus_bordered(false).aria_label(t("studio.search"))),
            )
            .when(!self.query.read(cx).value().is_empty(), |d| {
                d.child(
                    div()
                        .id("studio-search-clear")
                        .rounded_full()
                        .cursor_pointer()
                        .p_1()
                        .hover(|d| d.bg(p.alpha2))
                        .child(icon("close", 14, p.secondary))
                        .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx))),
                )
            });
        let sort = self.anchor("order", window, cx).child(
            div()
                .id("studio-sort")
                .h_flex()
                .h(px(36.))
                .px_3()
                .gap_2()
                .rounded_full()
                .border_1()
                .border_color(p.border)
                .bg(p.surface)
                .items_center()
                .cursor_pointer()
                .hover(|s| s.border_color(p.border_strong))
                .child(icon(if self.by_name { "view-list" } else { "time" }, 16, p.secondary))
                .child(t(if self.by_name { "studio.byName" } else { "studio.recent" }))
                .child(icon("chevron-down", 14, p.secondary))
                .on_click(cx.listener(|this, _, window, cx| this.sort(window, cx))),
        );
        div().h_flex().items_center().gap_2().child(search).child(sort).into_any_element()
    }
}

impl Render for ProjectBrowser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let rail = if Layout::get(cx).sidebar_collapsed { 0. } else { SIDEBAR_WIDTH };
        let width = (f32::from(window.viewport_size().width) - rail - 64.).max(1.);
        let columns = ((width + 16.) / 296.).floor().max(1.) as usize;
        let card = ((width - (columns - 1) as f32 * 16.) / columns as f32).floor();
        let wide = width >= 800.;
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
        let header = div()
            .v_flex()
            .flex_none()
            .px(px(32.))
            .py(px(16.))
            .gap_3()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().t_title().child(t("studio.list")))
                    .when(wide && !self.projects.is_empty(), |d| d.child(self.filters(window, cx)))
                    .child(
                        button::dark("studio-new", t("studio.newProject"))
                            .icon("plus")
                            .disabled(self.loading.is_some() || self.writing)
                            .on_click(cx.listener(|this, _, window, cx| this.show_form(None, window, cx))),
                    ),
            )
            .when(!wide && !self.projects.is_empty(), |d| d.child(self.filters(window, cx)));
        let body =
            if self.failed {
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
                    .h_flex()
                    .gap(px(16.))
                    .children((0..columns).map(|_| div().w(px(card)).h(px(card * 9. / 16.)).rounded(px(16.)).bg(p.surface_hover)))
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
                                div().w_full().h_flex().items_start().gap(px(16.)).pb(px(28.)).children(
                                    row.iter().filter_map(|&i| this.projects.get(i)).map(|entry| this.card(entry, card, window, cx)),
                                )
                            })
                            .collect::<Vec<_>>()
                    });
                div()
                    .size_full()
                    .px(px(32.))
                    .pt(px(4.))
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
            .bg(p.background)
            .text_color(p.primary)
            .t_body()
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, window, cx| this.key(e, columns, window, cx)));
        #[cfg(target_os = "macos")]
        let page = page.on_action(cx.listener(|this, _: &crate::platform::menu::NewProject, window, cx| {
            this.show_form(None, window, cx);
            cx.stop_propagation();
        }));
        page.child(
            div()
                .h(px(chrome::TITLE_BAR))
                .flex_none()
                .h_flex()
                .items_center()
                .px(px(12.))
                .window_control_area(WindowControlArea::Drag)
                .children(chrome::window_start(cx))
                .child(div().flex_1())
                .when(chrome::WINDOW_CONTROLS > 0., |d| d.child(chrome::window_controls())),
        )
        .child(header)
        .child(div().v_flex().min_h_0().flex_1().child(body))
        .children(self.form.clone())
    }
}
