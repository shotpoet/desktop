//! 外框、起始页与项目管理共用的小函数：整窗浮层、描边、日期与封面图；按钮、对话框、菜单、开关、分段控件、提示条与悬停提示用 `ui` 下的部件

use gpui_kit::*;
use shotpoet_core::agent::Output;

use crate::images::Images;
use crate::theme::Palette;
use crate::ui::paper::Cover;

/// 铺满窗口的浮层：绘制在其余内容之上，坐标原点为窗口左上角
pub fn overlay(window: &Window, child: impl IntoElement) -> AnyElement {
    overlay_at(window, 10, child)
}

pub fn overlay_at(window: &Window, priority: usize, child: impl IntoElement) -> AnyElement {
    let size = window.viewport_size();

    deferred(anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(div().w(size.width).h(size.height).child(child)))
        .with_priority(priority)
        .into_any_element()
}

/// 日期的中等写法：`2026年12月18日`、`Dec 18, 2026`、`18 dic 2026`
pub fn date_medium(iso: &str) -> String {
    let mut parts = iso.get(..10).unwrap_or_default().split('-').filter_map(|part| part.parse::<u32>().ok());
    let (Some(year), Some(month), Some(day)) = (parts.next(), parts.next(), parts.next()) else { return String::new() };

    match crate::i18n::language() {
        crate::i18n::Language::En => {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            format!("{} {day}, {year}", MONTHS[(month as usize).clamp(1, 12) - 1])
        }
        crate::i18n::Language::Es => {
            const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];
            format!("{day} {} {year}", MONTHS[(month as usize).clamp(1, 12) - 1])
        }
        _ => format!("{year}年{month}月{day}日"),
    }
}

fn thumbnail(images: &Images, path: &str) -> Option<Img> {
    match images.get(path) {
        Some(crate::images::Thumb::Ready(image)) => Some(img(ImageSource::Image(image)).size_full().object_fit(ObjectFit::Cover)),
        _ => None,
    }
}

/// 站内预览图，未加载时露出容器底色
pub fn cover(images: &Images, path: Option<&str>) -> AnyElement {
    path.and_then(|path| thumbnail(images, path)).map(IntoElement::into_any_element).unwrap_or_else(|| div().size_full().into_any_element())
}

/// 项目卡的封面：最近一张已读到的产物，没有时为空白
pub fn first_cover(images: &Images, covers: &[Output]) -> Cover {
    covers
        .iter()
        .filter_map(|output| output.image.as_deref())
        .find_map(|path| match images.get(path) {
            Some(crate::images::Thumb::Ready(image)) => Some(Cover::Image(image)),
            _ => None,
        })
        .unwrap_or(Cover::Blank)
}

/// 描边：`shadow-ring`，浅色为 1px 的 30% 黑，深色为 1px 的 8% 浅色
pub fn ring(p: Palette) -> Vec<BoxShadow> {
    let (color, spread) = if p.dark { (rgba(0xF1EEE714), 1.) } else { (rgba(0x0000004D), 0.) };

    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(if spread > 0. { 0. } else { 1. }),
        spread_radius: px(spread),
        inset: false,
    }]
}
