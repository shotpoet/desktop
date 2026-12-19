//! 从资源库选图的弹层：每行 4 张，新的在前

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::LibraryImage;

use super::kit::popup;
use crate::i18n::t;
use crate::images::Thumb;
use crate::store::AppStore;
use crate::theme::{Palette, Typography};

/// 弹层在触发按钮的下方
#[derive(Clone, Copy)]
pub enum Side {
    Below,
}

/// 一次显示的图片数
const PAGE: usize = 40;

/// 弹层：宽 320、内边距 8；`dismiss` 在点击弹层之外时调用，`pick` 在点击图片时调用；放在触发按钮外层的 `relative` 容器里
pub fn picker(
    p: Palette,
    source: &AppStore,
    side: Side,
    priority: usize,
    dismiss: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    pick: impl Fn(LibraryImage, &mut Window, &mut App) + Clone + 'static,
) -> AnyElement {
    let library = &source.assets.library;
    let cells: Vec<AnyElement> = library
        .images
        .iter()
        .take(PAGE)
        .map(|image| {
            let key = crate::store::assets::thumb(image.preview.as_deref().unwrap_or(&image.url), 320);
            let ready = match source.images.get(&key) {
                Some(Thumb::Ready(data)) => Some(data),
                _ => None,
            };
            let pick = pick.clone();
            let chosen = image.clone();

            div()
                .id(SharedString::from(format!("library-{}", image.id)))
                .size(px(73.))
                .flex_none()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.surface_hover)
                .cursor_pointer()
                .when_some(ready, |cell, data| cell.child(img(ImageSource::Image(data)).size_full().object_fit(ObjectFit::Cover)))
                .on_click(move |_, window, cx| pick(chosen.clone(), window, cx))
                .into_any_element()
        })
        .collect();
    let empty = library.loaded && library.images.is_empty();

    deferred(
        div()
            .absolute()
            .left_0()
            .top(px(match side {
                Side::Below => 44.,
            }))
            .w(px(320.))
            .on_mouse_down_out(dismiss)
            .child(
                popup(p)
                    .child(div().px(px(8.)).pt(px(4.)).pb(px(8.)).t_caption().text_color(p.tertiary).child(t("composer.mention.library")))
                    .child(if empty {
                        div().px(px(8.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t("composer.library.empty")).into_any_element()
                    } else {
                        div()
                            .id("library-grid")
                            .max_h(px(344.))
                            .overflow_y_scroll()
                            .h_flex()
                            .flex_wrap()
                            .gap(px(4.))
                            .children(cells)
                            .into_any_element()
                    }),
            ),
    )
    .with_priority(priority)
    .into_any_element()
}
