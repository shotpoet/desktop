//! 项目卡与文件夹卡。项目卡有两种样式：装订纸为三张错开叠放的纸，悬停时卡片上移、下面的纸错开更多；
//! 场记板的顶部为两根拍杆，悬停时上拍杆绕转轴抬起。文件夹悬停时里面的稿纸上移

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
pub const GAP: f32 = 12.;
/// 装订条的高度
const BINDING: f32 = 15.;
/// 纸的圆角
const RADIUS: f32 = 12.;
/// 封面与纸边的距离、封面上沿与卡片上沿的距离
const MARGIN: f32 = 8.;
const COVER_TOP: f32 = 24.;
/// 叠放的纸露出的宽度
const STACK: f32 = 4.;
/// 悬停时上移与错开的距离
const LIFT: f32 = 3.;
/// 悬停动画的时长
const HOVER_MS: u64 = 320;
/// 场记板两根拍杆的总高、封面与卡片边缘的距离、上拍杆抬起的角度
const SLATE: f32 = 24.;
const SLATE_MARGIN: f32 = 10.;
const SWING: f32 = 2.6;

/// 项目卡的样式
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Look {
    /// 装订纸：我的项目与回收站
    #[default]
    Bound,
    /// 场记板：首页的最近项目
    Slate,
}

/// 封面的宽高：`294x168` 的比例
pub fn cover_size(width: f32) -> (f32, f32) {
    let inner = width - STACK - MARGIN * 2.;

    (inner, (inner * 168. / 294.).round())
}

/// 卡片高度：封面之外为装订条、名称与信息两行和叠放的纸边
pub fn height(width: f32) -> f32 {
    COVER_TOP + cover_size(width).1 + 66.
}

/// 场记板封面的宽高：`272.67x150` 的比例
fn slate_cover(width: f32) -> (f32, f32) {
    let inner = width - SLATE_MARGIN * 2.;

    (inner, (inner * 150. / 272.67).round())
}

/// 场记板卡的高度
pub fn slate_height(width: f32) -> f32 {
    SLATE + 8. + slate_cover(width).1 + 66.
}

/// 内容宽度 `area` 里每行的卡片数与卡片宽度
pub fn columns(area: f32) -> (usize, f32) {
    columns_of(area, MIN_WIDTH)
}

/// 同 `columns`，`least` 为卡片的最小宽度
pub fn columns_of(area: f32, least: f32) -> (usize, f32) {
    let count = (((area + GAP) / (least + GAP)).floor() as usize).max(1);

    // 保留两位小数并略微收窄，避免换行
    (count, ((area - GAP * (count as f32 - 1.)) / count as f32 * 50.).floor() / 50.)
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
    look: Look,
    picked: Option<bool>,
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
            look: Look::Bound,
            picked: None,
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

    pub fn look(mut self, look: Look) -> Self {
        self.look = look;
        self
    }

    /// 批量选择中是否选中，为空时不在批量选择
    pub fn picked(mut self, picked: Option<bool>) -> Self {
        self.picked = picked;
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
    stripe: Rgba,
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
            stripe: rgb(0x38352F),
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
            stripe: rgb(0xF2E9D9),
            grain: 0.5,
        }
    }
}

/// 叠放的三张纸，最上面一张放 `content`；`lift` 为悬停的进度
fn stack(p: Palette, width: f32, height: f32, lift: f32, selected: bool, content: Vec<AnyElement>) -> Div {
    let ink = ink(p);
    let (w, h) = (width - STACK, height - STACK);
    let sheet = |offset: f32, (fill, edge): (Rgba, Rgba)| {
        div().absolute().left(px(offset)).top(px(offset)).w(px(w)).h(px(h)).rounded(px(RADIUS)).bg(fill).border_1().border_color(edge)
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
        .child(sheet(STACK + LIFT * 0.6 * lift, ink.back).shadow(p.sheet(lift)))
        .child(sheet(STACK / 2. + LIFT * 0.2 * lift, ink.middle))
        .child(
            div()
                .absolute()
                .left_0()
                .top(px(-LIFT * lift))
                .w(px(w))
                .h(px(h))
                .rounded(px(RADIUS))
                .bg(ink.front.0)
                .child(
                    img("images/paper.png")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded(px(RADIUS))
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
                        .rounded_t(px(RADIUS))
                        .bg(ink.binding.0)
                        .border_b_1()
                        .border_color(ink.binding.1)
                        .children([0.1226, 0.3742, 0.6258, 0.8774].map(hole)),
                )
                .children(content)
                .child(div().absolute().inset_0().rounded(px(RADIUS)).border(px(line)).border_color(edge)),
        )
}

/// 场记板：面板上方为两根拍杆与左侧的铰链，`swing` 为上拍杆抬起的进度
fn slate(p: Palette, width: f32, swing: f32, lift: f32, selected: bool, content: Vec<AnyElement>) -> Div {
    let ink = ink(p);
    let height = slate_height(width);
    let (edge, line) = if selected { (p.accent, 2.) } else { (ink.ring.1, 1.) };

    div()
        .relative()
        .w(px(width))
        .h(px(height))
        .flex_none()
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .top(px(SLATE - 1.))
                .bottom_0()
                .rounded_b(px(RADIUS))
                .bg(ink.front.0)
                .shadow(p.sheet(lift))
                .child(
                    img("images/paper.png")
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full()
                        .rounded_b(px(RADIUS))
                        .object_fit(ObjectFit::Cover)
                        .opacity(ink.grain),
                )
                .child(div().absolute().inset_0().rounded_b(px(RADIUS)).border(px(line)).border_color(edge)),
        )
        .children(content)
        .child(sticks(&ink, swing))
}

/// 两根拍杆与铰链：斜纹在上下拍杆上方向相反，数值以 292.67 宽为准，斜纹按宽度缩放
fn sticks(ink: &Ink, swing: f32) -> impl IntoElement + use<> {
    let (bar, plate, ring, hole, stripe) = (ink.ring.0, ink.binding, ink.ring, ink.hole, ink.stripe);

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let width = f32::from(bounds.size.width);
            let origin = bounds.origin;
            let angle = (-SWING * swing).to_radians();
            let pivot = (8.5f32, 6.5f32);
            let still = move |x: f32, y: f32| point(origin.x + px(x), origin.y + px(y));
            let swung = move |x: f32, y: f32| {
                let (dx, dy) = (x - pivot.0, y - pivot.1);

                still(pivot.0 + dx * angle.cos() - dy * angle.sin(), pivot.1 + dx * angle.sin() + dy * angle.cos())
            };
            let mut paint = |mut path: PathBuilder, color: Rgba, trace: &dyn Fn(&mut PathBuilder)| {
                trace(&mut path);
                if let Ok(path) = path.build() {
                    window.paint_path(path, color);
                }
            };
            let scale = (width - 44.) / 248.67;
            let stripes = |at: &dyn Fn(f32, f32) -> Point<Pixels>, top: f32, bottom: f32, forward: bool, path: &mut PathBuilder| {
                for index in 0..7 {
                    let x = |offset: f32| 32. + (index as f32 * 37.155 + offset) * scale;
                    let (high, low) = if forward { (0., 7.62) } else { (7.62, 0.) };
                    path.move_to(at(x(high), top));
                    path.line_to(at(x(high + 18.1), top));
                    path.line_to(at(x(low + 18.1), bottom));
                    path.line_to(at(x(low), bottom));
                    path.close();
                }
            };

            let lower = |path: &mut PathBuilder| {
                path.move_to(still(0.5, 12.));
                path.line_to(still(width - 0.5, 12.));
                path.line_to(still(width - 0.5, 23.5));
                path.line_to(still(0.5, 23.5));
                path.close();
            };
            let upper = |path: &mut PathBuilder| {
                path.move_to(swung(0.5, 12.));
                path.line_to(swung(0.5, 6.));
                path.curve_to(swung(6., 0.5), swung(0.5, 0.5));
                path.line_to(swung(width - 6., 0.5));
                path.curve_to(swung(width - 0.5, 6.), swung(width - 0.5, 0.5));
                path.line_to(swung(width - 0.5, 12.));
                path.close();
            };
            paint(PathBuilder::fill(), bar, &lower);
            paint(PathBuilder::fill(), stripe, &|path| stripes(&still, 12.5, 23., true, path));
            paint(PathBuilder::stroke(px(1.)), plate.1, &lower);
            paint(PathBuilder::fill(), bar, &upper);
            paint(PathBuilder::fill(), stripe, &|path| stripes(&swung, 1., 11.5, false, path));
            paint(PathBuilder::stroke(px(1.)), plate.1, &upper);

            let hinge = |path: &mut PathBuilder| {
                path.move_to(still(0.5, 23.5));
                path.line_to(still(0.5, 6.));
                path.curve_to(still(6., 0.5), still(0.5, 0.5));
                path.line_to(still(12., 0.5));
                path.curve_to(still(14.6, 2.3), still(13.6, 0.5));
                path.line_to(still(27.6, 20.3));
                path.curve_to(still(26., 23.5), still(29.2, 23.1));
                path.close();
            };
            paint(PathBuilder::fill(), plate.0, &hinge);
            paint(PathBuilder::stroke(px(1.)), plate.1, &hinge);

            for (x, y, outer, inner) in [(5., 3., 7., 3.), (6., 15., 5., 1.), (17., 15., 5., 1.)] {
                let disc = |extent: f32, inset: f32| Bounds::new(still(x + inset, y + inset), size(px(extent), px(extent)));
                window.paint_quad(quad(disc(outer, 0.), px(outer / 2.), ring.0, px(1.), ring.1, BorderStyle::Solid));
                window.paint_quad(gpui_kit::fill(disc(inner, (outer - inner) / 2.), hole).corner_radii(px(inner / 2.)));
            }
        },
    )
    .absolute()
    .top_0()
    .left_0()
    .w_full()
    .h(px(SLATE))
}

/// 批量选择的勾选标记：选中为 `primary` 底色
fn check(picked: bool, p: Palette) -> Div {
    div()
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(1.5))
        .border_color(rgb(0xFFFFFF))
        .bg(if picked { p.primary } else { p.shade() })
        .when(picked, |mark| mark.child(icon("check", 12, p.inverse)))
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
        .w(px((w * scale).round().max(8.)))
        .h(px((h * scale).round().max(8.)))
        .flex_none()
        .rounded(px(1.8))
        .border_1()
        .border_color(color)
        .into_any_element()
}

/// 封面左下角的标签
fn tag(glyph: AnyElement, text: SharedString) -> Div {
    div()
        .h(px(24.))
        .h_flex()
        .items_center()
        .gap(px(5.))
        .pl(px(8.))
        .pr(px(7.))
        .rounded(px(4.))
        .bg(rgba(0x18130E9E))
        .border_1()
        .border_color(rgba(0xFFFFFF30))
        .text_size(px(11.5))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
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
        let lift =
            element_tween(window, cx, SharedString::from(format!("{}-lift", self.id)), if over { 1. } else { 0. }, HOVER_MS, cubic_out);
        let slated = self.look == Look::Slate;
        let (cover_w, cover_h) = if slated { slate_cover(self.width) } else { cover_size(self.width) };
        let (margin, top) = if slated { (SLATE_MARGIN, SLATE + 8.) } else { (MARGIN, COVER_TOP) };

        let picture = match self.cover {
            Cover::Image(image) => {
                img(ImageSource::Image(image)).size_full().rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
            }
            Cover::Custom(element) => element,
            Cover::Blank => icon("curtain", 40, if p.dark { p.disabled } else { p.border_strong }).into_any_element(),
        };
        let picked = self.picked;
        let frame = div()
            .relative()
            .size_full()
            .rounded(px(4.))
            .overflow_hidden()
            .bg(if p.dark { p.surface_pressed } else { p.background })
            .flex()
            .items_center()
            .justify_center()
            .child(picture)
            .child(div().absolute().inset_0().rounded(px(4.)).border_1().border_color(if p.dark {
                rgba(0xFFFFFF1A)
            } else {
                rgba(0x24190226)
            }));
        let cover = div()
            .absolute()
            .left(px(margin))
            .top(px(top))
            .w(px(cover_w))
            .h(px(cover_h))
            .map(|cover| match slated {
                true => cover.child(frame),
                false => cover
                    .p(px(1.))
                    .rounded(px(5.))
                    .bg(ink.mat.0)
                    .border_1()
                    .border_color(ink.mat.1)
                    .child(frame)
                    .child(div().absolute().inset(px(-1.)).child(tapes(&ink))),
            })
            .children(self.tag.map(|(glyph, text)| {
                let edge = if slated { 8. } else { 9. };

                div().absolute().left(px(edge)).bottom(px(edge)).child(tag(glyph, text))
            }))
            .children(picked.map(|picked| div().absolute().right(px(9.)).top(px(9.)).child(check(picked, p))));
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
            .left(px(12.))
            .right(px(12.))
            .top(px(top + cover_h + 8.))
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
                    .mt(px(2.))
                    .h(px(18.))
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(if self.warning { p.warning } else { p.secondary })
                    .child(div().flex_1().min_w_0().truncate().child(self.info))
                    .child(div().flex_none().text_color(if p.dark { p.tertiary } else { rgb(0x746C61) }).child(self.trail)),
            );

        let content = vec![cover.into_any_element(), text.into_any_element()];
        let selected = self.selected || picked == Some(true);
        let card = match self.look {
            Look::Bound => stack(p, self.width, height(self.width), lift, selected, content),
            Look::Slate => slate(p, self.width, lift, lift, selected, content),
        };

        card.id(self.id)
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

/// 新建项目的空白纸：中间为加号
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
    let lift = element_tween(window, cx, (id, 1usize), if over { 1. } else { 0. }, HOVER_MS, cubic_out);
    let content = div().absolute().top(px(BINDING)).left_0().right_0().bottom_0().flex().items_center().justify_center().child(
        div()
            .size(px(48.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(14.))
            .bg(p.alpha1.opacity(lift))
            .child(icon("plus", 24, p.primary)),
    );

    stack(p, width, height(width), lift, false, vec![content.into_any_element()])
        .id(id)
        .cursor_pointer()
        .tooltip(tooltip::text(label.into()))
        .on_hover(move |over, _, cx| {
            hovered.update(cx, |state, cx| {
                *state = *over;
                cx.notify();
            })
        })
        .on_click(move |_, window, cx| on_click(window, cx))
}

/// 文件夹卡：左上角为标签页，封套上方露出三层稿纸与陶红索引；拖入项目时描边为强调色
#[derive(IntoElement)]
pub struct Folder {
    id: SharedString,
    width: f32,
    height: f32,
    title: AnyElement,
    info: SharedString,
    mono: bool,
    menu: Option<Menu>,
    picked: Option<bool>,
    on_open: Option<WindowCallback>,
}

impl Folder {
    pub fn new(id: impl Into<SharedString>, width: f32, height: f32, title: AnyElement, info: impl Into<SharedString>) -> Self {
        Self { id: id.into(), width, height, title, info: info.into(), mono: false, menu: None, picked: None, on_open: None }
    }

    /// 时间用等宽字体，与资产票一致
    pub fn mono(mut self) -> Self {
        self.mono = true;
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

    pub fn picked(mut self, picked: Option<bool>) -> Self {
        self.picked = picked;
        self
    }

    pub fn on_open(mut self, handler: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(handler));
        self
    }
}

/// 文件夹索引页的轮廓
fn index_page(bounds: Bounds<Pixels>, mut path: PathBuilder) -> Option<Path> {
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let at = |x: f32, y: f32| bounds.origin + point(px(x), px(y));

    path.move_to(at(12.5, 0.5));
    path.line_to(at(74.76, 0.5));
    path.cubic_bezier_to(at(82.79, 4.03), at(78.54, 0.5), at(80.01, 1.13));
    path.line_to(at(95.33, 17.55));
    path.cubic_bezier_to(at(103.67, 20.94), at(97.58, 19.98), at(99.79, 20.94));
    path.line_to(at(w - 8.97, 20.94));
    path.cubic_bezier_to(at(w - 0.5, 30.12), at(w - 4.27, 20.94), at(w - 0.5, 25.));
    path.line_to(at(w - 0.5, h - 12.5));
    path.curve_to(at(w - 12.5, h - 0.5), at(w - 0.5, h - 0.5));
    path.line_to(at(12.5, h - 0.5));
    path.curve_to(at(0.5, h - 12.5), at(0.5, h - 0.5));
    path.line_to(at(0.5, 12.5));
    path.curve_to(at(12.5, 0.5), at(0.5, 0.5));
    path.close();

    path.build().ok()
}

impl RenderOnce for Folder {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = cx.theme();
        let hovered = window.use_keyed_state(SharedString::from(format!("{}-hover", self.id)), cx, |_, _| false);
        let open = self.menu.as_ref().is_some_and(|menu| menu.overlay.is_some());
        let over = *hovered.read(cx) || open;
        let lift =
            element_tween(window, cx, SharedString::from(format!("{}-lift", self.id)), if over { 1. } else { 0. }, HOVER_MS, cubic_out);
        let (back, back_edge, pocket, pocket_edge, mark, mark_edge, sheets, sheet_edge, grain) = if p.dark {
            (
                rgb(0x46423B),
                rgb(0x5B564D),
                rgb(0x38352F),
                rgb(0x5B564D),
                rgb(0xA85A45),
                rgb(0xC17059),
                [rgb(0x5B564D), rgb(0x66614F), rgb(0x706A5C)],
                rgb(0x46423B),
                0.06,
            )
        } else {
            (
                rgb(0xE1CCAC),
                rgb(0xC9B596),
                rgb(0xEDE0C9),
                rgb(0xCBB99D),
                rgb(0xCD816A),
                rgb(0xC17059),
                [rgb(0xF6F1E8), rgb(0xFBF9F3), rgb(0xFEFBF5)],
                rgb(0xD0C5B4),
                0.59,
            )
        };
        let (width, height) = (self.width, self.height);
        let selected = self.picked == Some(true);
        let sheet = |index: usize| {
            let (inset, top, rise) = [(12., 21., 6.), (9., 26., 4.), (6., 31., 2.)][index];

            div()
                .absolute()
                .left(px(inset))
                .right(px(inset))
                .top(px(top - rise * lift))
                .h(px(60.))
                .rounded(px(4.))
                .bg(sheets[index])
                .border_1()
                .border_color(sheet_edge)
        };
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
                        if let Some(path) = index_page(bounds, PathBuilder::fill()) {
                            window.paint_path(path, back);
                        }
                        if let Some(path) = index_page(bounds, PathBuilder::stroke(px(1.))) {
                            window.paint_path(path, back_edge);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .right(px(17.))
                    .top(px(13. - 7. * lift))
                    .w(px(54.))
                    .h(px(24.))
                    .rounded(px(4.))
                    .bg(mark)
                    .border_1()
                    .border_color(mark_edge),
            )
            .children((0..3).map(sheet))
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px(36.))
                    .bottom_0()
                    .rounded_b(px(RADIUS))
                    .bg(pocket)
                    .child(
                        img("images/paper.png")
                            .absolute()
                            .top_0()
                            .left_0()
                            .size_full()
                            .rounded_b(px(RADIUS))
                            .object_fit(ObjectFit::Cover)
                            .opacity(grain),
                    )
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded_b(px(RADIUS))
                            .border(px(if selected { 2. } else { 1. }))
                            .border_color(if selected { p.accent } else { pocket_edge }),
                    ),
            )
            .children(self.picked.map(|picked| div().absolute().right(px(18.)).top(px(46.)).child(check(picked, p))))
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .right(px(12.))
                    .bottom(px(if self.mono { 12. } else { 16. }))
                    .child(
                        div()
                            .h(px(22.))
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .t_name()
                            .text_color(p.primary)
                            .child(div().flex_1().min_w_0().child(self.title))
                            .children(button),
                    )
                    .child(
                        div()
                            .mt(px(2.))
                            .h(px(if self.mono { 16. } else { 18. }))
                            .truncate()
                            .map(|line| if self.mono { line.t_stamp() } else { line.t_small() })
                            .text_color(p.secondary)
                            .child(self.info),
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

/// 占位的明暗变化
pub fn pulse(id: impl Into<ElementId>, child: Div) -> impl IntoElement {
    child.with_animation(id, Animation::new(std::time::Duration::from_millis(1400)).repeat(), |element, t| {
        element.opacity(0.55 + 0.45 * (1. - (t * 2. - 1.).abs()))
    })
}

/// 读取中的占位
pub fn skeleton(id: impl Into<ElementId>, width: f32, look: Look, p: Palette) -> impl IntoElement {
    let bar = |w: f32| div().h(px(12.)).w(px(w)).rounded(px(4.)).bg(p.alpha2);
    let (cover_h, tall, top) = match look {
        Look::Bound => (cover_size(width).1, height(width), COVER_TOP),
        Look::Slate => (slate_cover(width).1, slate_height(width), SLATE + 8.),
    };

    let card = div()
        .w(px(width))
        .h(px(tall))
        .flex_none()
        .v_flex()
        .gap(px(10.))
        .p(px(MARGIN))
        .pt(px(top))
        .rounded(px(RADIUS))
        .bg(p.panel())
        .border_1()
        .border_color(p.alpha2)
        .child(div().w_full().h(px(cover_h)).rounded(px(6.)).bg(p.alpha1))
        .child(bar(width * 0.42))
        .child(bar(width * 0.26));

    pulse(id, card)
}
