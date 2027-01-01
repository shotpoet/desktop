//! 外框、起始页与项目管理共用的小函数：整窗浮层、描边、日期与封面图；按钮、对话框、菜单、开关、分段控件、提示条与悬停提示用 `ui` 下的部件

use gpui_kit::component::input::{Input, InputState};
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

fn local(millis: i64) -> chrono::DateTime<chrono::Local> {
    chrono::DateTime::from_timestamp_millis(millis).unwrap_or_default().with_timezone(&chrono::Local)
}

/// 文件夹的创建日期：`2026年 12月23日`
pub fn date_folder(millis: i64) -> String {
    let at = local(millis);

    match crate::i18n::language() {
        crate::i18n::Language::En | crate::i18n::Language::Es => date_medium(&at.format("%Y-%m-%d").to_string()),
        _ => at.format("%Y年 %-m月%-d日").to_string(),
    }
}

/// 修改时间：一天内为 `5 分钟前`，更早为 `12 月 22 日`
pub fn when(value: &str) -> String {
    let Some(at) = crate::chat::time::parse_millis(value) else { return String::new() };
    let minutes = (crate::chat::time::now_millis() - at) / 60_000;
    let count = |key: &str, count: i64| crate::i18n::t_with(key, &[("count", count.to_string())]);

    match minutes {
        ..1 => crate::i18n::t("desktop.time.now"),
        1..60 => count("desktop.time.minutes", minutes),
        60..1440 => count("desktop.time.hours", minutes / 60),
        // 半年以内不带年份
        1440..259_200 => date_line(at, false),
        _ => date_heading(at),
    }
}

/// 票券上的时间：`2026.12.23  17:42`
pub fn date_stamp(millis: i64) -> String {
    local(millis).format("%Y.%m.%d  %H:%M").to_string()
}

/// 按天分组的标题：`12 月 21 日`，不是今年时带年份
pub fn date_heading(millis: i64) -> String {
    date_line(millis, local(millis).format("%Y").to_string() != chrono::Local::now().format("%Y").to_string())
}

fn date_line(millis: i64, past: bool) -> String {
    let at = local(millis);

    match crate::i18n::language() {
        crate::i18n::Language::En => at.format(if past { "%b %-d, %Y" } else { "%b %-d" }).to_string(),
        crate::i18n::Language::Es => at.format(if past { "%-d/%-m/%Y" } else { "%-d/%-m" }).to_string(),
        _ => at.format(if past { "%Y 年 %-m 月 %-d 日" } else { "%-m 月 %-d 日" }).to_string(),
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

/// 卡片里的改名输入框：文字与名称对齐，描边为强调色
pub(super) fn rename_field(
    state: &Entity<InputState>,
    label: String,
    p: Palette,
    on_key: impl Fn(&KeyDownEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .relative()
        .h(px(22.))
        .w_full()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(on_key)
        .child(
            div()
                .absolute()
                .left(px(-7.))
                .right(px(-2.))
                .top(px(-3.))
                .h(px(26.))
                .flex()
                .items_center()
                .overflow_hidden()
                .rounded(px(8.))
                .bg(p.panel())
                .border_1()
                .border_color(p.accent)
                .child(
                    div()
                        .w_full()
                        .mx(px(-4.))
                        .child(Input::new(state).text_size(px(16.)).appearance(false).bordered(false).aria_label(label)),
                ),
        )
        .into_any_element()
}
