//! 开关：32 x 20，关闭为 `border`，开启为 `accent`，滑块 16，切换时滑块带回弹地平移 12、底色 150ms 过渡

use gpui_kit::*;

use crate::theme::ThemeExt;
use crate::ui::motion::{ease_out, spring, tween};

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
    let knob = tween(window, &format!("switch-knob-{key}"), target, 400, spring);
    let color = tween(window, &format!("switch-color-{key}"), target, 150, ease_out);

    div()
        .id(id)
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .relative()
        .rounded_full()
        .cursor_pointer()
        .bg(mix(p.border, p.accent, color))
        .child(div().absolute().top(px(2.)).left(px(2. + 12. * knob)).size(px(16.)).rounded_full().bg(p.surface))
        .on_click(move |_, window, cx| on_change(!checked, window, cx))
}
