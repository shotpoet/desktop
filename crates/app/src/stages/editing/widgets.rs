//! 剪辑区域的基础部件：按钮、分组、字段、开关、分段控件与滑块

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::EditingStage;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 1px 内描边：`inset-ring`
pub fn inset_ring(color: impl Into<Hsla>) -> BoxShadow {
    BoxShadow { color: color.into(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(1.), inset: true }
}

/// 2px 内描边：`inset-ring-2`
pub fn inset_ring2(color: impl Into<Hsla>) -> BoxShadow {
    BoxShadow { color: color.into(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: true }
}

pub trait Tip: Sized {
    fn tip(self, text: impl Into<SharedString>) -> Self;
}

impl<T: StatefulInteractiveElement> Tip for T {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        let text: SharedString = text.into();

        self.tooltip(move |window, cx| Tooltip::new(text.clone()).build(window, cx))
    }
}

/// 时间轴工具条上的按钮：24 图标按钮，圆角 8、图标 16，不可用时为 `disabled`，开启的开关为 `accent`
pub fn tool_button(
    id: impl Into<ElementId>,
    name: &str,
    label: String,
    shortcut: Option<&str>,
    active: bool,
    disabled: bool,
    p: Palette,
) -> Stateful<Div> {
    let color = if disabled {
        p.disabled
    } else if active {
        p.accent
    } else {
        p.secondary
    };
    let tip = match shortcut {
        Some(shortcut) => format!("{label} {shortcut}"),
        None => label,
    };

    div()
        .id(id)
        .size(px(24.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(!disabled, |button| button.cursor_pointer().hover(move |style| style.bg(p.surface_hover)))
        .child(icon(name, 16, color))
        .tip(tip)
}

/// 顶栏的按钮：高 32、圆角 10、左右 12、内容间距 8，`surface` 底加 1px 内描边，悬停与展开时描边换成 `border`
pub fn pill(id: impl Into<ElementId>, open: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .h(px(32.))
        .min_w_0()
        .max_w(px(256.))
        .gap_2()
        .px(px(12.))
        .items_center()
        .rounded(px(10.))
        .bg(p.surface)
        .t_body_strong()
        .text_color(p.primary)
        .cursor_pointer()
        .shadow(vec![inset_ring(if open { p.border } else { p.alpha2 })])
        .hover(move |style| style.shadow(vec![inset_ring(p.border)]))
}

/// 属性面板的分组：标题行（可带还原）加内容
pub fn section(title: String, reset: Option<AnyElement>, children: Vec<AnyElement>, p: Palette) -> Div {
    div()
        .v_flex()
        .gap(px(12.))
        .child(
            div()
                .h_flex()
                .h(px(32.))
                .items_center()
                .justify_between()
                .child(div().t_body_strong().text_color(p.primary).child(title))
                .children(reset),
        )
        .children(children)
}

pub fn reset_button(id: impl Into<ElementId>, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(28.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(9.))
        .t_caption()
        .text_color(p.secondary)
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover).text_color(p.primary))
        .child(label)
}

/// 字段：说明文字（可带右侧控件）加控件
pub fn field(label: String, trail: Option<AnyElement>, content: impl IntoElement, p: Palette) -> Div {
    div()
        .v_flex()
        .gap(px(6.))
        .child(
            div()
                .h_flex()
                .h(px(20.))
                .items_center()
                .justify_between()
                .gap_2()
                .t_caption()
                .text_color(p.secondary)
                .child(label)
                .children(trail),
        )
        .child(content)
}

/// 开关：32 x 20，关闭为 `border`，开启为 `accent`，滑块 16
pub fn switch(id: impl Into<ElementId>, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .bg(if on { p.accent } else { p.border })
        .child(div().absolute().top(px(2.)).left(if on { px(14.) } else { px(2.) }).size(px(16.)).rounded_full().bg(p.surface))
}

/// 分段控件：轨道 `surface-hover`，选中块 `surface` 加 `shadow-thumb`
pub fn segmented(
    id: &str,
    options: Vec<(String, bool)>,
    p: Palette,
    on_pick: impl Fn(usize, &mut EditingStage, &mut Window, &mut Context<EditingStage>) + 'static,
    cx: &mut Context<EditingStage>,
) -> Div {
    let on_pick = Rc::new(on_pick);

    div().h_flex().p(px(2.)).rounded(px(12.)).bg(p.surface_hover).children(options.into_iter().enumerate().map(
        |(index, (label, active))| {
            let on_pick = on_pick.clone();

            div()
                .id(SharedString::from(format!("{id}-{index}")))
                .flex_1()
                .min_w_0()
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .t_body()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(p.primary)
                .when(active, |tab| tab.bg(p.slider()).shadow(p.thumb()))
                .child(label)
                .on_click(cx.listener(move |this, _, window, cx| on_pick(index, this, window, cx)))
        },
    ))
}

/// 开关切换的小标签：圆角 10，选中为 `primary` 底
pub fn chip(id: impl Into<ElementId>, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .flex_1()
        .h_flex()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(px(10.))
        .t_caption()
        .cursor_pointer()
        .when(active, |chip| chip.bg(p.primary).text_color(p.inverse))
        .when(!active, |chip| chip.bg(p.surface_hover).text_color(p.primary).hover(move |style| style.bg(p.surface_pressed)))
}

impl EditingStage {
    /// 属性面板的滑块：高 40 的圆角槽，填充段 `surface` 最小宽 28，右端是 12 宽的把手，当前值显示在填充段左侧；`id` 同时是量取位置的键
    #[allow(clippy::too_many_arguments)] // 滑块的取值范围、显示与回调各为独立参数
    pub fn slider(
        &self,
        id: &str,
        value: f64,
        min: f64,
        max: f64,
        step: f64,
        shown: String,
        p: Palette,
        apply: impl Fn(&mut EditingStage, f64, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let progress = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let apply: SliderApply = Rc::new(apply);
        let key = format!("slider:{id}");
        let target: SliderTarget = (key.clone(), min, max, step, apply, 0);
        let width = self.bounds_of(&key).map_or(240.0, |bounds| f32::from(bounds.size.width));
        let thumb_left = 18.0 + (width - 32.0) * progress;
        let text_width = shown.chars().count() as f32 * 8.0;
        let outside = 8.0 + text_width + 4.0 > thumb_left;

        div()
            .id(SharedString::from(key.clone()))
            .relative()
            .h(px(40.))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .cursor_ew_resize()
            .child(self.measure(&key))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(2.))
                    .h(px(36.))
                    .w(px(28. + (width - 4.0 - 28.0).max(0.0) * progress))
                    .rounded(px(10.))
                    .bg(p.surface),
            )
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(thumb_left))
                    .h(px(36.))
                    .w(px(12.))
                    .rounded_full()
                    .bg(p.surface)
                    .shadow([vec![inset_ring(p.border)], p.thumb()].concat()),
            )
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(if outside { 18.0 + 12.0 + 8.0 + (width - 32.0) * progress } else { 8.0 }))
                    .t_body()
                    .text_color(p.primary)
                    .whitespace_nowrap()
                    .child(shown),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin_slider(target.clone(), event.position, window, cx);
                }),
            )
    }

    /// 时间轴工具条的缩放滑块：宽 96，2 高的 `border` 轨道，12 的圆形把手
    pub fn zoom_slider(
        &self,
        value: f64,
        min: f64,
        max: f64,
        p: Palette,
        apply: impl Fn(&mut EditingStage, f64, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let progress = if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let apply: SliderApply = Rc::new(apply);
        let key = "slider:zoom".to_owned();
        let target: SliderTarget = (key.clone(), min, max, 0.01, apply, 1);
        let width = self.bounds_of(&key).map_or(96.0, |bounds| f32::from(bounds.size.width));

        div()
            .id("zoom-slider")
            .relative()
            .w(px(96.))
            .h(px(24.))
            .cursor_pointer()
            .child(self.measure(&key))
            .child(div().absolute().top(px(11.)).left_0().right_0().h(px(2.)).rounded_full().bg(p.border))
            .child(
                div()
                    .absolute()
                    .top(px(6.))
                    .left(px((width - 12.0) * progress))
                    .size(px(12.))
                    .rounded_full()
                    .bg(p.surface)
                    .shadow(vec![inset_ring(p.border)]),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin_slider(target.clone(), event.position, window, cx);
                }),
            )
    }
}

pub type SliderApply = Rc<dyn Fn(&mut EditingStage, f64, &mut Context<EditingStage>)>;
/// 键、最小值、最大值、步长、写入、取位置的方式（0 为属性面板的滑块，1 为缩放滑块）
pub type SliderTarget = (String, f64, f64, f64, SliderApply, u8);
