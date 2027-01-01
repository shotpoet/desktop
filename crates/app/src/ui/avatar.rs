//! 头像：有图片时铺满圆形，没有时在底色上显示名称的首字母；`secondary` 与 `tertiary` 为首字母的底色

use std::sync::Arc;

use gpui_kit::*;

use crate::theme::{Palette, Typography};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// 账户头像：首字母用 `Georgia` Bold
    Primary,
    Secondary,
    Tertiary,
}

/// 24、28、36、52 四种尺寸，字号分别为 caption、body、body、title
pub fn avatar(size: f32, name: &str, image: Option<Arc<Image>>, tone: Tone, p: Palette) -> Div {
    let initial = name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default();
    let base = div()
        .relative()
        .size(px(size))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .overflow_hidden()
        .rounded_full()
        .bg(match tone {
            Tone::Primary => p.primary,
            Tone::Secondary => p.secondary,
            Tone::Tertiary => p.tertiary,
        })
        .text_color(p.surface);
    let base = if size <= 24. {
        base.t_caption()
    } else if size >= 52. {
        base.t_title()
    } else {
        base.t_body()
    };

    let base = if tone == Tone::Primary {
        base.font_family("Georgia").font_weight(FontWeight::BOLD).text_size(px((size / 2.).round()))
    } else {
        base
    };

    base.child(initial)
        .children(image.map(|image| img(image).rounded_full().absolute().top_0().left_0().size_full().object_fit(ObjectFit::Cover)))
}
