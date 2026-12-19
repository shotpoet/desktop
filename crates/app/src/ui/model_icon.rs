//! 模型的厂商图标，20 x 20：单色图标填充文字颜色、跟随主题，彩色图标按原色显示；没有厂商图标时按类型使用通用图标

use gpui_kit::*;
use shotpoet_core::api::models::{Kind, Model};

use crate::images::{Images, Thumb};
use crate::theme::Palette;
use crate::ui::icon;

/// 图标在缓存里的键：单色图标按深浅色各存一份
pub fn cache_key(url: &str, mono: bool, dark: bool) -> String {
    if mono { format!("{url}#{}", if dark { "dark" } else { "light" }) } else { url.to_owned() }
}

/// 单色图标的文件内容：把 `currentColor` 与黑色换成文字颜色
pub fn tint(bytes: &[u8], color: Rgba) -> Vec<u8> {
    let hex = format!("#{:02x}{:02x}{:02x}", (color.r * 255.) as u8, (color.g * 255.) as u8, (color.b * 255.) as u8);
    let text = String::from_utf8_lossy(bytes);

    text.replace("currentColor", &hex)
        .replace("\"#000000\"", &format!("\"{hex}\""))
        .replace("\"#000\"", &format!("\"{hex}\""))
        .replace("\"black\"", &format!("\"{hex}\""))
        .into_bytes()
}

pub fn model_icon(model: &Model, images: &Images, p: Palette) -> AnyElement {
    let generic = || icon(if model.kind == Kind::Video { "type-video" } else { "image-sparkle" }, 20, p.primary).into_any_element();
    let Some(info) = model.icon.as_ref().filter(|info| !info.url.is_empty()) else { return generic() };

    match images.get(&cache_key(&info.url, info.mono, p.dark)) {
        Some(Thumb::Ready(image)) => div()
            .w(px(20.))
            .h(px(20.))
            .flex_none()
            .child(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Contain))
            .into_any_element(),
        Some(Thumb::Failed) => generic(),
        _ => div().w(px(20.)).h(px(20.)).flex_none().into_any_element(),
    }
}

/// 模型可能不在目录里时的图标：没有模型时用图片的通用图标
pub fn model_icon_opt(model: Option<&Model>, images: &Images, p: Palette) -> AnyElement {
    match model {
        Some(model) => model_icon(model, images, p),
        None => icon("image-sparkle", 20, p.primary).into_any_element(),
    }
}
