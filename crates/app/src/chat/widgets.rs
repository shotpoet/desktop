//! 对话栏共用的小部件：转圈、按钮、菜单、提示与缩略图

use std::{sync::Arc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, Typography};
use crate::ui::icon;

pub fn alpha(color: Rgba, value: f32) -> Hsla {
    let color: Hsla = color.into();

    color.opacity(value)
}

/// 生成中的不定型进度环：`accent` 弧线持续旋转
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Rgba) -> impl IntoElement {
    svg()
        .path("icons/progress-ring.svg")
        .size(px(size))
        .flex_none()
        .text_color(color)
        .with_animation(id, Animation::new(Duration::from_millis(900)).repeat(), |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))))
}

/// 悬停提示
pub trait Tip: Sized {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl Tip for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();

        self.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
    }
}

/// 卡片里的主按钮：`accent` 底、高 36；不可用时底色为 `disabled`
pub fn primary_button(id: impl Into<ElementId>, label: impl Into<SharedString>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div().id(id).h(px(36.)).px(px(16.)).flex().items_center().justify_center().rounded_full().t_body_strong().text_color(p.inverse);

    if enabled { base.bg(p.accent).cursor_pointer().hover(|s| s.opacity(0.92)).child(label.into()) } else { base.bg(p.disabled).child(label.into()) }
}

/// 卡片底部的黑色实心按钮：`primary` 底、`surface` 字
pub fn solid_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div().id(id).h(px(36.)).min_w_0().px(px(16.)).flex().items_center().justify_center().gap(px(4.)).rounded_full().t_body_strong().text_color(p.surface).bg(p.primary);

    if enabled { base.cursor_pointer().hover(|s| s.opacity(0.9)) } else { base.opacity(0.4) }
}

/// 卡片底部的描边按钮：`surface` 底加 1px 描边、`secondary` 字
pub fn outline_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div().id(id).h(px(36.)).min_w_0().px(px(16.)).flex().items_center().justify_center().gap(px(4.)).rounded_full().t_body_strong().text_color(p.secondary).bg(p.surface).border_1().border_color(p.alpha2);

    if enabled { base.cursor_pointer().hover(|s| s.bg(p.surface_hover).text_color(p.primary)) } else { base.opacity(0.5) }
}

/// 卡片里无底色的次按钮：悬停为 `alpha1` 底
pub fn quiet_button(id: impl Into<ElementId>, enabled: bool, p: Palette) -> Stateful<Div> {
    let base = div().id(id).h(px(36.)).px(px(16.)).flex().items_center().justify_center().gap(px(4.)).rounded_full().t_body_strong().text_color(p.secondary);

    if enabled { base.cursor_pointer().hover(|s| s.bg(p.alpha1).text_color(p.primary)) } else { base.opacity(0.5) }
}

/// 弹出层：`surface` 底、圆角 20、弹层阴影、内边距 8
pub fn popup(p: Palette) -> Div {
    div().v_flex().p(px(8.)).rounded(px(20.)).bg(p.surface).shadow(p.popover()).occlude()
}

/// 菜单项：高 36、圆角 12、图标与文字相隔 8，悬停 `surface_hover`
pub fn menu_item(id: impl Into<ElementId>, name: Option<&'static str>, label: impl Into<SharedString>, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .text_color(p.primary)
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .when_some(name, |item, name| item.child(icon(name, 20, p.primary)))
        .child(div().min_w_0().flex_1().truncate().child(label.into()))
}

pub fn menu_separator(p: Palette) -> Div {
    div().h(px(1.)).mx(px(8.)).my(px(8.)).bg(p.surface_hover)
}

/// 点击弹层之外关闭：铺满父元素的透明遮挡层
pub fn backdrop(id: &'static str, on_close: impl Fn(&mut Window, &mut App) + 'static) -> impl IntoElement {
    deferred(div().id(id).absolute().top_0().left_0().size_full().on_mouse_down(MouseButton::Left, move |_, window, cx| on_close(window, cx)).on_mouse_down(MouseButton::Right, |_, _, _| {})).with_priority(1)
}

/// 缩略图：读到前与没有图时为底色加图标
pub fn thumb(image: Option<Arc<Image>>, width: Pixels, height: Pixels, radius: f32, fallback: &str, p: Palette) -> Div {
    let frame = div().w(width).h(height).flex_none().rounded(px(radius)).overflow_hidden().bg(p.surface_hover).flex().items_center().justify_center();

    match image {
        Some(image) => frame.child(img(ImageSource::Image(image)).w(width).h(height).object_fit(ObjectFit::Cover)),
        None => frame.child(icon(fallback, 16, p.tertiary)),
    }
}

/// 复制到剪贴板
pub fn copy_text(text: &str, cx: &mut App) {
    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
}
