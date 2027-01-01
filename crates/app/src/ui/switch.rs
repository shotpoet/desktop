//! 开关：32 x 20，关闭为 `border_strong`，开启为 `primary`，滑块 16，切换时滑块平移 12，底色随之过渡

use gpui_kit::*;

use crate::theme::ThemeExt;
use crate::ui::motion::{cubic_out, tween};

fn mix(from: Rgba, to: Rgba, t: f32) -> Rgba {
    Rgba {
        r: from.r + (to.r - from.r) * t,
        g: from.g + (to.g - from.g) * t,
        b: from.b + (to.b - from.b) * t,
        a: from.a + (to.a - from.a) * t,
    }
}

pub fn switch(
    id: impl Into<ElementId>,
    checked: bool,
    window: &mut Window,
    cx: &App,
    on_change: impl Fn(bool, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = cx.theme();
    let id: ElementId = id.into();
    let key = format!("{id:?}");
    let target = if checked { 1. } else { 0. };
    let knob = tween(window, &format!("switch-{key}"), target, 220, cubic_out);

    div()
        .id(id)
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .relative()
        .rounded_full()
        .cursor_pointer()
        .bg(mix(p.border_strong, p.primary, knob))
        .child(div().absolute().top(px(2.)).left(px(2. + 12. * knob)).size(px(16.)).rounded_full().bg(p.surface))
        .on_click(move |_, window, cx| on_change(!checked, window, cx))
}
