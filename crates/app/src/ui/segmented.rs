//! 分段控件：轨道 `surface_hover`，选中块 `surface` 加缩略图阴影；各项等宽，高 36

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};

pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(T, SharedString)>,
    value: &T,
    cx: &App,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = cx.theme();
    let on_change = std::rc::Rc::new(on_change);

    div().id(id).w_full().flex().p(px(2.)).rounded(px(12.)).bg(p.surface_hover).children(options.into_iter().enumerate().map(
        |(index, (option, label))| {
            let selected = &option == value;
            let on_change = on_change.clone();

            div()
                .id((id, index))
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .px(px(8.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .t_body()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(p.primary)
                .when(selected, |item| item.bg(p.surface).shadow(p.thumb()))
                .child(label)
                .on_click(move |_, window, cx| on_change(option.clone(), window, cx))
        },
    ))
}

/// 多行与带图标的分段控件：每行 `columns` 项，各项等宽、高 36；`icons` 与 `options` 一一对应（可为空），图标 20、与文字相隔 8
#[allow(clippy::too_many_arguments)]
pub fn segmented_grid<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(T, SharedString)>,
    icons: &[&'static str],
    value: &T,
    columns: usize,
    cx: &App,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = cx.theme();
    let on_change = std::rc::Rc::new(on_change);
    let columns = columns.max(1);
    let indexed: Vec<(usize, (T, SharedString))> = options.into_iter().enumerate().collect();
    let rows: Vec<Vec<(usize, (T, SharedString))>> = indexed.chunks(columns).map(<[_]>::to_vec).collect();
    let icons: Vec<&'static str> = icons.to_vec();

    div().id(id).w_full().v_flex().p(px(2.)).rounded(px(12.)).bg(p.surface_hover).children(rows.into_iter().enumerate().map(
        |(row, items)| {
            div().h_flex().children(items.into_iter().map(|(index, (option, label))| {
                let selected = &option == value;
                let on_change = on_change.clone();

                div()
                    .id((id, row * columns + index))
                    .w(relative(1.0 / columns as f32))
                    .h(px(36.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .rounded(px(10.))
                    .t_body()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .text_color(p.primary)
                    .when(selected, |item| item.bg(p.surface).shadow(p.thumb()))
                    .children(icons.get(index).map(|name| crate::ui::icon(name, 20, p.primary)))
                    .child(label)
                    .on_click(move |_, window, cx| on_change(option.clone(), window, cx))
            }))
        },
    ))
}
