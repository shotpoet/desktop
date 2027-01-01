//! 图片编辑的浮动条、参数面板与其中的控件。条高 40，条内按钮 32，分隔线 1 x 16

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::{
    theme::{Palette, Typography},
    ui::{icon, menu, number, popup::BoundsCell, tooltip},
};

pub(in crate::canvas) const BAR: f32 = 40.;
const BUTTON: f32 = 32.;

/// 点击关闭按钮，退出编辑
pub(in crate::canvas) struct Leave;

/// 已打开的下拉菜单与触发按钮的位置
pub(in crate::canvas) type Opened = Option<(Bounds<Pixels>, Entity<menu::MenuView>)>;

pub(in crate::canvas) fn bar(id: &'static str, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(BAR))
        .p(px(3.))
        .gap(px(4.))
        .rounded(px(12.))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .shadow(p.node())
        .text_color(p.primary)
        .occlude()
}

pub(in crate::canvas) fn panel(id: &'static str, width: f32, radius: f32, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(px(width))
        .rounded(px(radius))
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .shadow(p.maker())
        .text_color(p.primary)
        .occlude()
}

pub(in crate::canvas) fn rule(p: Palette) -> Div {
    div().w(px(1.)).h(px(16.)).mx(px(4.)).flex_none().bg(p.alpha2)
}

fn base(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(BUTTON))
        .rounded(px(8.))
        .when(!enabled, |d| d.opacity(0.36))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(p.surface_hover)).active(|d| d.bg(p.surface_pressed)))
}

/// 只显示图标的按钮，`on` 为当前选用的工具
pub(in crate::canvas) fn glyph(id: impl Into<ElementId>, name: &str, label: String, on: bool, enabled: bool, p: Palette) -> Stateful<Div> {
    base(id, enabled, p)
        .w(px(BUTTON))
        .justify_center()
        .when(on, |d| d.bg(p.surface_hover))
        .child(icon(name, 20, p.primary))
        .tooltip(tooltip::text(label))
}

/// 图标加文字的按钮
pub(in crate::canvas) fn press(id: impl Into<ElementId>, name: &str, label: String, enabled: bool, p: Palette) -> Stateful<Div> {
    base(id, enabled, p).pl(px(8.)).pr(px(12.)).gap(px(6.)).child(icon(name, 20, p.primary)).child(div().flex_none().t_body().child(label))
}

/// 下拉按钮，`height` 为 32 时用在浮动条里，36 时用在面板里
pub(in crate::canvas) fn select(
    id: impl Into<ElementId>,
    glyph: Option<&str>,
    label: impl Into<SharedString>,
    enabled: bool,
    anchor: &BoundsCell,
    p: Palette,
) -> Stateful<Div> {
    base(id, enabled, p)
        .pl(px(if glyph.is_some() { 8. } else { 12. }))
        .pr(px(8.))
        .gap(px(6.))
        .child(anchor.track())
        .children(glyph.map(|name| icon(name, 20, p.primary)))
        .child(div().min_w_0().truncate().t_body().child(label.into()))
        .child(icon("chevron-down", 16, p.primary))
}

/// 提交按钮：积分在前，动作在后。不可提交时仍可点击，由调用方说明原因
pub(in crate::canvas) fn spend(
    id: &'static str,
    height: f32,
    credits: Option<i64>,
    action: String,
    blocked: bool,
    p: Palette,
) -> Stateful<Div> {
    let label = match credits {
        Some(credits) if credits > 0 => format!("{} {action}", number::integer(credits)),
        _ => action,
    };
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(height))
        .pl(px(if height > BUTTON { 12. } else { 8. }))
        .pr(px(12.))
        .gap(px(6.))
        .rounded(px(8.))
        .bg(if blocked { p.disabled } else { p.accent })
        .text_color(if blocked { p.surface } else { p.on_image })
        .cursor_pointer()
        .when(!blocked, |d| d.hover(|d| d.opacity(0.9)))
        .child(icon("credit-solid", 20, if blocked { p.surface } else { p.on_image }))
        .child(div().flex_none().t_body_strong().child(label))
}

/// 条内的黑色确认按钮
pub(in crate::canvas) fn confirm(id: &'static str, label: String, blocked: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(BUTTON))
        .px(px(12.))
        .rounded(px(8.))
        .bg(if blocked { p.disabled } else { p.primary })
        .text_color(p.surface)
        .t_body()
        .cursor_pointer()
        .when(!blocked, |d| d.hover(|d| d.opacity(0.88)))
        .child(label)
}

/// 滑杆：轨道高 4，两端各留 4，滑块 16
pub(in crate::canvas) fn rail(id: impl Into<ElementId>, fraction: f32, bounds: &BoundsCell, p: Palette) -> Stateful<Div> {
    rail_from(id, 0., fraction, bounds, p)
}

/// 已调节的部分从 `zero` 处算起，用于可正可负的数值
pub(in crate::canvas) fn rail_from(id: impl Into<ElementId>, zero: f32, fraction: f32, bounds: &BoundsCell, p: Palette) -> Stateful<Div> {
    let filled = div()
        .absolute()
        .top_0()
        .left(relative(zero.min(fraction)))
        .w(relative((fraction - zero).abs()))
        .h_full()
        .rounded(px(2.))
        .bg(p.primary);
    let knob = div()
        .absolute()
        .left(relative(fraction))
        .top(px(-6.))
        .ml(px(-8.))
        .size(px(16.))
        .rounded_full()
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .shadow(p.thumb());
    div().id(id).relative().w_full().h(px(24.)).cursor_pointer().child(bounds.track()).child(
        div().absolute().left(px(4.)).right(px(4.)).top(px(10.)).h(px(4.)).rounded(px(2.)).bg(p.surface_pressed).child(filled).child(knob),
    )
}

pub(in crate::canvas) fn rail_fraction(x: Pixels, bounds: &BoundsCell) -> f32 {
    let rail = bounds.get();
    ((x - rail.origin.x - px(4.)) / (rail.size.width - px(8.)).max(px(1.))).clamp(0., 1.)
}

/// 下拉菜单里的单选项
pub(in crate::canvas) fn choice<T: 'static>(
    label: impl Into<SharedString>,
    checked: bool,
    cx: &Context<T>,
    apply: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> menu::Entry {
    let target = cx.weak_entity();
    menu::Entry::Item(
        menu::Item::new(label, move |window, cx| {
            let _ = target.update(cx, |this, cx| {
                apply(this, window, cx);
                cx.notify();
            });
        })
        .checked(checked),
    )
}

/// 下拉菜单里的操作项
pub(in crate::canvas) fn action<T: 'static>(
    glyph: &'static str,
    label: String,
    enabled: bool,
    cx: &Context<T>,
    apply: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) -> menu::Entry {
    let target = cx.weak_entity();
    let mut item = menu::Item::new(label, move |window, cx| {
        let _ = target.update(cx, |this, cx| {
            apply(this, window, cx);
            cx.notify();
        });
    })
    .icon(glyph);
    item.disabled = !enabled;
    menu::Entry::Item(item)
}

/// 面板右上角的关闭按钮
pub(in crate::canvas) fn close(id: &'static str, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(|d| d.bg(p.surface_hover))
        .child(icon("close", 16, p.primary))
        .tooltip(tooltip::text(label))
}
