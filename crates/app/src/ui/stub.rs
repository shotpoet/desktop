//! 资产票：上方为分类栏与条码，下方为预览图、名称与时间，两侧在撕线处有半圆切口；悬停时分类栏沿撕线上移

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, SERIF, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::BoundsCell;
use crate::ui::wash::Wash as _;
use crate::ui::{WindowCallback, icon, tooltip};

const MARGIN: f32 = 12.;
/// 分类栏的高度、切口半径与圆角
const BAR: f32 = 28.;
/// 窄于此宽度时使用小票的圆角与比例
const SMALL: f32 = 260.;
/// 悬停时分类栏离开撕线的距离
const TEAR: f32 = 4.;
/// 条码各条的左边距、宽度与透明度
const BARS: [(f32, f32, f32); 31] = [
    (0., 1., 0.78),
    (2., 1., 0.41),
    (4., 1., 0.48),
    (6., 1., 0.41),
    (8., 1., 0.41),
    (10., 1., 0.41),
    (12., 1., 0.78),
    (14., 1., 0.78),
    (16., 2., 0.71),
    (19., 1., 0.48),
    (21., 1., 0.78),
    (23., 1., 0.78),
    (25., 1., 0.76),
    (27., 1., 0.41),
    (29., 1., 0.78),
    (31., 1., 0.78),
    (33., 1., 0.76),
    (35., 1., 0.41),
    (37., 1., 0.48),
    (39., 1., 0.41),
    (41., 1., 0.78),
    (43., 1., 0.41),
    (45., 1., 0.48),
    (47., 1., 0.48),
    (49., 1., 0.78),
    (51., 1., 0.41),
    (53., 1., 0.76),
    (55., 1., 0.78),
    (57., 1., 0.78),
    (59., 2., 0.71),
    (62., 2., 0.71),
];

/// 资产的分类，决定票的配色与图标
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Character,
    Scene,
    Prop,
    Style,
    Sound,
    Plain,
}

struct Ink {
    bar: Rgba,
    body: Rgba,
    edge: Rgba,
    text: Rgba,
}

impl Tint {
    fn ink(self, p: Palette) -> Ink {
        let [bar, body, edge, text] = match (self, p.dark) {
            (Self::Character, false) => [0xEDDCD4, 0xFCF6EC, 0xC7917D, 0x993E2A],
            (Self::Scene, false) => [0xDBE7E1, 0xF5F7EF, 0x87AC9B, 0x315F56],
            (Self::Prop, false) => [0xF1E4C8, 0xFCF7EA, 0xCEAB6A, 0x885B26],
            (Self::Style, false) => [0xE7DDE6, 0xF8F4F4, 0xB497AF, 0x6B4565],
            (Self::Sound, false) => [0xDAE2EA, 0xF4F6F5, 0x8FA4B8, 0x3A5570],
            (Self::Plain, false) => [0xE5DFD4, 0xFAF8F3, 0xBEB6AA, 0x625F59],
            (Self::Character, true) => [0x3B2620, 0x24201D, 0x7A4A3B, 0xE39A85],
            (Self::Scene, true) => [0x223029, 0x1F2320, 0x4A6B5D, 0x9CC7B5],
            (Self::Prop, true) => [0x372C1A, 0x24211B, 0x7A6236, 0xDDB877],
            (Self::Style, true) => [0x322735, 0x232023, 0x6B5168, 0xCDA9C7],
            (Self::Sound, true) => [0x222C36, 0x1F2224, 0x4B6076, 0xA3BDD6],
            (Self::Plain, true) => [0x2D2B26, 0x24231F, 0x5B564D, 0xB7B2A8],
        };

        Ink { bar: rgb(bar), body: rgb(body), edge: rgb(edge), text: rgb(text) }
    }

    pub fn glyph(self) -> &'static str {
        match self {
            Self::Character => "ticket-role",
            Self::Scene => "ticket-scene",
            Self::Prop => "ticket-prop",
            Self::Style => "palette",
            Self::Sound => "music",
            Self::Plain => "bookmark",
        }
    }
}

/// 圆角与撕线两端缺口的半径
fn corners(width: f32) -> (f32, f32) {
    if width < SMALL { (6., 3.6) } else { (12., 4.7) }
}

/// 预览图的高度：`290x162` 的比例，小票为 `204x112`
fn cover_height(width: f32) -> f32 {
    let ratio = if width < SMALL { 112. / 204. } else { 162. / 290. };
    ((width - MARGIN * 2.) * ratio).round()
}

/// 资产票的高度
pub fn height(width: f32) -> f32 {
    cover_height(width) + 100.
}

pub enum Cover {
    Image(Arc<Image>),
    Glyph(&'static str),
    /// 没有画面时的图标与说明
    Note(&'static str, SharedString),
}

struct Menu {
    cell: BoundsCell,
    tip: SharedString,
    overlay: Option<AnyElement>,
    on_open: WindowCallback,
}

#[derive(IntoElement)]
pub struct Stub {
    id: SharedString,
    width: f32,
    tint: Tint,
    glyph: &'static str,
    label: SharedString,
    title: SharedString,
    time: SharedString,
    cover: Cover,
    video: bool,
    menu: Option<Menu>,
    on_open: Option<WindowCallback>,
}

impl Stub {
    pub fn new(
        id: impl Into<SharedString>,
        width: f32,
        tint: Tint,
        label: impl Into<SharedString>,
        title: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            width,
            tint,
            glyph: tint.glyph(),
            label: label.into(),
            title: title.into(),
            time: SharedString::default(),
            cover: Cover::Glyph("type-image"),
            video: false,
            menu: None,
            on_open: None,
        }
    }

    pub fn glyph(mut self, glyph: &'static str) -> Self {
        self.glyph = glyph;
        self
    }

    pub fn time(mut self, time: impl Into<SharedString>) -> Self {
        self.time = time.into();
        self
    }

    pub fn cover(mut self, cover: Cover) -> Self {
        self.cover = cover;
        self
    }

    /// 预览图中间显示播放标记
    pub fn video(mut self, video: bool) -> Self {
        self.video = video;
        self
    }

    pub fn menu(
        mut self,
        cell: BoundsCell,
        tip: impl Into<SharedString>,
        overlay: Option<AnyElement>,
        on_open: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.menu = Some(Menu { cell, tip: tip.into(), overlay, on_open: Rc::new(on_open) });
        self
    }

    pub fn on_open(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }
}

/// 票的一部分：`upper` 为分类栏，否则为票身，撕线两端各缺四分之一圆
fn half(bounds: Bounds<Pixels>, upper: bool, mut path: PathBuilder) -> Option<Path> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let (radius, notch) = corners(w);
    let round = point(px(radius), px(radius));
    let bite = point(px(notch), px(notch));
    let (l, r) = (0.5, w - 0.5);

    if upper {
        path.move_to(at(l + radius, 0.5));
        path.line_to(at(r - radius, 0.5));
        path.arc_to(round, px(0.), false, true, at(r, 0.5 + radius));
        path.line_to(at(r, BAR - notch));
        path.arc_to(bite, px(0.), false, false, at(r - notch, BAR));
        path.line_to(at(l + notch, BAR));
        path.arc_to(bite, px(0.), false, false, at(l, BAR - notch));
        path.line_to(at(l, 0.5 + radius));
        path.arc_to(round, px(0.), false, true, at(l + radius, 0.5));
    } else {
        path.move_to(at(l + notch, BAR));
        path.line_to(at(r - notch, BAR));
        path.arc_to(bite, px(0.), false, false, at(r, BAR + notch));
        path.line_to(at(r, h - 0.5 - radius));
        path.arc_to(round, px(0.), false, true, at(r - radius, h - 0.5));
        path.line_to(at(l + radius, h - 0.5));
        path.arc_to(round, px(0.), false, true, at(l, h - 0.5 - radius));
        path.line_to(at(l, BAR + notch));
        path.arc_to(bite, px(0.), false, false, at(l + notch, BAR));
    }
    path.close();

    path.build().ok()
}

/// 票的描边：不含撕线
fn rim(bounds: Bounds<Pixels>, upper: bool) -> Option<Path> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));
    let (radius, notch) = corners(w);
    let round = point(px(radius), px(radius));
    let bite = point(px(notch), px(notch));
    let (l, r) = (0.5, w - 0.5);
    let mut path = PathBuilder::stroke(px(0.9));

    if upper {
        path.move_to(at(l + notch, BAR));
        path.arc_to(bite, px(0.), false, false, at(l, BAR - notch));
        path.line_to(at(l, 0.5 + radius));
        path.arc_to(round, px(0.), false, true, at(l + radius, 0.5));
        path.line_to(at(r - radius, 0.5));
        path.arc_to(round, px(0.), false, true, at(r, 0.5 + radius));
        path.line_to(at(r, BAR - notch));
        path.arc_to(bite, px(0.), false, false, at(r - notch, BAR));
    } else {
        path.move_to(at(r - notch, BAR));
        path.arc_to(bite, px(0.), false, false, at(r, BAR + notch));
        path.line_to(at(r, h - 0.5 - radius));
        path.arc_to(round, px(0.), false, true, at(r - radius, h - 0.5));
        path.line_to(at(l + radius, h - 0.5));
        path.arc_to(round, px(0.), false, true, at(l, h - 0.5 - radius));
        path.line_to(at(l, BAR + notch));
        path.arc_to(bite, px(0.), false, false, at(l + notch, BAR));
    }

    path.build().ok()
}

impl RenderOnce for Stub {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let ink = self.tint.ink(p);
        let hovered = window.use_keyed_state(SharedString::from(format!("{}-hover", self.id)), cx, |_, _| false);
        let open = self.menu.as_ref().is_some_and(|menu| menu.overlay.is_some());
        let over = *hovered.read(cx) || open;
        let lift = element_tween(window, cx, SharedString::from(format!("{}-lift", self.id)), if over { 1. } else { 0. }, 320, cubic_out);
        let (width, height) = (self.width, height(self.width));
        let grain = if p.dark { 0.05 } else { 0.18 };
        let (fill, edge, dash) = (ink.body, ink.edge.opacity(0.84), ink.text.opacity(0.61));
        let (bar, bar_edge) = (ink.bar, edge);
        let text = ink.text;
        let action = self.menu.map(|menu| {
            let press = menu.on_open.clone();
            let context = menu.on_open;
            let button = div()
                .id(SharedString::from(format!("{}-options", self.id)))
                .relative()
                .size(px(26.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .opacity(lift)
                .when(open, |button| button.bg(p.alpha2))
                .wash(p.alpha2)
                .child(menu.cell.track())
                .child(icon("more-dots", 18, p.secondary))
                .when(!open, |button| button.tooltip(tooltip::text(menu.tip)))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    press(window, cx);
                })
                .children(menu.overlay);

            (button, context)
        });
        let (button, context) = action.map_or((None, None), |(button, context)| (Some(button), Some(context)));
        let picture = match self.cover {
            Cover::Image(image) => {
                img(ImageSource::Image(image)).size_full().rounded(px(3.)).object_fit(ObjectFit::Cover).into_any_element()
            }
            Cover::Glyph(name) => icon(name, 36, ink.edge).into_any_element(),
            Cover::Note(glyph, text) => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .rounded(px(3.))
                .border_1()
                .border_color(p.border)
                .bg(p.background)
                .t_caption()
                .text_color(p.tertiary)
                .child(icon(glyph, 20, p.tertiary))
                .child(text)
                .into_any_element(),
        };

        let (radius, notch) = corners(width);
        div()
            .id(self.id)
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        if let Some(path) = half(bounds, false, PathBuilder::fill()) {
                            window.paint_path(path, fill);
                        }
                        if let Some(path) = rim(bounds, false) {
                            window.paint_path(path, edge);
                        }
                        let mut line = PathBuilder::stroke(px(0.75)).dash_array(&[px(2.8), px(3.6)]);
                        line.move_to(bounds.origin + point(px(9.), px(BAR + 0.5)));
                        line.line_to(bounds.origin + point(bounds.size.width - px(9.), px(BAR + 0.5)));
                        if let Ok(path) = line.build() {
                            window.paint_path(path, dash);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div().absolute().left_0().right_0().top(px(BAR + notch)).bottom_0().rounded_b(px(radius)).overflow_hidden().child(
                    img("images/paper.png")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded_b(px(radius))
                        .object_fit(ObjectFit::Cover)
                        .opacity(grain),
                ),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(-TEAR * lift))
                    .h(px(height))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                if let Some(path) = half(bounds, true, PathBuilder::fill()) {
                                    window.paint_path(path, bar);
                                }
                                if let Some(path) = rim(bounds, true) {
                                    window.paint_path(path, bar_edge);
                                }
                                let origin = bounds.origin + point(bounds.size.width - px(MARGIN + 64.), px(8.));
                                for (x, w, alpha) in BARS {
                                    let bar = Bounds::new(origin + point(px(x), px(0.)), size(px(w), px(12.)));
                                    window.paint_quad(gpui_kit::fill(bar, text.opacity(0.87 * alpha)));
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(14.))
                            .top(px(4.))
                            .h(px(20.))
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .font_family(SERIF)
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(13.5))
                            .line_height(px(20.))
                            .text_color(text)
                            .child(icon(self.glyph, 16, text))
                            .child(div().max_w(px(width - 130.)).truncate().child(self.label)),
                    ),
            )
            .child(
                div()
                    .absolute()
                    .left(px(MARGIN))
                    .top(px(BAR + 12.))
                    .w(px(width - MARGIN * 2.))
                    .h(px(cover_height(width)))
                    .rounded(px(3.))
                    .overflow_hidden()
                    .bg(p.alpha1)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(picture)
                    .when(self.video, |cover| {
                        cover.child(
                            div()
                                .absolute()
                                .left(px(8.))
                                .bottom(px(8.))
                                .size(px(24.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(8.))
                                .bg(p.shade())
                                .child(icon("play", 14, rgb(0xFFFFFF))),
                        )
                    })
                    .child(div().absolute().inset_0().rounded(px(3.)).border_1().border_color(if p.dark {
                        rgba(0xFFFFFF1A)
                    } else {
                        rgba(0x42341C3B)
                    })),
            )
            .child(
                div()
                    .absolute()
                    .left(px(MARGIN))
                    .right(px(MARGIN))
                    .bottom(px(12.))
                    .child(
                        div()
                            .h(px(22.))
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .t_name()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.primary)
                            .child(div().flex_1().min_w_0().truncate().child(self.title))
                            .children(button),
                    )
                    .child(
                        div().mt(px(2.)).h(px(16.)).t_stamp().text_color(if p.dark { p.secondary } else { rgb(0x675D50) }).child(self.time),
                    ),
            )
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |state, cx| {
                    *state = *over;
                    cx.notify();
                })
            })
            .when_some(context, |card, open| card.on_mouse_down(MouseButton::Right, move |_, window, cx| open(window, cx)))
            .when_some(self.on_open, |card, open| card.cursor_pointer().on_click(move |_, window, cx| open(window, cx)))
    }
}
