//! 提示：悬停后在触发元素旁显示；简单提示一行名称，带说明的提示为标题与说明两行、宽 220；用法：`element.tooltip(tooltip::text(label))`

use gpui_kit::*;
use std::cell::Cell;

use crate::theme::{ThemeExt, Typography};

thread_local! {
    /// 最近一次按下时指针的位置
    static PRESSED: Cell<Option<Point<Pixels>>> = const { Cell::new(None) };
}

/// 按下后指针移开多远才重新显示提示
const AWAY: f32 = 4.;

/// 放在窗口根部，记录按下的位置；按下后打开的菜单与弹窗不会被触发元素的提示盖住
pub fn watch_presses() -> impl IntoElement {
    canvas(
        |_, _, _| {},
        |_, _, window, _| {
            window.on_mouse_event(|event: &MouseDownEvent, phase, _, _| {
                if phase.capture() {
                    PRESSED.set(Some(event.position));
                }
            });
        },
    )
    .absolute()
    .size_0()
}

struct Tip {
    label: SharedString,
    description: Option<SharedString>,
    /// 快捷键，显示在名称右侧
    key: Option<SharedString>,
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let at = window.mouse_position();
        if PRESSED.get().is_some_and(|pressed| (at - pressed).magnitude() < f64::from(AWAY)) {
            return div();
        }
        let p = cx.theme();
        let base = div().rounded(px(8.)).bg(p.panel()).text_color(p.primary).shadow(p.popover());

        match &self.description {
            Some(description) => base
                .w(px(220.))
                .p(px(8.))
                .child(div().t_caption_strong().child(self.label.clone()))
                .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(14.)).text_color(p.secondary).child(description.clone())),
            None => base
                .h(px(28.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(8.))
                .whitespace_nowrap()
                .t_caption()
                .child(self.label.clone())
                .children(self.key.clone().map(|key| div().text_color(p.tertiary).child(key))),
        }
    }
}

/// 一行名称的提示
pub fn text(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();

    move |_, cx| cx.new(|_| Tip { label: label.clone(), description: None, key: None }).into()
}

/// 名称与快捷键
pub fn keyed(label: impl Into<SharedString>, key: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (label, key) = (label.into(), key.into());
    move |_, cx| cx.new(|_| Tip { label: label.clone(), description: None, key: Some(key.clone()) }).into()
}

pub fn detail(label: impl Into<SharedString>, description: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (label, description) = (label.into(), description.into());
    move |_, cx| cx.new(|_| Tip { label: label.clone(), description: Some(description.clone()), key: None }).into()
}
