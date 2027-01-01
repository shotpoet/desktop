//! 搜索框：高 36、圆角 12，获得焦点时描边为强调色，有内容时显示清除按钮

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::theme::{ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{icon, tooltip};

pub fn search(
    id: &'static str,
    state: &Entity<InputState>,
    width: f32,
    label: String,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement {
    let p = cx.theme();
    let focused = state.read(cx).focus_handle(cx).is_focused(window);
    let filled = !state.read(cx).value().is_empty();
    let clear = state.clone();
    let focus = state.clone();

    div()
        .id(id)
        .h(px(36.))
        .w(px(width))
        .flex_none()
        .h_flex()
        .items_center()
        .pl(px(8.))
        .pr(px(4.))
        .rounded(px(12.))
        .bg(p.panel())
        .border_1()
        .border_color(if focused { p.accent } else { p.panel_border() })
        .when(!focused, |field| field.hover(|field| field.border_color(p.border_strong)))
        .t_body()
        .cursor(CursorStyle::IBeam)
        .on_click(move |_, window, cx| focus.update(cx, |state, cx| state.focus(window, cx)))
        .child(icon("search", 18, if focused { p.primary } else { p.tertiary }))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .ml(px(-2.))
                .child(Input::new(state).appearance(false).bordered(false).focus_bordered(false).aria_label(label)),
        )
        .when(filled, |field| {
            field.child(
                div()
                    .id("search-clear")
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .cursor_pointer()
                    .wash(p.alpha1)
                    .tooltip(tooltip::text(t("common.clear")))
                    .child(icon("close", 14, p.secondary))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        clear.update(cx, |state, cx| state.set_value("", window, cx));
                    }),
            )
        })
}
