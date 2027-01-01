//! 项目卡：三张错开叠放的纸，最上面一张依次为装订条、封面、名称与信息；悬停时卡片上移、下面的纸错开更多

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::popup::BoundsCell;
use crate::ui::{WindowCallback, icon, tooltip};

/// 网格里每张卡的最小宽度与间距
pub const MIN_WIDTH: f32 = 264.;
pub const GAP: f32 = 16.;
/// 装订条的高度
const BINDING: f32 = 16.;
/// 封面与纸边的距离、封面上沿与卡片上沿的距离
const MARGIN: f32 = 8.;
const COVER_TOP: f32 = 24.;
/// 叠放的纸露出的宽度
const STACK: f32 = 4.;
/// 悬停时上移与错开的距离
const LIFT: f32 = 3.;

/// 封面的宽高：`294x168` 的比例
pub fn cover_size(width: f32) -> (f32, f32) {
    let inner = width - STACK - MARGIN * 2.;

    (inner, (inner * 168. / 294.).round())
}

/// 卡片高度：封面之外为装订条、名称与信息两行和叠放的纸边
pub fn height(width: f32) -> f32 {
    COVER_TOP + cover_size(width).1 + 66.
}

/// 内容宽度 `area` 里每行的卡片数与卡片宽度
pub fn columns(area: f32) -> (usize, f32) {
    let count = (((area + GAP) / (MIN_WIDTH + GAP)).floor() as usize).max(1);

    (count, ((area - GAP * (count as f32 - 1.)) / count as f32).floor())
}

/// 封面内容
pub enum Cover {
    Image(Arc<Image>),
    Custom(AnyElement),
    Blank,
}

struct Menu {
    cell: BoundsCell,
    tip: SharedString,
    overlay: Option<AnyElement>,
    on_open: WindowCallback,
}

#[derive(IntoElement)]
pub struct Paper {
    id: SharedString,
    width: f32,
    cover: Cover,
    tag: Option<(AnyElement, SharedString)>,
    title: AnyElement,
    info: SharedString,
    trail: SharedString,
    menu: Option<Menu>,
    selected: bool,
    dimmed: bool,
    warning: bool,
    on_open: Option<WindowCallback>,
}

/// 名称：16/22，超出时省略
pub fn title(name: impl Into<SharedString>) -> AnyElement {
    div().truncate().child(name.into()).into_any_element()
}

impl Paper {
    pub fn new(id: impl Into<SharedString>, width: f32, title: AnyElement) -> Self {
        Self {
            id: id.into(),
            width,
            cover: Cover::Blank,
            tag: None,
            title,
            info: SharedString::default(),
            trail: SharedString::default(),
            menu: None,
            selected: false,
            dimmed: false,
            warning: false,
            on_open: None,
        }
    }

    pub fn cover(mut self, cover: Cover) -> Self {
        self.cover = cover;
        self
    }

    /// 封面左下角的标签：图标与文字
    pub fn tag(mut self, glyph: impl IntoElement, text: impl Into<SharedString>) -> Self {
        self.tag = Some((glyph.into_any_element(), text.into()));
        self
    }

    /// 名称下方的信息，`trail` 靠右
    pub fn info(mut self, info: impl Into<SharedString>, trail: impl Into<SharedString>) -> Self {
        self.info = info.into();
        self.trail = trail.into();
        self
    }

    /// 选项菜单：悬停时显示按钮，右键卡片同样打开；`overlay` 为已打开的菜单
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

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// 信息以警示色显示
    pub fn warning(mut self, warning: bool) -> Self {
        self.warning = warning;
        self
    }

    pub fn on_open(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }
}

/// 纸的各层颜色
struct Ink {
    back: (Rgba, Rgba),
    middle: (Rgba, Rgba),
    front: (Rgba, Rgba),
    binding: (Rgba, Rgba),
    ring: (Rgba, Rgba),
    hole: Rgba,
    mat: (Rgba, Rgba),
    tape: (Rgba, Rgba),
    grain: f32,
}

fn ink(p: Palette) -> Ink {
    if p.dark {
        Ink {
            back: (rgb(0x38352F), rgb(0x5B564D)),
            middle: (rgb(0x2D2B26), rgb(0x46423B)),
            front: (rgb(0x24231F), rgb(0x46423B)),
            binding: (rgb(0x2D2B26), rgb(0x46423B)),
            ring: (rgb(0x38352F), rgb(0x5B564D)),
            hole: rgb(0x0F0F0D),
            mat: (rgb(0x38352F), rgb(0x5B564D)),
            tape: (rgb(0x5B564D), rgb(0x88837A)),
            grain: 0.09,
        }
    } else {
        Ink {
            back: (rgb(0xE6D6B9), rgb(0xCBB99D)),
            middle: (rgb(0xFFFDF6), rgb(0xCEBFA7)),
            front: (rgb(0xFBF9F2), rgb(0xCCBEA9)),
            binding: (rgb(0xF4EFE4), rgb(0xD9CDB9)),
            ring: (rgb(0xFBF8F0), rgb(0xD8CBB6)),
            hole: rgb(0xD0C4B1),
            mat: (rgb(0xFFFDF8), rgb(0xD4C4AB)),
            tape: (rgb(0xEEE1C9), rgb(0xC8B699)),
            grain: 0.5,
        }
    }
}

/// 叠放的三张纸，最上面一张放 `content`；`lift` 为悬停的进度
fn stack(p: Palette, width: f32, height: f32, lift: f32, selected: bool, content: Vec<AnyElement>) -> Div {
    let ink = ink(p);
    let (w, h) = (width - STACK, height - STACK);
    let sheet = |offset: f32, (fill, edge): (Rgba, Rgba)| {
        div().absolute().left(px(offset)).top(px(offset)).w(px(w)).h(px(h)).rounded(px(9.)).bg(fill).border_1().border_color(edge)
    };
    let hole = |fraction: f32| {
        div()
            .absolute()
            .left(px((w * fraction).round() - 3.))
            .top(px(4.))
            .size(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(ink.ring.0)
            .border(px(0.5))
            .border_color(ink.ring.1)
            .child(div().size(px(4.)).rounded_full().bg(ink.hole))
    };
    let (edge, line) = if selected { (p.accent, 2.) } else { (ink.front.1, 1.) };

    div()
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .child(sheet(STACK + LIFT * 0.6 * lift, ink.back).shadow(p.floating(4. + 6. * lift)))
        .child(sheet(STACK / 2. + LIFT * 0.2 * lift, ink.middle))
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(-LIFT * lift))
                .w(px(w))
                .h(px(h))
                .rounded(px(9.))
                .bg(ink.front.0)
                .child(
                    img("images/paper.png")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(9.))
                        .object_fit(ObjectFit::Cover)
                        .opacity(ink.grain),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .h(px(BINDING))
                        .rounded_t(px(9.))
                        .bg(ink.binding.0)
                        .border_b_1()
                        .border_color(ink.binding.1)
                        .children([0.119, 0.371, 0.623, 0.874].map(hole)),
                )
                .children(content)
                .child(div().absolute().inset_0().rounded(px(9.)).border(px(line)).border_color(edge)),
        )
}

/// 封面两角的斜角纸带
fn tapes(ink: &Ink) -> impl IntoElement + use<> {
    let (fill, edge) = ink.tape;

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let (size, radius) = (px(13.), px(5.));
            let corner = |origin: Point<Pixels>, sign: f32| {
                let at = |x: Pixels, y: Pixels| point(origin.x + x * sign, origin.y + y * sign);
                let trace = |path: &mut PathBuilder| {
                    path.move_to(at(px(0.), size));
                    path.line_to(at(px(0.), radius));
                    path.curve_to(at(radius, px(0.)), at(px(0.), px(0.)));
                    path.line_to(at(size, px(0.)));
                    path.close();
                };
                let mut shape = PathBuilder::fill();
                trace(&mut shape);
                let mut outline = PathBuilder::stroke(px(0.75));
                trace(&mut outline);

                [(shape, fill), (outline, edge)].map(|(path, color)| (path.build(), color))
            };

            for (path, color) in corner(bounds.origin, 1.).into_iter().chain(corner(point(bounds.right(), bounds.bottom()), -1.)) {
                if let Ok(path) = path {
                    window.paint_path(path, color);
                }
            }
        },
    )
    .absolute()
    .size_full()
}

/// 画幅示意：`9:16` 一类的比例画成 12 以内的小矩形
pub fn ratio_glyph(ratio: &str, color: Rgba) -> AnyElement {
    let (w, h) = ratio
        .split_once(':')
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
        .filter(|(w, h)| *w > 0. && *h > 0.)
        .unwrap_or((1., 1.));
    let scale = 12. / w.max(h);

    div()
        .size(px(14.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .w(px((w * scale).round().max(6.)))
                .h(px((h * scale).round().max(6.)))
                .rounded(px(2.))
                .border(px(1.25))
                .border_color(color),
        )
        .into_any_element()
}

/// 标签的底：图片与空白封面上都用半透明的深色
fn tag(glyph: AnyElement, text: SharedString) -> Div {
    div()
        .h(px(24.))
        .h_flex()
        .items_center()
        .gap(px(5.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(rgba(0x141310B8))
        .border_1()
        .border_color(rgba(0xFFFFFF29))
        .t_caption_strong()
        .text_color(rgb(0xFFFFFF))
        .whitespace_nowrap()
        .child(glyph)
        .child(text)
}

impl RenderOnce for Paper {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let ink = ink(p);
        let hovered = window.use_keyed_state(SharedString::from(format!("{}-hover", self.id)), cx, |_, _| false);
        let open = self.menu.as_ref().is_some_and(|menu| menu.overlay.is_some());
        let over = (*hovered.read(cx) || open) && !self.dimmed;
        let lift = element_tween(window, cx, SharedString::from(format!("{}-lift", self.id)), if over { 1. } else { 0. }, 200, cubic_out);
        let (cover_w, cover_h) = cover_size(self.width);

        let blank = matches!(self.cover, Cover::Blank);
        let picture = match self.cover {
            Cover::Image(image) => {
                img(ImageSource::Image(image)).size_full().rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
            }
            Cover::Custom(element) => element,
            Cover::Blank => icon("curtain", 36, if p.dark { p.disabled } else { p.border_strong }).into_any_element(),
        };
        let cover = div()
            .absolute()
            .left(px(MARGIN))
            .top(px(COVER_TOP))
            .w(px(cover_w))
            .h(px(cover_h))
            .p(px(1.))
            .rounded(px(6.))
            .bg(ink.mat.0)
            .border_1()
            .border_color(ink.mat.1)
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px(4.))
                    .overflow_hidden()
                    .bg(if p.dark { p.surface_pressed } else { p.background })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(picture)
                    .when(!blank, |frame| {
                        frame.child(div().absolute().inset_0().rounded(px(4.)).border_1().border_color(if p.dark {
                            rgba(0xFFFFFF1A)
                        } else {
                            rgba(0x24190226)
                        }))
                    }),
            )
            .child(div().absolute().inset(px(-1.)).child(tapes(&ink)))
            .children(self.tag.map(|(glyph, text)| div().absolute().left(px(9.)).bottom(px(9.)).child(tag(glyph, text))));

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
                .hover(|button| button.bg(p.alpha2))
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

        let text = div()
            .absolute()
            .left(px(MARGIN + 4.))
            .right(px(MARGIN + 4.))
            .top(px(COVER_TOP + cover_h + 8.))
            .child(
                div()
                    .h(px(22.))
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .text_size(px(16.))
                    .line_height(px(22.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary)
                    .child(div().flex_1().min_w_0().child(self.title))
                    .children(button),
            )
            .child(
                div()
                    .h(px(18.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(if self.warning { p.warning } else { p.secondary })
                    .child(div().flex_1().min_w_0().truncate().child(self.info))
                    .child(div().flex_none().text_color(p.tertiary).child(self.trail)),
            );

        stack(p, self.width, height(self.width), lift, self.selected, vec![cover.into_any_element(), text.into_any_element()])
            .id(self.id)
            .when(self.dimmed, |card| card.opacity(0.4))
            .on_hover(move |over, _, cx| {
                hovered.update(cx, |state, cx| {
                    *state = *over;
                    cx.notify();
                })
            })
            .when_some(context, |card, open| card.on_mouse_down(MouseButton::Right, move |_, window, cx| open(window, cx)))
            .when_some(self.on_open.filter(|_| !self.dimmed), |card, open| {
                card.cursor_pointer().on_click(move |_, window, cx| open(window, cx))
            })
    }
}

/// 新建项目的空白纸：中间为加号与说明
pub fn create(
    id: &'static str,
    width: f32,
    label: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let p = cx.theme();
    let hovered = window.use_keyed_state((id, 0usize), cx, |_, _| false);
    let over = *hovered.read(cx);
    let lift = element_tween(window, cx, (id, 1usize), if over { 1. } else { 0. }, 200, cubic_out);
    let content = div()
        .absolute()
        .top(px(BINDING))
        .left_0()
        .right_0()
        .bottom_0()
        .v_flex()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(div().size(px(48.)).flex().items_center().justify_center().rounded(px(14.)).bg(p.alpha1).child(icon("plus", 24, p.primary)))
        .child(div().t_body().text_color(p.secondary).child(label.into()));

    stack(p, width, height(width), lift, false, vec![content.into_any_element()])
        .id(id)
        .cursor_pointer()
        .on_hover(move |over, _, cx| {
            hovered.update(cx, |state, cx| {
                *state = *over;
                cx.notify();
            })
        })
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// 读取中的占位
pub fn skeleton(id: impl Into<ElementId>, width: f32, p: Palette) -> impl IntoElement {
    let bar = |w: f32| div().h(px(12.)).w(px(w)).rounded(px(4.)).bg(p.alpha2);
    let (_, cover_h) = cover_size(width);

    div()
        .w(px(width))
        .h(px(height(width)))
        .flex_none()
        .v_flex()
        .gap(px(10.))
        .p(px(MARGIN))
        .pt(px(COVER_TOP))
        .rounded(px(9.))
        .bg(p.panel())
        .border_1()
        .border_color(p.alpha2)
        .child(div().w_full().h(px(cover_h)).rounded(px(6.)).bg(p.alpha1))
        .child(bar(width * 0.42))
        .child(bar(width * 0.26))
        .with_animation(id, Animation::new(std::time::Duration::from_millis(1400)).repeat(), |element, t| {
            element.opacity(0.55 + 0.45 * (1. - (t * 2. - 1.).abs()))
        })
}
