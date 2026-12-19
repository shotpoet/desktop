//! 开关：32 x 20，关闭为 `border`，开启为 `accent`，滑块 16

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::ThemeExt;

pub fn switch(id: impl Into<ElementId>, checked: bool, cx: &App, on_change: impl Fn(bool, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let p = cx.theme();

    div()
        .id(id)
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .flex()
        .items_center()
        .p(px(2.))
        .rounded_full()
        .cursor_pointer()
        .bg(if checked { p.accent } else { p.border })
        .when(checked, |track| track.justify_end())
        .child(div().size(px(16.)).rounded_full().bg(p.surface))
        .on_click(move |_, window, cx| on_change(!checked, window, cx))
}
