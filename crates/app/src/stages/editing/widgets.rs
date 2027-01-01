//! 剪辑区域的基础部件：按钮、分组、属性行、开关、分段控件、滑杆与数值框

use std::rc::Rc;
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{EditingStage, Gesture};
use crate::i18n::{Language, language};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::BoundsCell;
use crate::ui::{icon, tooltip};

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
        self.tooltip(tooltip::text(text))
    }
}

/// 面板里的图标按钮：32、圆角 8、图标 20；开启时 `surface_hover` 底、图标 `accent`，不可用时图标 `disabled`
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
        p.primary
    };
    let button = div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(active, |button| button.bg(p.surface_hover))
        .when(!disabled, |button| {
            button.cursor_pointer().hover(move |style| style.bg(p.surface_hover)).active(move |style| style.bg(p.surface_pressed))
        })
        .child(icon(name, 20, color));

    match shortcut {
        Some(shortcut) => button.tooltip(tooltip::keyed(label, shortcut.to_owned())),
        None => button.tip(label),
    }
}

/// 同 `tool_button`，图标 18
pub fn small_tool(id: impl Into<ElementId>, name: &str, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover))
        .active(move |style| style.bg(p.surface_pressed))
        .child(icon(name, 18, p.secondary))
        .tip(label)
}

/// 工具条里的竖分隔：1 x 16
pub fn divider(p: Palette) -> Div {
    div().mx(px(8.)).h(px(16.)).w(px(1.)).flex_none().bg(p.border)
}

/// 下拉按钮：高 32、圆角 8、左右 12，文字 14，箭头 16；`filled` 时为 `surface_hover` 底
pub fn drop_button(id: impl Into<ElementId>, label: impl IntoElement, filled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h_flex()
        .h(px(32.))
        .px(px(12.))
        .gap(px(8.))
        .items_center()
        .rounded(px(8.))
        .t_body()
        .text_color(p.primary)
        .whitespace_nowrap()
        .cursor_pointer()
        .when(filled, |button| button.bg(p.surface_hover).hover(move |style| style.bg(p.surface_pressed)))
        .when(!filled, |button| button.hover(move |style| style.bg(p.surface_hover)))
        .child(div().min_w_0().truncate().child(label))
        .child(icon("chevron-down", 16, p.primary))
}

/// 面板上稍亮一级的底色：`surface_hover` 的 45%
pub fn raised(p: Palette) -> Rgba {
    Rgba { a: 0.45, ..p.surface_hover }
}

/// 面板内的文字按钮：高 32、圆角 8，12 Medium，`raised` 底
pub fn soft_button(id: impl Into<ElementId>, glyph: Option<&str>, label: String, enabled: bool, p: Palette) -> Stateful<Div> {
    let color = if enabled { p.primary } else { p.disabled };

    div()
        .id(id)
        .h_flex()
        .h(px(32.))
        .px(px(10.))
        .gap(px(6.))
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(raised(p))
        .t_caption_strong()
        .text_color(color)
        .whitespace_nowrap()
        .when(enabled, |button| button.cursor_pointer().hover(move |style| style.bg(p.surface_pressed)))
        .children(glyph.map(|name| icon(name, 16, color)))
        .child(label)
}

/// 顶栏的按钮：高 32、圆角 8、左右 12、内容间距 8，`surface` 底加 1px 内描边，展开时描边为 `border_strong`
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
        .rounded(px(8.))
        .bg(p.surface)
        .t_body_strong()
        .text_color(p.primary)
        .cursor_pointer()
        .shadow(vec![inset_ring(if open { p.border_strong } else { p.border })])
        .hover(move |style| style.bg(p.surface_hover))
}

pub fn reset_button(id: impl Into<ElementId>, label: String, p: Palette) -> Stateful<Div> {
    tool_button(id, "reset", label, None, false, false, p)
}

/// 属性行的标签宽度：中文与日文 56，其余 84
fn label_width() -> f32 {
    if matches!(language(), Language::ZhCn | Language::ZhTw | Language::Ja) { 56. } else { 84. }
}

/// 属性行：左侧标签，右侧控件（可另带一个尾部控件），行高 32
pub fn field(label: String, trail: Option<AnyElement>, content: impl IntoElement, p: Palette) -> Div {
    // 按每个字的大致宽度估算，放不下时用悬停提示给出全文
    let wide: f32 = label.chars().map(|letter| if letter.is_ascii() { 6.2 } else { 12. }).sum();

    div()
        .h_flex()
        .w_full()
        .items_start()
        .gap(px(8.))
        .child(
            div()
                .id(SharedString::from(format!("field-{label}")))
                .w(px(label_width()))
                .h(px(32.))
                .flex_none()
                .h_flex()
                .items_center()
                .t_caption()
                .text_color(p.secondary)
                .child(div().min_w_0().truncate().child(label.clone()))
                .when(wide > label_width(), |row| row.tip(label)),
        )
        .child(div().flex_1().min_w_0().min_h(px(32.)).v_flex().justify_center().child(content))
        .children(trail)
}

/// 开关上的滑块：切换时平移 12
#[derive(IntoElement)]
struct Knob(ElementId, bool);

impl RenderOnce for Knob {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let at = element_tween(window, cx, self.0, if self.1 { 1. } else { 0. }, 220, cubic_out);

        div()
            .absolute()
            .inset_0()
            .child(div().absolute().inset_0().rounded_full().bg(p.primary).opacity(at))
            .child(div().absolute().top(px(2.)).left(px(2. + 12. * at)).size(px(16.)).rounded_full().bg(p.surface))
    }
}

/// 开关：32 x 20，关闭为 `border_strong`，开启为 `primary`，滑块 16
pub fn switch(id: impl Into<ElementId>, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .w(px(32.))
        .h(px(20.))
        .flex_none()
        .rounded_full()
        .cursor_pointer()
        .bg(p.border_strong)
        .child(Knob("knob".into(), on))
}

/// 分段控件的选中块：切换时滑到目标项
#[derive(IntoElement)]
struct Thumb {
    id: ElementId,
    index: usize,
    count: usize,
}

impl RenderOnce for Thumb {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let count = self.count.max(1) as f32;
        let at = element_tween(window, cx, self.id, self.index as f32, 320, cubic_out);

        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(at / count))
            .w(relative(1. / count))
            .rounded(px(8.))
            .bg(if p.dark { p.surface_hover } else { p.surface })
            .when(!p.dark, |thumb| thumb.shadow(p.thumb()))
    }
}

/// 分段控件：总高 36、圆角 12 的 `background` 凹槽，选项高 32、圆角 8
pub fn segmented(
    id: &str,
    options: Vec<(String, bool)>,
    p: Palette,
    on_pick: impl Fn(usize, &mut EditingStage, &mut Window, &mut Context<EditingStage>) + 'static,
    cx: &mut Context<EditingStage>,
) -> Stateful<Div> {
    let on_pick = Rc::new(on_pick);
    let count = options.len();
    let chosen = options.iter().position(|(_, active)| *active);
    let small = count > 3;

    div().id(SharedString::from(id.to_owned())).w_full().h(px(36.)).flex_none().p(px(2.)).rounded(px(12.)).bg(p.background).child(
        div().relative().size_full().h_flex().children(chosen.map(|index| Thumb { id: "thumb".into(), index, count })).children(
            options.into_iter().enumerate().map(|(index, (label, active))| {
                let on_pick = on_pick.clone();

                div()
                    .id(index)
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .px(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .map(|tab| match (small, active) {
                        (true, true) => tab.t_caption_strong(),
                        (true, false) => tab.t_caption(),
                        (false, true) => tab.t_body_strong(),
                        (false, false) => tab.t_body(),
                    })
                    .cursor_pointer()
                    .text_color(if active { p.primary } else { p.secondary })
                    .hover(move |style| style.text_color(p.primary))
                    .child(div().min_w_0().truncate().child(label))
                    .on_click(cx.listener(move |this, _, window, cx| on_pick(index, this, window, cx)))
            }),
        ),
    )
}

/// 文字页签：14，选中 Medium，下方 2 高的 `accent` 下划线随选中项滑动；行高 48
#[derive(IntoElement)]
pub struct Tabs {
    id: &'static str,
    labels: Vec<String>,
    selected: usize,
    on_pick: Rc<dyn Fn(usize, &mut Window, &mut App)>,
}

pub fn tabs(
    id: &'static str,
    labels: Vec<String>,
    selected: usize,
    cx: &mut Context<EditingStage>,
    on_pick: impl Fn(usize, &mut EditingStage, &mut Context<EditingStage>) + 'static,
) -> Tabs {
    let stage = cx.weak_entity();

    Tabs {
        id,
        labels,
        selected,
        on_pick: Rc::new(move |index, _, cx| {
            let _ = stage.update(cx, |this, cx| {
                on_pick(index, this, cx);
                cx.notify();
            });
        }),
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let count = self.labels.len();
        let cells = window
            .use_keyed_state((self.id, count), cx, |_, _| (0..count).map(|_| BoundsCell::default()).collect::<Vec<_>>())
            .read(cx)
            .clone();
        let at = element_tween(window, cx, SharedString::from(format!("{}-{count}-at", self.id)), self.selected as f32, 320, cubic_out);
        let marks = cells.clone();

        div()
            .id(self.id)
            .relative()
            .h(px(48.))
            .flex_none()
            .h_flex()
            .items_center()
            .px(px(16.))
            .gap(px(16.))
            .border_b_1()
            .border_color(p.border)
            .children(self.labels.into_iter().zip(cells).enumerate().map(|(index, (label, cell))| {
                let active = index == self.selected;
                let on_pick = self.on_pick.clone();

                div()
                    .id(index)
                    .relative()
                    .h_full()
                    .flex()
                    .items_center()
                    .map(|tab| if active { tab.t_body_strong() } else { tab.t_body() })
                    .text_color(if active { p.primary } else { p.secondary })
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .hover(move |style| style.text_color(p.primary))
                    .child(cell.track())
                    .child(label)
                    .on_click(move |_, window, cx| on_pick(index, window, cx))
            }))
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let (Some(from), Some(to)) = (marks.get(at.floor() as usize), marks.get(at.ceil() as usize)) else { return };
                        let (from, to) = (from.get(), to.get());
                        let share = at.fract();
                        let left = from.origin.x + (to.origin.x - from.origin.x) * share;
                        let width = from.size.width + (to.size.width - from.size.width) * share;
                        // 相对底部分隔线上方 6
                        let line = Bounds::new(point(left, bounds.origin.y + bounds.size.height - px(8.)), size(width, px(2.)));

                        window.paint_quad(fill(line, p.accent).corner_radii(px(1.)));
                    },
                )
                .absolute()
                .left_0()
                .top_0()
                .size_full(),
            )
    }
}

/// 开关切换的图标按钮：32、圆角 8，选中为 `surface_hover` 底、图标 `accent`
pub fn chip(id: impl Into<ElementId>, active: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .flex_1()
        .h_flex()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(px(8.))
        .t_caption()
        .text_color(if active { p.accent } else { p.primary })
        .bg(if active { p.surface_hover } else { p.background })
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_hover))
}

/// 正在输入的数值框
pub struct NumberEdit {
    target: SliderTarget,
    factor: f64,
}

/// 数值框：提示字母（可无）、显示的文字与换算倍数（显示值 = 取值 x 倍数）
pub struct Number {
    pub prefix: Option<&'static str>,
    pub shown: String,
    pub factor: f64,
}

impl EditingStage {
    /// 属性面板的分组：标题行高 32（折叠箭头、12 Semibold 标题与右侧按钮），行间距 8；点击标题折叠，高度与透明度一起过渡
    pub(super) fn group(
        &self,
        id: &'static str,
        title: String,
        trail: Vec<AnyElement>,
        children: Vec<AnyElement>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let toggled = self.folds.get(id).copied();
        let folded = toggled.unwrap_or(false);
        let key = format!("fold:{id}");
        let height = self.bounds_of(&key).map_or(0., |bounds| f32::from(bounds.size.height));
        let empty = children.is_empty();
        let angle = move |share: f32| Transformation::rotate(radians(-std::f32::consts::FRAC_PI_2 * share));
        let arrow = svg().path("icons/chevron-down.svg").size(px(20.)).text_color(p.secondary);
        let arrow = match toggled {
            None => arrow.into_any_element(),
            Some(folded) => arrow
                .with_animation(
                    SharedString::from(format!("fold-arrow-{id}-{folded}")),
                    Animation::new(Duration::from_millis(240)).with_easing(cubic_out),
                    move |arrow, t| arrow.with_transformation(angle(if folded { t } else { 1. - t })),
                )
                .into_any_element(),
        };
        let content = div().relative().flex_none().w_full().v_flex().gap(px(8.)).pt(px(8.)).child(self.measure(&key)).children(children);
        let body = match toggled {
            _ if empty => None,
            None => Some(content.into_any_element()),
            Some(folded) => Some(
                div()
                    .w_full()
                    .v_flex()
                    .overflow_hidden()
                    .child(content)
                    .with_animation(
                        SharedString::from(format!("fold-body-{id}-{folded}")),
                        Animation::new(Duration::from_millis(260)).with_easing(cubic_out),
                        move |body, t| {
                            let share = if folded { 1. - t } else { t };

                            if share >= 1. { body } else { body.h(px(height * share)).opacity(share) }
                        },
                    )
                    .into_any_element(),
            ),
        };

        div()
            .v_flex()
            .w_full()
            .px(px(11.))
            .pt(px(12.))
            .pb(px(14.))
            .child(
                div()
                    .h_flex()
                    .h(px(32.))
                    .flex_none()
                    .items_center()
                    .child(
                        div()
                            .id(SharedString::from(format!("fold-{id}")))
                            .h_flex()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .items_center()
                            .gap(px(6.))
                            .cursor_pointer()
                            .child(div().size(px(24.)).flex_none().flex().items_center().justify_center().child(arrow))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .t_caption_strong()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(p.primary)
                                    .child(title),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.folds.insert(id, !folded);
                                cx.notify();
                            })),
                    )
                    .child(div().h_flex().flex_none().gap(px(4.)).children(trail)),
            )
            .children(body)
    }

    /// 滑杆与数值框：轨道高 4、`border` 底，进度 `secondary`，滑块 12；双向取值的进度从零点画起。`id` 同时是量取位置的键
    #[allow(clippy::too_many_arguments)] // 滑杆的取值范围、显示与回调各为独立参数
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
    ) -> Div {
        self.scaled_slider(id, value, (min, max, step), Number { prefix: None, shown, factor: 1. }, p, apply, cx)
    }

    /// 取值为份额、显示为百分比的滑杆
    #[allow(clippy::too_many_arguments)]
    pub fn share_slider(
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
    ) -> Div {
        self.scaled_slider(id, value, (min, max, step), Number { prefix: None, shown, factor: 100. }, p, apply, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn scaled_slider(
        &self,
        id: &str,
        value: f64,
        (min, max, step): (f64, f64, f64),
        number: Number,
        p: Palette,
        apply: impl Fn(&mut EditingStage, f64, &mut Context<EditingStage>) + 'static,
        cx: &mut Context<Self>,
    ) -> Div {
        let share = |value: f64| if max > min { ((value - min) / (max - min)).clamp(0.0, 1.0) as f32 } else { 0.0 };
        let apply: SliderApply = Rc::new(apply);
        let key = format!("slider:{id}");
        let target = SliderTarget { key: key.clone(), min, max, step, apply };
        let width = self.bounds_of(&key).map_or(116.0, |bounds| f32::from(bounds.size.width));
        let center = |value: f64| 6. + (width - 12.) * share(value);
        let (from, to) = (if min < 0.0 && max > 0.0 { center(0.0) } else { 0. }, center(value));
        let drag = target.clone();

        div()
            .h_flex()
            .w_full()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .id(SharedString::from(key.clone()))
                    .group("slider")
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(32.))
                    .cursor_pointer()
                    .child(self.measure(&key))
                    .child(div().absolute().top(px(14.)).left_0().right_0().h(px(4.)).rounded_full().bg(p.border))
                    .child(
                        div()
                            .absolute()
                            .top(px(14.))
                            .left(px(from.min(to)))
                            .w(px((to - from).abs()))
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.secondary),
                    )
                    .child(knob(to, p))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.begin_slider(drag.clone(), event.position, window, cx);
                        }),
                    ),
            )
            .child(div().w(px(72.)).flex_none().child(self.number(target, value, number, p, cx)))
    }

    /// 数值框：高 32、圆角 8 的 `background` 凹槽；左右拖动逐级调整，点击后输入
    pub fn number(&self, target: SliderTarget, value: f64, number: Number, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let editing = self.number.as_ref().is_some_and(|edit| edit.target.key == target.key);
        let base = div()
            .id(SharedString::from(format!("number-{}", target.key)))
            .h_flex()
            .h(px(32.))
            .w_full()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .px(px(8.))
            .rounded(px(8.))
            .bg(p.background)
            .t_caption()
            .children(number.prefix.map(|prefix| div().flex_none().text_color(p.tertiary).child(prefix)));

        if editing {
            return base
                .shadow(vec![inset_ring(p.border_strong)])
                .child(div().flex_1().min_w_0().mx(px(-10.)).child(Input::new(&self.number_input).appearance(false)))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.number = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }
                }))
                .into_any_element();
        }

        let factor = number.factor;

        base.cursor_ew_resize()
            .hover(move |style| style.shadow(vec![inset_ring(p.border)]))
            .child(div().flex_1().min_w_0().truncate().text_color(p.primary).child(number.shown))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.gesture = Some(Gesture::Number {
                        target: target.clone(),
                        factor,
                        origin: f32::from(event.position.x),
                        start: value,
                        moved: false,
                    });
                    cx.notify();
                }),
            )
            .into_any_element()
    }

    /// 点击数值框后开始输入
    pub(super) fn edit_number(&mut self, target: SliderTarget, factor: f64, value: f64, window: &mut Window, cx: &mut Context<Self>) {
        let text = format!("{}", (value * factor * 100.0).round() / 100.0);

        self.number = Some(NumberEdit { target, factor });
        self.number_input.update(cx, |input, cx| {
            input.set_value(text, window, cx);
            input.focus(window, cx);
        });
        window.dispatch_action(Box::new(gpui_kit::component::input::SelectAll), cx);
        cx.notify();
    }

    /// 写入输入的数值，无法识别时保留原值
    fn finish_number(&mut self, cx: &mut Context<Self>) {
        let Some(NumberEdit { target, factor }) = self.number.take() else { return };
        let text = self.number_input.read(cx).value().to_string();
        let text: String = text.trim().chars().filter(|c| c.is_ascii_digit() || matches!(c, '.' | '-')).collect();

        if let Ok(value) = text.parse::<f64>() {
            (target.apply)(self, (value / factor).clamp(target.min, target.max), cx);
        }

        cx.notify();
    }

    pub(super) fn number_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let input = cx.new(|cx| InputState::new(window, cx));

        cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_number(cx);
            }
        })
        .detach();
        input
    }

    /// 时间轴工具条的缩放滑杆：宽 100，轨道高 4，滑块 12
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
        let target = SliderTarget { key: "slider:zoom".to_owned(), min, max, step: 0.01, apply };
        let center = 6. + 88. * progress;

        div()
            .id("zoom-slider")
            .relative()
            .w(px(100.))
            .h(px(32.))
            .flex_none()
            .cursor_pointer()
            .child(self.measure("slider:zoom"))
            .child(div().absolute().top(px(14.)).left_0().right_0().h(px(4.)).rounded_full().bg(p.border))
            .child(div().absolute().top(px(14.)).left_0().w(px(center)).h(px(4.)).rounded_full().bg(p.secondary))
            .child(knob(center, p))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.begin_slider(target.clone(), event.position, window, cx);
                }),
            )
    }
}

/// 滑杆的滑块：12 的圆，圆心在 `center`
fn knob(center: f32, p: Palette) -> Div {
    div()
        .absolute()
        .top(px(10.))
        .left(px(center - 6.))
        .size(px(12.))
        .rounded_full()
        .bg(if p.dark { p.primary } else { p.surface })
        .when(!p.dark, |knob| knob.shadow([vec![inset_ring(p.border_strong)], p.thumb()].concat()))
}

pub type SliderApply = Rc<dyn Fn(&mut EditingStage, f64, &mut Context<EditingStage>)>;

/// 滑杆与数值框的取值范围、步长与写入；`key` 为量取轨道位置的键
#[derive(Clone)]
pub struct SliderTarget {
    pub key: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub apply: SliderApply,
}
