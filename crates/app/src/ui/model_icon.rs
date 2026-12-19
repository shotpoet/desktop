//! 模型的厂商图标：20 x 20，没有厂商图标或还没读到时按类型使用通用图标

use gpui_kit::*;
use shotpoet_core::api::models::{Kind, Model};

use crate::images::{Images, Thumb};
use crate::theme::Palette;
use crate::ui::icon;

pub fn model_icon(model: Option<&Model>, images: &Images, p: Palette) -> AnyElement {
    let generic = |kind: Option<Kind>| icon(if kind == Some(Kind::Video) { "type-video" } else { "image-sparkle" }, 20, p.primary).into_any_element();
    let Some(model) = model else { return generic(None) };

    match model.icon.as_ref().and_then(|icon| images.get(&icon.url)) {
        Some(Thumb::Ready(image)) => img(image).size(px(20.)).flex_none().object_fit(ObjectFit::Contain).into_any_element(),
        _ => generic(Some(model.kind)),
    }
}
