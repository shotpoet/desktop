//! 图片标注：画笔、矩形与文字。坐标和粗细按图片宽高归一化，保存时按原图尺寸合成为新图片

use gpui_kit::component::input::{Input, InputEvent, InputState};
use std::fmt::Write as _;

use super::bar::{self, Opened, glyph, rail, rule};
use super::*;
use crate::ui::popup::{Align, Place, Side};

/// 可选的颜色，第一种为默认
const COLORS: [u32; 8] = [0xE95640, 0xF2A33A, 0xF4D35E, 0x58A866, 0x3E8EDE, 0x8A63D2, 0x191816, 0xFFFFFF];
/// 粗细的上限，单位为显示像素
const THICKEST: f32 = 12.;
/// 文字标注的字号、行高与内边距
const FONT: f32 = 14.;
const LABEL: f32 = 32.;
const PAD: f32 = 12.;

#[derive(Clone, Copy, PartialEq)]
enum Pen {
    Brush,
    Rect,
    Text,
}

/// `unit` 为一个显示像素占图片宽度的比例
#[derive(Clone)]
enum Shape {
    Line { points: Vec<XY>, color: u32, width: f32, unit: f32 },
    Frame { from: XY, to: XY, color: u32, width: f32, unit: f32 },
    Label { at: XY, text: String, color: u32, width: f32, unit: f32 },
}

/// 保存标注，内容为按原图尺寸绘制的 SVG
pub(super) struct Save(pub(super) String);

impl EventEmitter<Save> for Annotate {}
impl EventEmitter<bar::Leave> for Annotate {}

pub(super) struct Annotate {
    size: (u32, u32),
    pen: Pen,
    color: u32,
    width: f32,
    shapes: Vec<Shape>,
    undone: Vec<Shape>,
    pending: Option<Shape>,
    /// 正在输入的文字标注
    label: Option<(XY, Entity<InputState>)>,
    sliding: bool,
    ready: bool,
    bounds: BoundsCell,
    slider: BoundsCell,
    swatch: BoundsCell,
    menu: Opened,
    focus: FocusHandle,
}

/// 文字标注的底色与文字颜色
fn tones(color: u32) -> (u32, u32) {
    if color == 0xFFFFFF {
        return (color, 0x191816);
    }
    if color == 0x191816 {
        return (color, 0xFFFFFF);
    }
    let dim = |shift: u32| (((color >> shift & 0xFF) as f32 * 0.69) as u32) << shift;
    (dim(16) | dim(8) | dim(0), 0xFFFFFF)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

impl Shape {
    fn svg(&self, (w, h): (f32, f32), out: &mut String) {
        let _ = match self {
            Self::Line { points, color, width, unit } => {
                let mut d = String::new();
                for (i, (x, y)) in points.iter().enumerate() {
                    let _ = write!(d, "{}{:.1} {:.1} ", if i == 0 { 'M' } else { 'L' }, x * w, y * h);
                }
                if let [(x, y)] = points.as_slice() {
                    let _ = write!(d, "L{:.1} {:.1}", x * w + 0.1, y * h);
                }
                write!(
                    out,
                    r##"<path d="{d}" fill="none" stroke="#{color:06X}" stroke-width="{:.2}" stroke-linecap="round" stroke-linejoin="round"/>"##,
                    width * unit * w
                )
            }
            Self::Frame { from, to, color, width, unit } => {
                let line = width * unit * w;
                write!(
                    out,
                    r##"<rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" rx="{:.1}" fill="none" stroke="#{color:06X}" stroke-width="{line:.2}"/>"##,
                    from.0.min(to.0) * w,
                    from.1.min(to.1) * h,
                    (from.0 - to.0).abs() * w,
                    (from.1 - to.1).abs() * h,
                    line,
                )
            }
            Self::Label { at, text, color, width, unit } => {
                let (back, front) = tones(*color);
                let k = unit * w;
                let (x, y) = (at.0 * w, at.1 * h);
                write!(
                    out,
                    r##"<rect x="{x:.1}" y="{y:.1}" width="{:.1}" height="{:.1}" rx="{:.1}" fill="#{back:06X}"/><text x="{:.1}" y="{:.1}" font-family="PingFang SC, Microsoft YaHei, Noto Sans CJK SC, sans-serif" font-weight="500" font-size="{:.1}" fill="#{front:06X}">{}</text>"##,
                    width * k,
                    LABEL * k,
                    8. * k,
                    x + PAD * k,
                    y + 21. * k,
                    FONT * k,
                    escape(text),
                )
            }
        };
    }
}

impl Annotate {
    pub(super) fn new(size: (u32, u32), cx: &mut Context<Self>) -> Self {
        Self {
            size,
            pen: Pen::Brush,
            color: COLORS[0],
            width: 3.,
            shapes: vec![],
            undone: vec![],
            pending: None,
            label: None,
            sliding: false,
            ready: false,
            bounds: BoundsCell::default(),
            slider: BoundsCell::default(),
            swatch: BoundsCell::default(),
            menu: None,
            focus: cx.focus_handle(),
        }
    }

    pub(super) fn set_ready(&mut self, ready: bool, cx: &mut Context<Self>) {
        self.ready = ready;
        cx.notify();
    }

    #[cfg(target_os = "macos")]
    pub(super) fn edited(&self) -> bool {
        !self.shapes.is_empty()
    }

    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.label.as_ref().is_some_and(|(_, input)| input.read(cx).focus_handle(cx).is_focused(window))
    }

    pub(super) fn undo(&mut self, redo: bool, cx: &mut Context<Self>) {
        let (from, to) = if redo { (&mut self.undone, &mut self.shapes) } else { (&mut self.shapes, &mut self.undone) };
        if let Some(shape) = from.pop() {
            to.push(shape);
            cx.notify();
        }
    }

    fn add(&mut self, shape: Shape, cx: &mut Context<Self>) {
        self.shapes.push(shape);
        self.undone.clear();
        cx.notify();
    }

    fn locate(&self, position: Point<Pixels>) -> XY {
        let b = self.bounds.get();
        (
            ((position.x - b.origin.x) / b.size.width.max(px(1.))).clamp(0., 1.),
            ((position.y - b.origin.y) / b.size.height.max(px(1.))).clamp(0., 1.),
        )
    }

    fn unit(&self) -> f32 {
        1. / f32::from(self.bounds.get().size.width).max(1.)
    }

    /// 结束输入，空白内容不保留
    fn settle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((at, input)) = self.label.take() else { return };
        let text = input.read(cx).value().trim().to_owned();
        if !text.is_empty() {
            let style = window.text_style();
            let run = TextRun {
                len: text.len(),
                font: style.font(),
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(text.clone().into(), px(FONT), &[run], None);
            let width = f32::from(line.width()) + PAD * 2.;
            self.add(Shape::Label { at, text, color: self.color, width, unit: self.unit() }, cx);
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self.ready {
            return;
        }
        if self.label.is_some() {
            self.settle(window, cx);
            return;
        }
        let at = self.locate(event.position);
        let (color, width, unit) = (self.color, self.width, self.unit());
        match self.pen {
            Pen::Brush => self.pending = Some(Shape::Line { points: vec![at], color, width, unit }),
            Pen::Rect => self.pending = Some(Shape::Frame { from: at, to: at, color, width, unit }),
            Pen::Text => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.canvas.photo.labelHint")));
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } | InputEvent::Blur => this.settle(window, cx),
                    _ => cx.notify(),
                })
                .detach();
                input.update(cx, |input, cx| input.focus(window, cx));
                let height = f32::from(self.bounds.get().size.height).max(1.);
                let top = (at.1 - LABEL / 2. / height).clamp(0., (1. - LABEL / height).max(0.));
                self.label = Some(((at.0, top), input));
            }
        }
        cx.notify();
    }

    fn drag(&mut self, position: Point<Pixels>, finish: bool, cx: &mut Context<Self>) {
        if self.sliding {
            self.width = (1. + bar::rail_fraction(position.x, &self.slider) * (THICKEST - 1.)).round();
            self.sliding = !finish;
            cx.notify();
            return;
        }
        let at = self.locate(position);
        match &mut self.pending {
            Some(Shape::Line { points, .. }) => points.push(at),
            Some(Shape::Frame { to, .. }) => *to = at,
            _ => return,
        }
        if finish && let Some(shape) = self.pending.take() {
            let empty = matches!(&shape, Shape::Frame { from, to, unit, .. } if (from.0 - to.0).abs() < unit * 4. || (from.1 - to.1).abs() < unit * 4.);
            if !empty {
                self.add(shape, cx);
            }
        }
        cx.notify();
    }

    fn drawing(&self) -> String {
        let (w, h) = self.size;
        let mut out = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#);
        for shape in &self.shapes {
            shape.svg((w as f32, h as f32), &mut out);
        }
        out.push_str("</svg>");
        out
    }

    /// 盖在图片上的绘制层
    pub(super) fn layer(&self, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let owner = cx.entity();
        let width = f32::from(self.bounds.get().size.width);
        let shapes: Vec<_> = self.shapes.iter().chain(&self.pending).cloned().collect();
        let labels = shapes.iter().filter_map(|shape| {
            let Shape::Label { at, text, color, width: wide, unit } = shape else { return None };
            let (back, front) = tones(*color);
            let k = unit * width;
            Some(
                div()
                    .absolute()
                    .left(relative(at.0))
                    .top(relative(at.1))
                    .w(px(wide * k))
                    .h(px(LABEL * k))
                    .rounded(px(8. * k))
                    .bg(rgb(back))
                    .text_color(rgb(front))
                    .text_size(px(FONT * k))
                    .line_height(px(20. * k))
                    .font_weight(FontWeight::MEDIUM)
                    .flex()
                    .items_center()
                    .justify_center()
                    .whitespace_nowrap()
                    .child(text.clone()),
            )
        });
        let labels: Vec<_> = labels.collect();
        let input = self.label.as_ref().map(|(at, input)| {
            let (back, front) = tones(self.color);
            div()
                .absolute()
                .left(relative(at.0))
                .top(relative(at.1))
                .w(px(152.))
                .h(px(LABEL))
                .rounded(px(8.))
                .bg(rgb(back))
                .text_color(rgb(front))
                .flex()
                .items_center()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Input::new(input).appearance(false).bordered(false).text_color(rgb(front)))
        });
        let cursor = if self.pen == Pen::Text { CursorStyle::IBeam } else { CursorStyle::Crosshair };
        div()
            .id("annotate-layer")
            .absolute()
            .inset_0()
            .occlude()
            .overflow_hidden()
            .cursor(cursor)
            .child(self.bounds.track())
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let side = f32::from(bounds.size.width);
                        let at = |(x, y): XY| bounds.origin + point(bounds.size.width * x, bounds.size.height * y);
                        for shape in &shapes {
                            let (path, color) = match shape {
                                Shape::Line { points, color, width, unit } => {
                                    let mut path = PathBuilder::stroke(px(width * unit * side));
                                    for (i, position) in points.iter().enumerate() {
                                        if i == 0 { path.move_to(at(*position)) } else { path.line_to(at(*position)) }
                                    }
                                    if let [only] = points.as_slice() {
                                        path.line_to(at(*only) + point(px(0.5), px(0.)));
                                    }
                                    (path, *color)
                                }
                                Shape::Frame { from, to, color, width, unit } => {
                                    let mut path = PathBuilder::stroke(px(width * unit * side));
                                    path.move_to(at(*from));
                                    path.line_to(at((to.0, from.1)));
                                    path.line_to(at(*to));
                                    path.line_to(at((from.0, to.1)));
                                    path.close();
                                    (path, *color)
                                }
                                Shape::Label { .. } => continue,
                            };
                            if let Ok(path) = path.build() {
                                window.paint_path(path, rgb(color));
                            }
                        }
                        let moved = owner.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                            let state = moved.read(cx);
                            if phase == DispatchPhase::Capture && (state.pending.is_some() || state.sliding) {
                                moved.update(cx, |this, cx| this.drag(event.position, event.pressed_button.is_none(), cx));
                                cx.stop_propagation();
                            }
                        });
                        let done = owner.clone();
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                            let state = done.read(cx);
                            if phase == DispatchPhase::Capture && (state.pending.is_some() || state.sliding) {
                                done.update(cx, |this, cx| this.drag(event.position, true, cx));
                                cx.stop_propagation();
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .children(labels)
            .children(input)
            .when(!self.ready, |d| d.bg(p.overlay_image.opacity(0.3)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event, window, cx| this.press(event, window, cx)))
            .into_any_element()
    }

    /// 图片上方的条
    pub(super) fn top(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut row = bar::bar("annotate-tools", p)
            .track_focus(&self.focus)
            .child(
                bar::press("close-photo", "close", t("desktop.canvas.photo.annotate"), true, p)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(bar::Leave))),
            )
            .child(rule(p));
        for (pen, name, label) in [
            (Pen::Brush, "paint-brush", "canvas.mask.brush"),
            (Pen::Rect, "marquee", "canvas.mask.rect"),
            (Pen::Text, "text", "desktop.canvas.photo.label"),
        ] {
            row = row.child(glyph(label, name, t(label), self.pen == pen, true, p).on_click(cx.listener(move |this, _, window, cx| {
                this.settle(window, cx);
                this.pen = pen;
                cx.notify();
            })));
        }
        let at = self.swatch.clone();
        let swatch = bar::glyph("annotate-color", "check", t("desktop.canvas.light.tint"), false, true, p)
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(8.))
                    .bg(p.surface)
                    .child(div().size(px(20.)).rounded_full().bg(rgb(self.color)).border_1().border_color(p.alpha2)),
            )
            .child(self.swatch.track())
            .on_click(cx.listener(move |this, _, _, cx| {
                let target = cx.weak_entity();
                let entry = menu::Entry::Custom(Rc::new(move |_, cx, close| palette(target.clone(), close, cx)));
                let view = cx.new(|_| menu::MenuView::new(vec![entry], 164.));
                cx.subscribe(&view, |this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                })
                .detach();
                this.menu = Some((at.get(), view));
                cx.notify();
            }));
        let size =
            div().h_flex().items_center().w(px(124.)).h(px(32.)).pl(px(6.)).gap(px(6.)).child(icon("brush-size", 20, p.secondary)).child(
                div().w(px(88.)).child(
                    rail("annotate-size", (self.width - 1.) / (THICKEST - 1.), &self.slider, p)
                        .tooltip(ui::tooltip::text(format!("{} {:.0}", t("canvas.mask.size"), self.width)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, _, cx| {
                                cx.stop_propagation();
                                this.sliding = true;
                                this.drag(event.position, false, cx);
                            }),
                        ),
                ),
            );
        let blocked = self.shapes.is_empty() || !self.ready;
        let dropdown = self.menu.as_ref().map(|(bounds, view)| {
            let target = cx.weak_entity();
            menu::show(window, cx, view, *bounds, Place::new(Side::Below, Align::Start, 8.).menu(), move |_, cx| {
                let _ = target.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        });
        row.child(rule(p))
            .child(swatch)
            .child(size)
            .child(rule(p))
            .child(
                glyph("annotate-undo", "undo", t("canvas.tools.undo"), false, !self.shapes.is_empty(), p)
                    .on_click(cx.listener(|this, _, _, cx| this.undo(false, cx))),
            )
            .child(
                glyph("annotate-redo", "redo", t("canvas.tools.redo"), false, !self.undone.is_empty(), p)
                    .on_click(cx.listener(|this, _, _, cx| this.undo(true, cx))),
            )
            .child(bar::confirm("annotate-save", t("common.save"), blocked, p).on_click(cx.listener(move |this, _, window, cx| {
                this.settle(window, cx);
                if !this.shapes.is_empty() && this.ready {
                    cx.emit(Save(this.drawing()));
                }
            })))
            .children(dropdown)
            .into_any_element()
    }
}

/// 颜色色样
fn palette(target: WeakEntity<Annotate>, close: menu::Action, cx: &mut App) -> AnyElement {
    let p = cx.theme();
    let current = target.upgrade().map(|this| this.read(cx).color);
    div()
        .flex()
        .flex_wrap()
        .gap(px(4.))
        .p(px(2.))
        .children(COLORS.into_iter().enumerate().map(|(i, color)| {
            let target = target.clone();
            let close = close.clone();
            let on = current == Some(color);
            div()
                .id(("annotate-swatch", i))
                .size(px(33.))
                .rounded_full()
                .border_2()
                .border_color(if on { p.accent } else { p.surface })
                .p(px(3.))
                .cursor_pointer()
                .hover(|d| d.border_color(if on { p.accent } else { p.border_strong }))
                .child(div().size_full().rounded_full().bg(rgb(color)).border_1().border_color(p.alpha2))
                .on_click(move |_, window, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.color = color;
                        cx.notify();
                    });
                    close(window, cx);
                })
        }))
        .into_any_element()
}
