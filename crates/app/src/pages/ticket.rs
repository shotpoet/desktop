//! 首页的创作区：票券形的面板，左侧为新建画布与输入框，右侧为导入文件；两部分之间是虚线与上下切口

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::t;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::motion::{cubic_out, element_tween};

const RADIUS: f32 = 20.;
const NOTCH: f32 = 8.;
const PADDING: f32 = 12.;
/// 新建画布卡的高度
const CANVAS: f32 = 210.;
/// 雕刻画的尺寸，靠右摆放；左侧的颗粒底纹按原尺寸平铺
const ART: f32 = 472.;
const GRAIN: f32 = 412.;
/// 标题占用的宽度，雕刻画从它右侧开始，放不下时裁去两侧
const TITLE: f32 = 216.;

/// 导入区的宽度，放不下时不显示
fn side_width(width: f32) -> Option<f32> {
    (width >= 780.).then(|| (width * 0.283).round().clamp(252., 420.))
}

/// 票券的轮廓：四角圆弧，`notch` 处上下各有一个半圆切口
fn outline(bounds: Bounds<Pixels>, notch: Option<f32>, mut path: PathBuilder) -> Option<Path> {
    let inset = 0.5;
    let (left, top) = (f32::from(bounds.left()) + inset, f32::from(bounds.top()) + inset);
    let (right, bottom) = (f32::from(bounds.right()) - inset, f32::from(bounds.bottom()) - inset);
    let at = |x: f32, y: f32| point(px(x), px(y));
    let corner = point(px(RADIUS), px(RADIUS));
    let bite = point(px(NOTCH), px(NOTCH));

    path.move_to(at(left + RADIUS, top));
    if let Some(x) = notch.map(|x| f32::from(bounds.left()) + x) {
        path.line_to(at(x - NOTCH, top));
        path.arc_to(bite, px(0.), false, false, at(x + NOTCH, top));
    }
    path.line_to(at(right - RADIUS, top));
    path.arc_to(corner, px(0.), false, true, at(right, top + RADIUS));
    path.line_to(at(right, bottom - RADIUS));
    path.arc_to(corner, px(0.), false, true, at(right - RADIUS, bottom));
    if let Some(x) = notch.map(|x| f32::from(bounds.left()) + x) {
        path.line_to(at(x + NOTCH, bottom));
        path.arc_to(bite, px(0.), false, false, at(x - NOTCH, bottom));
    }
    path.line_to(at(left + RADIUS, bottom));
    path.arc_to(corner, px(0.), false, true, at(left, bottom - RADIUS));
    path.line_to(at(left, top + RADIUS));
    path.arc_to(corner, px(0.), false, true, at(left + RADIUS, top));
    path.close();

    path.build().ok()
}

/// 票券面板：`composer` 与 `import` 为空时只显示新建画布
pub fn ticket(
    width: f32,
    composer: Option<AnyElement>,
    import: impl FnOnce(f32) -> AnyElement,
    window: &mut Window,
    cx: &mut App,
    on_canvas: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = cx.theme();
    let side = composer.as_ref().and_then(|_| side_width(width));
    let notch = side.map(|side| width - PADDING - side - PADDING);
    let (fill, edge, dash) = (p.panel(), p.panel_border(), if p.dark { rgb(0x5B564D) } else { p.border });
    let main = width - PADDING * 2. - side.map_or(0., |side| side + PADDING * 2.);

    div()
        .relative()
        .w(px(width))
        .child(div().absolute().inset_0().rounded(px(RADIUS)).shadow(p.floating(10.)))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if let Some(path) = outline(bounds, notch, PathBuilder::fill()) {
                        window.paint_path(path, fill);
                    }
                    if let Some(path) = outline(bounds, notch, PathBuilder::stroke(px(1.))) {
                        window.paint_path(path, edge);
                    }
                    if let Some(x) = notch {
                        let mut line = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(4.)]);
                        line.move_to(point(bounds.left() + px(x), bounds.top() + px(NOTCH + 6.)));
                        line.line_to(point(bounds.left() + px(x), bounds.bottom() - px(NOTCH + 6.)));
                        if let Ok(path) = line.build() {
                            window.paint_path(path, dash);
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .child(
            div()
                .relative()
                .w_full()
                .h_flex()
                .items_stretch()
                .gap(px(PADDING * 2.))
                .p(px(PADDING))
                .child(
                    div()
                        .w(px(main))
                        .flex_none()
                        .v_flex()
                        .gap(px(PADDING))
                        .child(blank_canvas(main, p, window, cx, on_canvas))
                        .children(composer),
                )
                .children(side.map(import)),
        )
}

/// 新建画布：深色底、颗粒与雕刻画
fn blank_canvas(
    width: f32,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let hovered = window.use_keyed_state("hero-canvas-hover", cx, |_, _| false);
    let over = *hovered.read(cx);
    let glow = element_tween(window, cx, "hero-canvas-glow", if over { 1. } else { 0. }, 240, cubic_out);
    let (left, art) = if p.dark {
        ("images/hero-dark-left.webp", "images/hero-dark-art.webp")
    } else {
        ("images/hero-light-left.webp", "images/hero-light-art.webp")
    };
    let art_width = ART.min(width - TITLE).max(0.);
    let tiles = ((width - art_width) / GRAIN).ceil().max(0.) as usize;
    let ground = if p.dark { rgb(0x0F0F0D) } else { rgb(0x191816) };
    let white = |alpha: f32| Rgba { a: alpha, ..rgb(0xFFFFFF) };

    div()
        .id("hero-canvas")
        .relative()
        .w_full()
        .h(px(CANVAS))
        .flex_none()
        .overflow_hidden()
        .rounded(px(12.))
        .bg(ground)
        .cursor_pointer()
        .children((0..tiles).map(|index| {
            let start = art_width + index as f32 * GRAIN;

            img(left)
                .absolute()
                .top_0()
                .right(px(start - 1.))
                .w(px((width - start + 1.).min(GRAIN)))
                .h(px(CANVAS))
                .object_fit(ObjectFit::Cover)
                .when(index + 1 == tiles, |tile| tile.rounded_l(px(12.)))
        }))
        .child(
            img(art)
                .absolute()
                .top_0()
                .right_0()
                .w(px(art_width))
                .h(px(CANVAS))
                .object_fit(ObjectFit::Cover)
                .rounded_r(px(12.))
                .opacity(0.86 + 0.14 * glow),
        )
        // 裁切后的左缘渐隐到底色
        .when(art_width < ART, |card| {
            card.child(div().absolute().top_0().bottom_0().right(px(art_width - 140.)).w(px(141.)).bg(linear_gradient(
                90.,
                linear_color_stop(ground, 0.),
                linear_color_stop(Rgba { a: 0., ..ground }, 1.),
            )))
        })
        .child(
            div()
                .absolute()
                .left(px(40.))
                .top(px(40.))
                .size(px(48.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(12.))
                .bg(white(0.26 + 0.14 * glow))
                .border_1()
                .border_color(white(0.45 + 0.35 * glow))
                .child(icon("plus", 24, rgb(0xFFFFFF))),
        )
        .child(
            div()
                .absolute()
                .left(px(40.))
                .top(px(112.))
                .v_flex()
                .gap(px(6.))
                .child(div().t_display().text_color(rgb(0xFAF8F3)).child(t("desktop.home.canvas")))
                .child(div().t_body().text_color(white(0.56)).child(t("desktop.home.canvasHint"))),
        )
        .child(div().absolute().inset_0().rounded(px(12.)).border_1().border_color(if p.dark {
            white(0.1 + 0.12 * glow)
        } else {
            Rgba { a: 0.35 - 0.2 * glow, ..rgb(0xFAF8F3) }
        }))
        .on_hover(move |over, _, cx| {
            hovered.update(cx, |state, cx| {
                *state = *over;
                cx.notify();
            })
        })
        .active(|card| card.opacity(0.94))
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// 导入文件：点阵底，点击选择文件，也可把文件拖到这里
pub fn import(width: f32, p: Palette, on_click: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let dot = if p.dark { rgba(0xF1EEE714) } else { rgba(0x19181617) };
    let accent = p.accent;

    div()
        .id("hero-import")
        .relative()
        .w(px(width))
        .flex_none()
        .rounded(px(12.))
        .bg(if p.dark { p.surface_pressed } else { p.background })
        .border_1()
        .border_color(p.panel_border())
        .cursor_pointer()
        .hover(|panel| panel.border_color(p.border_strong))
        .active(|panel| panel.bg(p.surface_hover))
        .drag_over::<ExternalPaths>(move |panel, _, _, _| panel.border_color(accent).bg(accent.opacity(0.08)))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let (columns, rows) = (f32::from(bounds.size.width) as i32 / 12, f32::from(bounds.size.height) as i32 / 12);
                    for row in 1..rows {
                        for column in 1..columns {
                            let origin = bounds.origin + point(px(column as f32 * 12. - 0.75), px(row as f32 * 12. - 0.75));
                            window.paint_quad(gpui_kit::fill(Bounds::new(origin, size(px(1.5), px(1.5))), dot).corner_radii(px(0.75)));
                        }
                    }
                },
            )
            .absolute()
            .size_full(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .v_flex()
                .justify_center()
                .px(px(if width < 320. { 24. } else { 40. }))
                .child(img(if p.dark { "images/import-dark.png" } else { "images/import-light.png" }).size(px(50.)).flex_none())
                .child(div().mt(px(20.)).t_display().text_color(p.primary).child(t("desktop.home.import")))
                .child(
                    div().mt(px(6.)).t_body().text_color(if p.dark { p.secondary } else { p.tertiary }).child(t("desktop.home.importHint")),
                ),
        )
        .on_click(move |_, window, cx| on_click(window, cx))
}
