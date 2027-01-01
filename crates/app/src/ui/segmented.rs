//! 分段控件：轨道 `surface_hover`，选中块 `surface` 加缩略图阴影，切换时滑到目标项；各项等宽，高 36

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};

type Change = Rc<dyn Fn(usize, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Segmented {
    id: &'static str,
    labels: Vec<SharedString>,
    icons: Vec<&'static str>,
    selected: Option<usize>,
    columns: usize,
    compact: bool,
    on_change: Change,
}

impl Segmented {
    /// 与 36 高的搜索框、按钮同排：整体高 36，文字 13
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }
}

pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(T, SharedString)>,
    value: &T,
    cx: &App,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Segmented {
    let columns = options.len();

    segmented_grid(id, options, &[], value, columns, cx, on_change)
}

/// 多行与带图标的分段控件：每行 `columns` 项，各项等宽、高 36；`icons` 与 `options` 一一对应（可为空），图标 20、与文字相隔 8
#[allow(clippy::too_many_arguments)]
pub fn segmented_grid<T: Clone + PartialEq + 'static>(
    id: &'static str,
    options: Vec<(T, SharedString)>,
    icons: &[&'static str],
    value: &T,
    columns: usize,
    _: &App,
    on_change: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Segmented {
    let selected = options.iter().position(|(option, _)| option == value);
    let (values, labels): (Vec<T>, Vec<SharedString>) = options.into_iter().unzip();

    Segmented {
        id,
        labels,
        icons: icons.to_vec(),
        selected,
        columns: columns.max(1),
        compact: false,
        on_change: Rc::new(move |index, window, cx| on_change(values[index].clone(), window, cx)),
    }
}

impl RenderOnce for Segmented {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let height = if self.compact { 32. } else { 36. };
        let radius = if self.compact { 9. } else { 10. };
        let columns = self.columns;
        let rows = self.labels.len().div_ceil(columns);
        let cell = relative(1. / columns as f32);
        // 选中块的位置以格为单位，行与列分别过渡
        let slot = self.selected.map(|index| {
            let (column, row) = ((index % columns) as f32, (index / columns) as f32);

            (
                element_tween(window, cx, (self.id, 10_000usize), column, 220, cubic_out),
                element_tween(window, cx, (self.id, 10_001usize), row, 220, cubic_out),
            )
        });

        div().id(self.id).w_full().p(px(2.)).rounded(px(radius + 2.)).bg(p.surface_hover).child(
            div()
                .relative()
                .w_full()
                .h(px(height * rows as f32))
                .children(slot.map(|(column, row)| {
                    div()
                        .absolute()
                        .left(relative(column / columns as f32))
                        .top(px(row * height))
                        .w(cell)
                        .h(px(height))
                        .rounded(px(radius))
                        .bg(p.slider())
                        .shadow(p.thumb())
                }))
                .children(self.labels.into_iter().enumerate().map(|(index, label)| {
                    let on_change = self.on_change.clone();
                    let selected = self.selected == Some(index);

                    div()
                        .id((self.id, index))
                        .absolute()
                        .left(relative((index % columns) as f32 / columns as f32))
                        .top(px((index / columns) as f32 * height))
                        .w(cell)
                        .h(px(height))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(8.))
                        .rounded(px(radius))
                        .map(|item| if self.compact { item.t_small() } else { item.t_body() })
                        .whitespace_nowrap()
                        .cursor_pointer()
                        .text_color(if selected { p.primary } else { p.secondary })
                        .when(!selected, |item| item.hover(|item| item.text_color(p.primary)))
                        .children(
                            self.icons.get(index).map(|name| crate::ui::icon(name, 20, if selected { p.primary } else { p.secondary })),
                        )
                        .child(label)
                        .on_click(move |_, window, cx| on_change(index, window, cx))
                })),
        )
    }
}
