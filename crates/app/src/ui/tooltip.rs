//! 提示：悬停后在触发元素旁显示；简单提示一行名称，带说明的提示为标题与说明两行、宽 220；用法：`element.tooltip(tooltip::text(label))`

use gpui_kit::*;

use crate::theme::{ThemeExt, Typography};

struct Tip {
    label: SharedString,
    description: Option<SharedString>,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let base = div().rounded(px(12.)).bg(p.surface).text_color(p.primary).shadow(p.popover());

        match &self.description {
            Some(description) => base
                .w(px(220.))
                .p(px(8.))
                .child(div().t_caption_strong().child(self.label.clone()))
                .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(14.)).text_color(p.secondary).child(description.clone())),
            None => base.h(px(24.)).px(px(8.)).flex().items_center().whitespace_nowrap().t_caption().child(self.label.clone()),
        }
    }
}

/// 一行名称的提示
pub fn text(label: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let label = label.into();

    move |_, cx| cx.new(|_| Tip { label: label.clone(), description: None }).into()
}

/// 标题加说明的提示
pub fn described(
    label: impl Into<SharedString>,
    description: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let (label, description) = (label.into(), description.into());

    move |_, cx| cx.new(|_| Tip { label: label.clone(), description: Some(description.clone()) }).into()
}
