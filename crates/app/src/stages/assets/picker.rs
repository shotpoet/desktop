//! 项目资产的资源库选图与角色选择弹层

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::LibraryImage;

use super::kit::{menu_item, popup};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::store::AppStore;
use crate::theme::{Palette, Typography};
use crate::ui::{button, icon};

fn anchored_menu(body: Div, right: bool, dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static) -> AnyElement {
    div()
        .absolute()
        .size(px(0.))
        .when(right, |el| el.right_0())
        .when(!right, |el| el.left_0())
        .top(px(40.))
        .child(
            deferred(
                anchored()
                    .anchor(if right { Anchor::TopRight } else { Anchor::TopLeft })
                    .position(point(px(0.), px(0.)))
                    .position_mode(AnchoredPositionMode::Local)
                    .snap_to_window_with_margin(px(16.))
                    .child(body.on_mouse_down_out(dismiss)),
            )
            .with_priority(if right { 100 } else { 5 }),
        )
        .into_any_element()
}

pub fn picker(
    p: Palette,
    store: &Entity<AppStore>,
    cx: &App,
    right: bool,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    pick: impl Fn(LibraryImage, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let source = store.read(cx);
    let library = &source.assets.library;
    let mut body = popup(p)
        .w(px(320.))
        .child(div().px(px(8.)).pt(px(4.)).pb(px(8.)).t_caption().text_color(p.tertiary).child(t("composer.mention.library")));
    if library.failed {
        let store = store.clone();
        body = body.child(button::outline("reload-library", t("common.retry")).small().on_click(move |_, _, cx| {
            store.update(cx, |store, cx| store.load_library(cx));
        }));
    } else if library.images.is_empty() {
        let label = if library.loading { "canvas.addTo.loading" } else { "composer.library.empty" };
        body = body.child(div().px(px(8.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t(label)));
    } else {
        let cells = library.images.iter().take(library.count).map(|image| {
            let key = crate::store::assets::thumb(image.preview.as_deref().unwrap_or(&image.url), 320);
            let pick = pick.clone();
            let chosen = image.clone();
            div()
                .id(SharedString::from(format!("pick-{}", image.id)))
                .role(Role::Button)
                .aria_label(image.name.clone())
                .size(px(73.))
                .flex_none()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .cursor_pointer()
                .when_some(source.images.get(&key), |cell, state| {
                    if let Thumb::Ready(data) = state {
                        cell.child(img(ImageSource::Image(data)).size_full().object_fit(ObjectFit::Cover))
                    } else {
                        cell
                    }
                })
                .on_click(move |_, window, cx| pick(chosen.clone(), window, cx))
        });
        body = body.child(
            div()
                .id("library-grid")
                .max_h(px(344.))
                .overflow_y_scroll()
                .track_scroll(&library.scroll)
                .h_flex()
                .flex_wrap()
                .gap(px(4.))
                .children(cells)
                .when(library.count < library.images.len(), |grid| {
                    let store = store.clone();
                    grid.on_scroll(move |_, _, cx| store.update(cx, |store, cx| store.next_library_page(cx)))
                }),
        );
    }
    anchored_menu(body, right, dismiss)
}

pub fn characters(
    p: Palette,
    store: &Entity<AppStore>,
    cx: &App,
    image: Option<&str>,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    pick: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let source = store.read(cx);
    let library = &source.assets.characters;
    let mut body = popup(p).w(px(244.));
    if let Some(team) = &source.account.workspace {
        let label = t_with("canvasLibrary.teamShared", &[("team", team.name.clone())]);
        body = body.child(div().px(px(8.)).py_1().t_caption().text_color(p.tertiary).child(label));
    }
    if image.is_some() {
        let pick = pick.clone();
        body = body.child(
            menu_item("save-new-character", p)
                .child(icon("plus", 20, p.primary))
                .child(t("canvasLibrary.new"))
                .on_click(move |_, window, cx| pick(None, window, cx)),
        );
    }
    if library.failed {
        let store = store.clone();
        let include_empty = image.is_some();
        body = body.child(button::outline("reload-characters", t("common.retry")).small().on_click(move |_, _, cx| {
            store.update(cx, |store, cx| store.open_characters(include_empty, cx));
        }));
    } else if library.loading || library.saving {
        body = body.child(div().p_2().t_caption().text_color(p.tertiary).child(t("canvas.addTo.loading")));
    } else {
        let rows = library.listed().take(library.count).map(|role| {
            let preview = role.preview().and_then(|key| source.images.get(&key));
            let present = image.is_some_and(|id| role.contains(id));
            let full = image.is_some() && role.full();
            let key = role.key.clone();
            let pick = pick.clone();
            menu_item(SharedString::from(format!("character-{key}")), p)
                .role(Role::Button)
                .aria_label(role.name.clone())
                .aria_selected(present)
                .when(present || full, |row| row.cursor_default())
                .child(
                    div()
                        .size(px(24.))
                        .rounded(px(8.))
                        .overflow_hidden()
                        .bg(p.surface_hover)
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(match preview {
                            Some(Thumb::Ready(data)) => {
                                img(ImageSource::Image(data)).size_full().object_fit(ObjectFit::Cover).into_any_element()
                            }
                            _ => icon("asset-character", 16, p.tertiary).into_any_element(),
                        }),
                )
                .child(div().min_w_0().flex_1().truncate().child(role.name.clone()))
                .when(present, |row| row.child(icon("check", 16, p.accent)))
                .when(!present && full, |row| row.child(div().t_caption().text_color(p.tertiary).child(t("canvasLibrary.full"))))
                .when(!present && !full, |row| row.on_click(move |_, window, cx| pick(Some(key.clone()), window, cx)))
        });
        let store = store.clone();
        body = body.child(
            div()
                .id("project-characters")
                .max_h(px(300.))
                .overflow_y_scroll()
                .track_scroll(&library.scroll)
                .children(rows)
                .on_scroll(move |_, _, cx| store.update(cx, |store, cx| store.next_character_page(cx))),
        );
    }
    anchored_menu(body, image.is_some(), dismiss)
}
