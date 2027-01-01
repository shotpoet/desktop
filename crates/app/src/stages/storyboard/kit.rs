//! 故事板用到的小部件：提示、浮层、菜单项、进度环与光斑

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::store::AppStore;
use crate::theme::{Palette, Typography};
use crate::ui::icon;
use crate::ui::wash::Wash as _;

/// 半透明的 `top` 叠在 `bottom` 上的颜色
pub fn over(top: Rgba, alpha: f32, bottom: Rgba) -> Rgba {
    Rgba {
        r: top.r * alpha + bottom.r * (1. - alpha),
        g: top.g * alpha + bottom.g * (1. - alpha),
        b: top.b * alpha + bottom.b * (1. - alpha),
        a: 1.,
    }
}

/// 卡身与吸顶缩略图条的底色：`surface` 85% 叠在 `background` 上
pub fn body_bg(p: Palette) -> Rgba {
    over(p.surface, 0.85, p.background)
}

pub fn alpha(color: Rgba, value: f32) -> Rgba {
    Rgba { a: color.a * value, ..color }
}

/// 悬停提示：`surface` 底、圆角 12、`shadow-popover`、最小高度 24、左右 8、`text-caption`
struct TipView {
    text: SharedString,
    palette: Palette,
}

impl Render for TipView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;

        div()
            .min_h(px(24.))
            .max_w(px(360.))
            .px(px(8.))
            .py(px(4.))
            .flex()
            .items_center()
            .rounded(px(12.))
            .bg(p.surface)
            .shadow(p.popover())
            .t_caption()
            .text_color(p.primary)
            .child(self.text.clone())
    }
}

/// 悬停 200ms 后显示的提示
pub trait Tip: StatefulInteractiveElement + Sized {
    fn tip(self, text: impl Into<SharedString>, p: Palette) -> Self {
        let text: SharedString = text.into();

        self.tooltip(move |_, cx| cx.new(|_| TipView { text: text.clone(), palette: p }).into())
    }
}

impl<T: StatefulInteractiveElement + Sized> Tip for T {}

/// 悬停预览：大图放在 `surface` 底的圆角弹层里
struct PreviewView {
    source: ImageSource,
    palette: Palette,
}

impl Render for PreviewView {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;

        div().p(px(4.)).rounded(px(12.)).bg(p.surface).shadow(p.popover()).child(
            div()
                .w(px(240.))
                .h(px(240.))
                .rounded(px(8.))
                .overflow_hidden()
                .child(img(self.source.clone()).size_full().object_fit(ObjectFit::Contain)),
        )
    }
}

pub trait Preview: StatefulInteractiveElement + Sized {
    fn preview(self, source: ImageSource, p: Palette) -> Self {
        self.tooltip(move |_, cx| cx.new(|_| PreviewView { source: source.clone(), palette: p }).into())
    }
}

impl<T: StatefulInteractiveElement + Sized> Preview for T {}

/// 弹出层的外观：圆角 20、`surface` 底、`shadow-popover`、内边距 8
pub fn popup_box(p: Palette) -> Div {
    div().v_flex().p(px(8.)).rounded(px(20.)).bg(p.surface).shadow(p.popover()).text_color(p.primary).t_body()
}

/// 一个菜单项：高 36、圆角 12、左右 8、间距 8
pub struct MenuRow {
    pub id: SharedString,
    pub leading: Option<AnyElement>,
    pub label: SharedString,
    pub trail: Option<SharedString>,
    pub checked: Option<bool>,
    pub disabled: bool,
    pub warning: bool,
    pub on_select: Option<crate::ui::WindowCallback>,
}

impl MenuRow {
    pub fn new(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            leading: None,
            label: label.into(),
            trail: None,
            checked: None,
            disabled: false,
            warning: false,
            on_select: None,
        }
    }

    pub fn leading(mut self, element: impl IntoElement) -> Self {
        self.leading = Some(element.into_any_element());
        self
    }

    pub fn trail(mut self, text: Option<SharedString>) -> Self {
        self.trail = text;
        self
    }

    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn warning(mut self) -> Self {
        self.warning = true;
        self
    }

    pub fn on_select(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }

    pub fn render(self, p: Palette) -> impl IntoElement {
        let checked = self.checked == Some(true);
        let handler = self.on_select.clone();
        let disabled = self.disabled;
        let color = if disabled {
            p.disabled
        } else if self.warning {
            p.warning
        } else {
            p.primary
        };

        div()
            .id(self.id)
            .h(px(36.))
            .mt(px(1.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(12.))
            .t_body()
            .text_color(color)
            .when(checked, |row| row.bg(p.surface_hover))
            .when(!disabled, |row| row.cursor_pointer().wash(p.surface_hover))
            .children(self.leading)
            .child(div().flex_1().min_w_0().truncate().child(self.label))
            .when_some(self.trail, |row, trail| row.child(div().flex_none().t_caption().text_color(p.tertiary).child(trail)))
            .when(self.checked.is_some(), |row| {
                row.child(div().w(px(16.)).h(px(16.)).flex_none().when(checked, |slot| slot.child(icon("check", 16, p.accent))))
            })
            .on_click(move |_, window, cx| {
                if disabled {
                    return;
                }

                if let Some(handler) = &handler {
                    handler(window, cx);
                }
            })
    }
}

/// 菜单里的分隔线：上下各 4 的间距
pub fn menu_separator(p: Palette) -> impl IntoElement {
    div().h(px(1.)).my(px(4.)).mx(px(-8.)).bg(p.alpha2).flex_none()
}

/// 菜单里的分组标题：高 28
pub fn menu_group(text: impl Into<SharedString>, p: Palette) -> impl IntoElement {
    div().h(px(28.)).flex_none().flex().items_center().px(px(8.)).t_caption().text_color(p.tertiary).child(text.into())
}

/// 窗口级的浮层：不随所在元素裁剪，铺满窗口，点击空白处时调用 `close`
pub fn modal_layer(
    window: &Window,
    backdrop: Option<Rgba>,
    close: impl Fn(&mut Window, &mut App) + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    let size = window.viewport_size();

    deferred(
        anchored().position(point(px(0.), px(0.))).position_mode(AnchoredPositionMode::Window).child(
            div()
                .id("storyboard-modal")
                .w(size.width)
                .h(size.height)
                .flex()
                .items_center()
                .justify_center()
                .occlude()
                .when_some(backdrop, |layer, color| layer.bg(color))
                .on_mouse_down(MouseButton::Left, move |_, window, cx| close(window, cx))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(content))
                .with_animation(
                    "modal-in",
                    Animation::new(Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                    |el, delta| el.opacity(delta),
                ),
        ),
    )
    .with_priority(2)
}

/// 触发元素下方（或上方）弹出的浮层：放在触发元素（`relative`）里，左对齐或右对齐触发元素，点击外部时调用 `close`
pub fn dropdown(
    side_top: bool,
    align_end: bool,
    trigger_height: f32,
    close: impl Fn(&mut Window, &mut App) + 'static,
    content: impl IntoElement,
) -> impl IntoElement {
    let anchor = match (side_top, align_end) {
        (false, false) => Anchor::TopLeft,
        (false, true) => Anchor::TopRight,
        (true, false) => Anchor::BottomLeft,
        (true, true) => Anchor::BottomRight,
    };

    div()
        .absolute()
        .w(px(0.))
        .h(px(0.))
        .when(align_end, |el| el.right_0())
        .when(!align_end, |el| el.left_0())
        .when(side_top, |el| el.top(px(-4.)))
        .when(!side_top, |el| el.top(px(trigger_height + 4.)))
        .child(
            deferred(
                anchored()
                    .anchor(anchor)
                    .position(point(px(0.), px(0.)))
                    .position_mode(AnchoredPositionMode::Local)
                    .snap_to_window_with_margin(px(16.))
                    .child(
                        div()
                            .id("dropdown-content")
                            .on_mouse_down_out(move |_, window, cx| close(window, cx))
                            .child(content)
                            .with_animation(
                                "dropdown-in",
                                Animation::new(Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                                |el, delta| el.opacity(delta),
                            ),
                    ),
            )
            .with_priority(1),
        )
}

/// 生成中的不定型进度环：20 的 `accent` 弧线旋转
pub fn progress_ring(id: impl Into<ElementId>, size: f32, color: Rgba) -> impl IntoElement {
    svg().path("icons/progress-ring.svg").size(px(size)).flex_none().text_color(color).with_animation(
        id,
        Animation::new(Duration::from_millis(1200)).repeat(),
        |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
    )
}

/// 一团模糊光斑：用大半径的投影模拟模糊，缓慢往返漂移
pub fn blob(
    id: impl Into<ElementId>,
    color: Rgba,
    size: Pixels,
    left: Option<Pixels>,
    top: Option<Pixels>,
    phase: f32,
) -> impl IntoElement {
    let glow = alpha(color, 0.55);

    div().absolute().when_some(left, |el, left| el.left(left)).when_some(top, |el, top| el.top(top)).w(size).h(size).child(
        div()
            .size_full()
            .rounded_full()
            .shadow(vec![BoxShadow {
                color: glow.into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(28.),
                spread_radius: px(0.),
                inset: false,
            }])
            .with_animation(id, Animation::new(Duration::from_millis(14000)).repeat().with_easing(ease_in_out), move |el, delta| {
                let wave = ((delta + phase) * std::f32::consts::TAU).sin();

                el.ml(px(wave * 18.)).mt(px((wave * 0.8) * 10.))
            }),
    )
}

pub(super) fn retry_quote(store: Entity<AppStore>, large: bool, limit: f32, p: Palette) -> AnyElement {
    credit_button("retry-quote", t("agent.storyboard.reloadQuote"), None, large, false, limit, p)
        .tooltip(crate::ui::tooltip::detail(t("agent.storyboard.reloadQuote"), t("agent.storyboard.quoteFailed")))
        .on_click(move |_, _, cx| store.update(cx, AppStore::requote))
        .into_any_element()
}

pub(super) fn quote_hint(label: String, credits: Option<i64>) -> String {
    match credits {
        Some(value) => format!("{label} · {} {}", t("agent.workspace.credits"), crate::ui::number::integer(value)),
        None => label,
    }
}

/// 带积分的主按钮：`accent` 底、`text.inverse` 文字，右侧为 12 的积分图标与积分；不可用时为 `disabled` 底
pub fn credit_button(
    id: impl Into<ElementId>,
    label: String,
    credits: Option<i64>,
    large: bool,
    disabled: bool,
    limit: f32,
    p: Palette,
) -> Stateful<Div> {
    let compact = limit < 180.;
    div()
        .id(id)
        .h(px(if large { 36. } else { 32. }))
        .max_w(px(limit))
        .px(px(if compact {
            10.
        } else if large {
            16.
        } else {
            12.
        }))
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(if compact { 4. } else { 8. }))
        .rounded(px(if large { 12. } else { 10. }))
        .t_body_strong()
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .text_color(p.inverse)
        .bg(if disabled { p.disabled } else { p.accent })
        .when(!disabled, |el| el.cursor_pointer().hover(|el| el.opacity(0.92)))
        .child(div().min_w_0().truncate().child(label))
        .when_some(credits.filter(|value| *value > 0), |el, value| {
            el.child(
                div()
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .t_caption()
                    .child(icon("credit", 12, p.inverse))
                    .child(div().max_w(px(56.)).truncate().child(crate::ui::compact_credits(value))),
            )
        })
}
