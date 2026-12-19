//! 文本输入框：全圆角胶囊，高 36、`background` 底色、`border` 描边，聚焦时描边为 `accent`

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};

pub fn input(state: &Entity<InputState>, window: &Window, cx: &App) -> Div {
    let p = cx.theme();
    let focused = state.read(cx).focus_handle(cx).is_focused(window);

    div()
        .h(px(36.))
        .w_full()
        .min_w_0()
        .px(px(4.))
        .flex()
        .items_center()
        .rounded_full()
        .bg(p.background)
        .border_1()
        .border_color(if focused { p.accent } else { p.border })
        .t_body()
        .text_color(p.primary)
        .child(Input::new(state).appearance(false).bordered(false).focus_bordered(false))
}

/// 下划线式的就地编辑输入框：高 20、右对齐，只有底部 `border` 线
pub fn inline(state: &Entity<InputState>, width: f32, cx: &App) -> Div {
    let p = cx.theme();

    div()
        .h(px(20.))
        .w(px(width))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(p.border)
        .t_body()
        .text_color(p.primary)
        .child(Input::new(state).appearance(false).bordered(false).focus_bordered(false))
}
