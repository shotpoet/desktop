//! 资产图的各种状态：生成中的占位、进度条与进度环、版本图片、出现的集的标签

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Asset;

use super::kit::{Kind, alpha, cycle};
use crate::i18n::{t, t_with};
use crate::images::Thumb;
use crate::store::{AppStore, assets::current_version};
use crate::theme::{Palette, Typography};
use crate::ui::motion::tick;
use crate::ui::{WindowCallback, icon};

fn ease_in_out(x: f32) -> f32 {
    if x < 0.5 { 2.0 * x * x } else { 1.0 - (-2.0 * x + 2.0).powi(2) / 2.0 }
}

fn lerp(a: f32, b: f32, x: f32) -> f32 {
    a + (b - a) * x
}

/// 不定型进度环：20 的 `accent` 弧线一边旋转一边伸缩
pub fn ring_spinner(p: Palette, size: f32, opacity: f32) -> impl IntoElement {
    let color = alpha(p.accent, opacity);
    let rotation = cycle(2.0);
    let phase = cycle(1.5);

    let ring = canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let unit = size / 20.0;
            let radius = 9.0 * unit;
            let center = bounds.center();
            let (dash, offset) = if phase < 0.5 {
                let u = ease_in_out(phase * 2.0);
                (lerp(0.5, 40.0, u), lerp(0.0, -15.75, u))
            } else {
                let u = ease_in_out((phase - 0.5) * 2.0);
                (40.0, lerp(-15.75, -55.8, u))
            };
            let start = -offset / 9.0 + rotation * std::f32::consts::TAU;
            let sweep = dash / 9.0;
            let steps = ((sweep * 12.0).ceil() as usize).max(2);
            let mut path = PathBuilder::stroke(px(2.0 * unit));

            for step in 0..=steps {
                let angle = start + sweep * step as f32 / steps as f32;
                let at = point(center.x + px(radius * angle.cos()), center.y + px(radius * angle.sin()));

                if step == 0 {
                    path.move_to(at);
                } else {
                    path.line_to(at);
                }
            }

            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    )
    .size_full();

    div().size(px(size)).flex_none().child(ring).child(tick("ring-tick"))
}

/// 光带每侧羽化的条数
const FEATHER: usize = 18;

/// 生成中的占位：`background` 底，一条模糊的 `surface` 斜向光带循环扫过；中央为 48 的类别图标与按进度切换的阶段文案
pub fn generating_cover(p: Palette, kind: Kind, progress: f32, opacity: f32, fade: Option<(usize, f32)>) -> AnyElement {
    let phase = ((progress / 25.0).floor() as usize).min(3);
    let t_loop = cycle(3.2);
    let travel = if t_loop < 0.75 { ease_in_out(t_loop / 0.75) } else { 1.0 };
    let band = p.surface;

    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .overflow_hidden()
        .bg(p.background)
        .opacity(opacity)
        .child(tick("cover-tick"))
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let width: f32 = bounds.size.width.into();
                    let height: f32 = bounds.size.height.into();
                    let left: f32 = bounds.origin.x.into();
                    let top: f32 = bounds.origin.y.into();
                    // 光带中心：从容器左侧外滑到右侧外
                    let center = left + width * 0.5 + width * lerp(-1.0, 1.0, travel);
                    let half = width * 0.77 * 0.5 * std::f32::consts::SQRT_2;
                    let soft = 25.0 * std::f32::consts::SQRT_2;
                    let slope = height * 1.0;
                    let core = (half - soft).max(0.0);
                    let strip = (half + soft - core) / FEATHER as f32;
                    let paint = |from: f32, to: f32, strength: f32, window: &mut Window| {
                        let bottom = top + height;
                        let mut path = PathBuilder::fill();

                        path.move_to(point(px(from), px(bottom)));
                        path.line_to(point(px(to), px(bottom)));
                        path.line_to(point(px(to + slope), px(top)));
                        path.line_to(point(px(from + slope), px(top)));
                        path.close();

                        if let Ok(path) = path.build() {
                            window.paint_path(path, alpha(band, strength));
                        }
                    };

                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        paint(center - core, center + core, 1.0, window);

                        for index in 0..FEATHER {
                            let near = core + index as f32 * strip;
                            let edge = ((half - near - strip * 0.5) / soft * 0.5 + 0.5).clamp(0.0, 1.0);
                            let strength = edge * edge * (3.0 - 2.0 * edge);

                            paint(center + near, center + near + strip, strength, window);
                            paint(center - near - strip, center - near, strength, window);
                        }
                    });
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px_4()
                .child(icon(kind.icon(), 48, p.disabled))
                .child(
                    div()
                        .relative()
                        .w(px(149.))
                        .max_w_full()
                        .t_caption()
                        .text_color(p.tertiary)
                        .text_center()
                        .child(div().opacity(fade.map_or(1.0, |(_, mix)| mix)).child(t(kind.phases()[phase])))
                        .when_some(fade, |text, (from, mix)| {
                            text.child(div().absolute().top_0().left_0().w_full().opacity(1.0 - mix).child(t(kind.phases()[from])))
                        }),
                ),
        )
        .into_any_element()
}

/// 生成进度条：高 32、圆角 10，1px `accent` 描边；内缩 3 为 `accent` 渐变的填充，左端 20 的取消按钮；百分比居中，被填充盖住的部分为白色
pub fn progress_bar(p: Palette, width: f32, progress: f32, cancelling: bool, on_cancel: Option<WindowCallback>) -> AnyElement {
    let value = progress.clamp(0.0, 100.0);
    let fill = (26.0f32).max((width - 6.0) * value / 100.0);
    let label = format!("{}%", value.floor() as i32);
    let light = Rgba {
        r: p.accent.r + (1.0 - p.accent.r) * 0.4,
        g: p.accent.g + (1.0 - p.accent.g) * 0.4,
        b: p.accent.b + (1.0 - p.accent.b) * 0.4,
        a: 1.0,
    };
    let enabled = on_cancel.is_some() && !cancelling;

    div()
        .relative()
        .w(px(width))
        .h(px(32.))
        .flex_none()
        .rounded(px(10.))
        .border_1()
        .border_color(p.accent)
        .child(
            div()
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .t_body()
                .text_color(p.accent)
                .child(label.clone()),
        )
        .child(div().absolute().top(px(2.)).left(px(2.)).h(px(26.)).w(px(fill)).rounded(px(7.)).bg(linear_gradient(
            90.,
            linear_color_stop(light, 0.),
            linear_color_stop(p.accent, 1.),
        )))
        .child(
            div().absolute().top_0().left(px(-1.)).h(px(30.)).w(px(fill + 3.0 + 1.0)).overflow_hidden().child(
                div()
                    .w(px(width - 2.0))
                    .ml(px(1.))
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .t_body()
                    .text_color(p.on_image)
                    .child(label),
            ),
        )
        .child(
            div()
                .id("cancel-generation")
                .absolute()
                .top(px(5.))
                .left(px(5.))
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(p.surface)
                .opacity(if enabled || on_cancel.is_none() && !cancelling { if on_cancel.is_some() { 1.0 } else { 0.6 } } else { 0.6 })
                .when(enabled, |button| button.cursor_pointer())
                .child(icon("close", 16, p.accent))
                .when_some(on_cancel.filter(|_| !cancelling), |button, handler| button.on_click(move |_, window, cx| handler(window, cx))),
        )
        .into_any_element()
}

fn tag_width(text: &str) -> f32 {
    8.0 + text.chars().map(|ch| if ch.is_ascii() { 7.0 } else { 12.0 }).sum::<f32>() * 0.92
}

/// 资产出现的集：`background` 底、圆角 6、高 20 的小标签，间距 4；`wrap` 时换行排完，否则排成一行、放不下时末尾为 `…`
pub fn episode_tags(p: Palette, numbers: &[i64], wrap: bool, width: f32) -> AnyElement {
    let labels: Vec<String> = numbers.iter().map(|number| t_with("agent.assets.episodeTag", &[("number", number.to_string())])).collect();
    let tag = |text: String| {
        div()
            .h(px(20.))
            .flex_none()
            .flex()
            .items_center()
            .px(px(4.))
            .rounded(px(6.))
            .bg(p.background)
            .t_caption()
            .text_color(p.tertiary)
            .child(text)
    };

    if wrap {
        return div().h_flex().flex_wrap().gap_x(px(4.)).gap_y(px(6.)).children(labels.into_iter().map(tag)).into_any_element();
    }

    let more = tag_width("…");
    let mut used = 0.0;
    let mut count = 0;

    for (index, label) in labels.iter().enumerate() {
        used += if index > 0 { 4.0 } else { 0.0 } + tag_width(label);

        let need = used + if index + 1 < labels.len() { 4.0 + more } else { 0.0 };

        if need <= width && count == index {
            count = index + 1;
        }
    }

    let hidden = count < labels.len();

    div()
        .h(px(20.))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .h_flex()
        .gap(px(4.))
        .children(labels.into_iter().take(count).map(tag))
        .when(hidden, |row| row.child(tag("…".to_owned())))
        .into_any_element()
}

/// 带图片缓存键的回调
pub type KeyCallback = Rc<dyn Fn(&str, &mut Window, &mut App)>;

/// 版本图片所在框里要显示的内容
pub struct ImageOptions {
    /// 版本号，不给时为当前版本
    pub number: Option<i64>,
    pub contain: bool,
    /// 点击图片（查看原图）：参数为原图缓存键
    pub on_open: Option<KeyCallback>,
    /// 本机文件缺失时可以重新指定位置
    pub relocatable: bool,
    /// 重新指定位置
    pub on_relocate: Option<KeyCallback>,
    /// 生成中的版本是否在图片框里直接画占位
    pub cover_pending: bool,
    /// 缩略图的长边档位
    pub edge: u32,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self { number: None, contain: false, on_open: None, relocatable: false, on_relocate: None, cover_pending: true, edge: 640 }
    }
}

fn centered(p: Palette, name: &'static str, color: Rgba, text: String) -> Div {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .v_flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .px(px(8.))
        .text_center()
        .t_caption()
        .text_color(color)
        .child(icon(name, 20, color))
        .child(text)
        .bg(p.surface_hover)
        .opacity(1.0)
}

/// 资产某个版本的图片，铺满所在的框：没有版本时为类别图标，生成中为占位，失败为提示，文件已删除时为占位与 `文件已移除`
pub fn asset_image(store: &AppStore, p: Palette, asset: &Asset, options: &ImageOptions) -> AnyElement {
    let version = match options.number {
        Some(number) => asset.versions.iter().find(|item| item.number == number),
        None => current_version(asset),
    };
    let Some(version) = version else {
        return div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(icon("image-sparkle", 20, p.tertiary))
            .into_any_element();
    };

    if version.status == "pending" {
        return if options.cover_pending {
            generating_cover(p, Kind::of(&asset.kind), store.version_progress(version), 1.0, None)
        } else {
            div().into_any_element()
        };
    }

    if version.status == "failed" {
        return div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .px(px(8.))
            .text_center()
            .t_caption()
            .text_color(p.warning)
            .child(icon("info", 20, p.warning))
            .child(t("agent.assets.failed"))
            .into_any_element();
    }

    let media = store.media(version);
    let local_missing = media.local_missing(&store.assets);
    let key = media.image_key(options.edge);

    if local_missing {
        let output = media.output.as_ref().map(|output| output.id.clone()).unwrap_or_default();
        let busy = store.assets.relocating.contains(&output);

        return div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .px(px(8.))
            .text_center()
            .t_caption()
            .text_color(p.tertiary)
            .child(icon("image-sparkle", 20, p.tertiary))
            .child(t("agent.local.missing"))
            .when(options.relocatable, |column| {
                column.child(
                    div()
                        .id(SharedString::from(format!("relocate-{output}")))
                        .mt(px(4.))
                        .h(px(28.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(9.))
                        .bg(p.surface)
                        .border_1()
                        .border_color(p.border)
                        .text_color(p.primary)
                        .opacity(if busy { 0.6 } else { 1.0 })
                        .when(!busy, |button| button.cursor_pointer().hover(|hover| hover.border_color(p.border_strong)))
                        .child(t("agent.local.relocate"))
                        .when_some(options.on_relocate.clone(), |button, handler| {
                            button.on_click(move |_, window, cx| handler(&output, window, cx))
                        }),
                )
            })
            .into_any_element();
    }

    if media.missing || key.is_none() {
        return centered(p, "image-sparkle", p.tertiary, t("agent.assets.fileRemoved")).into_any_element();
    }

    let key = key.unwrap_or_default();
    let image = match store.images.get(&key) {
        Some(Thumb::Ready(image)) => Some(image),
        _ => None,
    };
    let fit = if options.contain { ObjectFit::Contain } else { ObjectFit::Cover };
    let file = media.file_key().unwrap_or_default();

    let base = div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .when_some(image, |frame, image| frame.child(img(ImageSource::Image(image)).size_full().object_fit(fit)));

    match options.on_open.clone() {
        Some(open) => base.id("asset-image").on_click(move |_, window, cx| open(&file, window, cx)).into_any_element(),
        None => base.into_any_element(),
    }
}
