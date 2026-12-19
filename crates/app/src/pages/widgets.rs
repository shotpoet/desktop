//! 外框、起始页与项目管理共用的小部件：整窗浮层、对话框外壳、按钮、开关、分段控件、弹出菜单与悬停提示，尺寸与配色取自旧客户端的组件

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 铺满窗口的浮层：绘制在其余内容之上，坐标原点为窗口左上角
pub fn overlay(window: &Window, child: impl IntoElement) -> AnyElement {
    let size = window.viewport_size();

    deferred(anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(div().w(size.width).h(size.height).child(child))).with_priority(10).into_any_element()
}

/// 对话框：遮罩 48% 黑，点击遮罩关闭，面板居中；`radius` 为面板圆角，`pad` 为内边距
pub fn dialog(window: &Window, p: Palette, width: f32, radius: f32, pad: f32, on_close: impl Fn(&mut Window, &mut App) + 'static, content: impl IntoElement) -> AnyElement {
    let on_close = std::rc::Rc::new(on_close);
    let close = on_close.clone();
    let available = (window.viewport_size().width - px(32.)).min(px(width));

    overlay(
        window,
        div()
            .id("dialog-backdrop")
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.overlay_image)
            .occlude()
            .on_click(move |_, window, cx| close(window, cx))
            .child(
                div()
                    .id("dialog-panel")
                    .v_flex()
                    .w(available)
                    .max_h(window.viewport_size().height - px(32.))
                    .overflow_hidden()
                    .rounded(px(radius))
                    .bg(p.surface)
                    .text_color(p.primary)
                    .shadow(p.dialog())
                    .p(px(pad))
                    .occlude()
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(content),
            ),
    )
}

/// 描边按钮：`surface` 底加 1px `border` 描边；`small` 为 28 高，否则 36 高
pub fn outline_button(id: impl Into<ElementId>, p: Palette, small: bool, label: impl Into<SharedString>) -> Stateful<Div> {
    let button = div().id(id).flex_none().flex().items_center().justify_center().rounded_full().bg(p.surface).text_color(p.primary).border_1().border_color(p.border).cursor_pointer();

    if small {
        button.h(px(28.)).px(px(12.)).t_caption().hover(|s| s.border_color(p.border_strong)).child(label.into())
    } else {
        button.h(px(36.)).px(px(16.)).t_body().hover(|s| s.border_color(p.border_strong)).child(label.into())
    }
}

/// 实心按钮：36 高，底色由调用方给出（深色用 `primary`，危险用 `warning`，主按钮用 `accent`）
pub fn solid_button(id: impl Into<ElementId>, p: Palette, background: Rgba, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .px(px(16.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(background)
        .text_color(p.inverse)
        .t_body_strong()
        .cursor_pointer()
        .hover(|s| s.opacity(0.9))
        .active(|s| s.opacity(0.8))
        .child(label.into())
}

/// 开关：32 x 20，关闭为 `border`，开启为 `accent`，滑块 16
pub fn switch(id: impl Into<ElementId>, p: Palette, checked: bool) -> Stateful<Div> {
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
}

/// 分段控件：轨道 `surface_hover`，选中项为 `surface` 底加浅投影；`columns` 为每行的项数
pub fn segmented<V: 'static>(
    id: &'static str,
    p: Palette,
    options: &[(String, String)],
    value: &str,
    columns: usize,
    cx: &mut Context<V>,
    on_change: impl Fn(&mut V, String, &mut Context<V>) + Clone + 'static,
) -> impl IntoElement {
    let columns = columns.max(1);
    let rows: Vec<Vec<(String, String)>> = options.chunks(columns).map(<[_]>::to_vec).collect();

    div().v_flex().gap(px(0.)).p(px(2.)).rounded(px(12.)).bg(p.surface_hover).children(rows.into_iter().enumerate().map(|(row, items)| {
        let count = items.len();

        div().h_flex().children(items.into_iter().enumerate().map(|(column, (key, label))| {
            let selected = key == value;
            let on_change = on_change.clone();
            let width = relative(1.0 / columns as f32);
            let _ = count;

            div()
                .id(SharedString::from(format!("{id}-{row}-{column}")))
                .w(width)
                .h(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .px(px(8.))
                .rounded(px(10.))
                .t_body()
                .text_color(p.primary)
                .cursor_pointer()
                .when(selected, |item| item.bg(p.surface).shadow(p.thumb()))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| on_change(this, key.clone(), cx)))
        }))
    }))
}

/// 弹出菜单的面板：圆角 20、`surface` 底、`popover` 阴影、内边距 8
pub fn popup(p: Palette, width: f32) -> Div {
    div().v_flex().w(px(width)).p(px(8.)).rounded(px(20.)).bg(p.surface).shadow(p.popover()).text_color(p.primary).occlude()
}

/// 菜单项：高 36、圆角 12，左侧 16 的图标，悬停 `surface_hover`
pub fn menu_item(id: impl Into<ElementId>, p: Palette, icon_name: &str, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .rounded(px(12.))
        .t_body()
        .cursor_pointer()
        .hover(|s| s.bg(p.surface_hover))
        .child(icon(icon_name, 20, p.primary))
        .child(div().flex_1().min_w_0().truncate().child(label.into()))
}

/// 菜单分隔线：左右各留 8，上下各留 8
pub fn menu_separator(p: Palette) -> Div {
    div().h(px(1.)).mx(px(8.)).my(px(8.)).bg(p.surface_hover)
}

/// 悬停提示：高 24、圆角 12、`surface` 底、`popover` 阴影，12 号字
pub struct Tip {
    label: SharedString,
    palette: Palette,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(24.)).px(px(8.)).flex().items_center().rounded(px(12.)).bg(self.palette.surface).shadow(self.palette.popover()).text_color(self.palette.primary).t_caption().whitespace_nowrap().child(self.label.clone())
    }
}

/// 给元素加悬停提示，悬停 200ms 后出现
pub trait TipExt: InteractiveElement + Sized + StatefulInteractiveElement {
    fn tip(mut self, label: impl Into<SharedString>, palette: Palette) -> Self {
        let label: SharedString = label.into();
        self.interactivity().tooltip_show_delay(std::time::Duration::from_millis(200));
        self.tooltip(move |_, cx| cx.new(|_| Tip { label: label.clone(), palette }).into())
    }
}

impl<T: InteractiveElement + StatefulInteractiveElement + Sized> TipExt for T {}

/// 描边：`shadow-ring`，浅色为 1px 的 30% 黑，深色为 1px 的 8% 浅色
pub fn ring(p: Palette) -> Vec<BoxShadow> {
    let (color, spread) = if p.dark { (rgba(0xF1EEE714), 1.) } else { (rgba(0x0000004D), 0.) };

    vec![BoxShadow { color: color.into(), offset: point(px(0.), px(0.)), blur_radius: px(if spread > 0. { 0. } else { 1. }), spread_radius: px(spread), inset: false }]
}
