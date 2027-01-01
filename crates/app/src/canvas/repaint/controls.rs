//! 蒙版工具、画笔大小、比例与输出参数。图片上方的条放工具，下方的条放参数与提交

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Drag, Frame, Mode, Repaint, Step};
use crate::{
    canvas::photo::bar::{self, action, choice, glyph, press, rail, rule, select, spend},
    i18n::{t, t_with},
    theme::{Palette, ThemeExt, Typography},
    ui::{
        menu, number,
        popup::{Align, BoundsCell, Place, Side},
        toast, tooltip,
    },
};

const FIELD: f32 = 40.;
const PROMPT: f32 = 72.;
const RATIOS: [(&str, f32); 7] =
    [("free", 0.), ("original", 0.), ("1:1", 1.), ("4:3", 4. / 3.), ("3:4", 3. / 4.), ("16:9", 16. / 9.), ("9:16", 9. / 16.)];
/// 网格菜单的最大行列数
const LINES: usize = 5;

/// 滑块的轨道、把手与数值，把手左侧放不下数值时移到右侧
pub(in crate::canvas) fn slider(id: &'static str, label: String, fraction: f32, bounds: &BoundsCell, p: Palette) -> Stateful<Div> {
    let width = f32::from(bounds.get().size.width);
    let outside = label.chars().map(|ch| if ch.is_ascii() { 8. } else { 14. }).sum::<f32>() + 12. > 18. + (width - 32.).max(0.) * fraction;
    div()
        .id(id)
        .relative()
        .w_full()
        .h(px(FIELD))
        .rounded(px(12.))
        .bg(p.surface_hover)
        .cursor_ew_resize()
        .t_body()
        .tabular()
        .child(bounds.track())
        .child(
            div().absolute().top(px(2.)).left(px(18.)).right(px(14.)).h(px(FIELD - 4.)).child(
                div()
                    .relative()
                    .w(relative(fraction))
                    .h_full()
                    .child(div().absolute().left(px(-16.)).right(px(-12.)).h_full().rounded(px(10.)).bg(p.surface))
                    .child(
                        div()
                            .absolute()
                            .left_full()
                            .w(px(12.))
                            .h_full()
                            .border_1()
                            .border_color(p.border)
                            .rounded_full()
                            .bg(p.surface)
                            .shadow(p.thumb()),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(8.))
                            .whitespace_nowrap()
                            .text_color(p.primary)
                            .when(outside, |d| d.left_full().ml(px(20.)))
                            .when(!outside, |d| d.left(px(-10.)))
                            .child(label),
                    ),
            ),
        )
}

pub(in crate::canvas) fn slider_fraction(x: Pixels, bounds: &BoundsCell) -> f32 {
    let rail = bounds.get();
    ((x - rail.origin.x - px(24.)) / (rail.size.width - px(32.)).max(px(1.))).clamp(0., 1.)
}

fn ratio_name(key: &str) -> String {
    match key {
        "free" => t("canvas.picture.free"),
        "original" => t("desktop.canvas.photo.original"),
        _ => key.to_owned(),
    }
}

impl Repaint {
    /// 图片上方的条高
    pub(in crate::canvas) fn head(&self) -> f32 {
        if matches!(self.tool.as_str(), "erase" | "inpaint" | "crop") { bar::BAR } else { 0. }
    }

    /// 图片下方的条或面板的高度
    pub(in crate::canvas) fn height(&self) -> f32 {
        match self.tool.as_str() {
            "crop" => 0.,
            "inpaint" => 130.,
            "outpaint" if self.describing => 130.,
            _ => bar::BAR,
        }
    }

    fn open_menu(&mut self, at: &BoundsCell, entries: Vec<menu::Entry>, width: f32, cx: &mut Context<Self>) {
        let view = cx.new(|_| menu::MenuView::new(entries, width).max_height(360.));
        cx.subscribe(&view, |this, _, _, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((at.get(), view));
        cx.notify();
    }

    fn dropdown(&self, above: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (bounds, view) = self.menu.as_ref()?;
        let target = cx.weak_entity();
        let side = if above { Side::Above } else { Side::Below };
        Some(menu::show(window, cx, view, *bounds, Place::new(side, Align::Start, 8.).menu(), move |_, cx| {
            let _ = target.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        }))
    }

    /// 关闭按钮后接工具名称
    fn leave(&self, title: Option<String>, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        match title {
            Some(title) => press("close-photo", "close", title, !self.busy, p),
            None => glyph("close-photo", "close", t("common.close"), false, !self.busy, p),
        }
        .on_click(cx.listener(|_, _, _, cx| cx.emit(super::Leave)))
    }

    fn brush_size(&self, p: Palette, cx: &Context<Self>) -> Div {
        let fraction = (self.brush - 1.) / 39.;
        div()
            .h_flex()
            .flex_none()
            .items_center()
            .w(px(124.))
            .h(px(32.))
            .pl(px(6.))
            .child(crate::ui::icon("brush-size", 20, p.secondary))
            .child(
                div().ml(px(6.)).w(px(88.)).child(
                    rail("repaint-size", fraction, &self.slider, p)
                        .track_focus(&self.slider_focus)
                        .tooltip(tooltip::text(format!("{} {}", t("canvas.mask.size"), self.brush)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| this.begin(Drag::Size, event, window, cx)),
                        )
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if this.busy {
                                return;
                            }
                            let value = match event.keystroke.key.as_str() {
                                "left" | "down" => this.brush - 1.,
                                "right" | "up" => this.brush + 1.,
                                "home" => 1.,
                                "end" => 40.,
                                "pageup" => this.brush + 10.,
                                "pagedown" => this.brush - 10.,
                                _ => return,
                            };
                            this.brush = value.clamp(1., 40.);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                ),
            )
    }

    fn mask_bar(&self, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let title = if self.tool == "erase" { t("common.refine.erase") } else { t("desktop.canvas.photo.redraw") };
        let mut row = bar::bar("repaint-tools", p).child(self.leave(Some(title), p, cx)).child(rule(p));
        for (mode, name, label) in [
            (Mode::Brush, "paint-brush", "canvas.mask.brush"),
            (Mode::Rect, "marquee", "canvas.mask.rect"),
            (Mode::Eraser, "eraser", "canvas.mask.eraser"),
        ] {
            row = row.child(
                glyph(label, name, t(label), self.mode == mode, !self.busy, p)
                    .on_click(cx.listener(move |this, _, window, cx| this.pick_mode(mode, window, cx))),
            );
        }
        let (undo, redo) = (!self.steps.is_empty() && !self.busy, !self.undone.is_empty() && !self.busy);
        let more = self.anchors[3].clone();
        row.child(rule(p))
            .child(self.brush_size(p, cx))
            .child(rule(p))
            .child(
                glyph("repaint-undo", "undo", t("canvas.tools.undo"), false, undo, p)
                    .on_click(cx.listener(|this, _, _, cx| this.undo(false, cx))),
            )
            .child(
                glyph("repaint-redo", "redo", t("canvas.tools.redo"), false, redo, p)
                    .on_click(cx.listener(|this, _, _, cx| this.undo(true, cx))),
            )
            .child(
                glyph("repaint-more", "more-dots", t("canvas.tools.more"), self.mode == Mode::Lasso, !self.busy, p)
                    .child(self.anchors[3].track())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let entries = vec![
                            action("lasso", t("canvas.mask.lasso"), true, cx, |this: &mut Self, window, cx| {
                                this.pick_mode(Mode::Lasso, window, cx);
                            }),
                            menu::Entry::Separator,
                            action("invert", t("canvas.mask.invert"), true, cx, |this: &mut Self, _, cx| this.push(Step::Invert, cx)),
                            action("delete", t("canvas.mask.clear"), this.selected(), cx, |this: &mut Self, _, cx| {
                                this.push(Step::Clear, cx)
                            }),
                        ];
                        this.open_menu(&more, entries, 180., cx);
                    })),
            )
    }

    fn pick_mode(&mut self, mode: Mode, window: &mut Window, cx: &mut Context<Self>) {
        if !self.busy {
            self.focus.focus(window, cx);
            self.mode = mode;
            self.spot = None;
            cx.notify();
        }
    }

    fn set_ratio(&mut self, ratio: &'static str) {
        self.ratio = ratio;
        let crop = self.tool == "crop";
        match ratio {
            "free" => {}
            "original" if crop => self.frame = Frame::centered(1., 1.),
            "original" => self.frame = Frame::centered(super::EXTENDED, super::EXTENDED),
            _ => {
                if let Some((_, target)) = RATIOS.iter().find(|(key, _)| *key == ratio) {
                    let wide = target / self.aspect();
                    self.frame = if crop {
                        Frame::centered(wide.min(1.), wide.recip().min(1.))
                    } else {
                        Frame::centered(wide.max(1.), wide.recip().max(1.))
                    };
                }
            }
        }
    }

    fn ratio_button(&self, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let at = self.anchors[0].clone();
        select("picture-ratio", Some("aspect-ratio"), ratio_name(self.ratio), !self.busy, &at.clone(), p).on_click(cx.listener(
            move |this, _, _, cx| {
                if this.busy {
                    return;
                }
                let entries = RATIOS
                    .iter()
                    .map(|&(key, _)| choice(ratio_name(key), this.ratio == key, cx, move |this: &mut Self, _, _| this.set_ratio(key)))
                    .collect();
                this.open_menu(&at, entries, 160., cx);
            },
        ))
    }

    /// 精细度与分辨率
    fn outputs(&self, p: Palette, cx: &Context<Self>) -> [Stateful<Div>; 2] {
        let quality = self.price().0;
        let tier = |q: &str| t(&format!("composer.quality.{q}"));
        let (first, second) = (self.anchors[1].clone(), self.anchors[2].clone());
        let size = self.resolutions.get(self.resolution).map_or("", |r| r.name);
        [
            select("repaint-quality", None, tier(quality), !self.busy, &self.anchors[1], p).on_click(cx.listener(move |this, _, _, cx| {
                let Some(resolution) = this.resolutions.get(this.resolution).filter(|_| !this.busy) else { return };
                let current = this.price().0;
                let entries = resolution
                    .qualities
                    .iter()
                    .map(|&(q, _)| choice(tier(q), q == current, cx, move |this: &mut Self, _, _| this.quality = q))
                    .collect();
                this.open_menu(&first, entries, 140., cx);
            })),
            select("repaint-resolution", None, size, !self.busy, &self.anchors[2], p).on_click(cx.listener(move |this, _, _, cx| {
                if this.busy {
                    return;
                }
                let entries = this
                    .resolutions
                    .iter()
                    .enumerate()
                    .map(|(i, r)| choice(r.name, i == this.resolution, cx, move |this: &mut Self, _, _| this.resolution = i))
                    .collect();
                this.open_menu(&second, entries, 120., cx);
            })),
        ]
    }

    fn send(&self, height: f32, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let label = match self.tool.as_str() {
            "erase" => t("common.refine.erase"),
            "outpaint" => t("common.refine.outpaint"),
            _ => t("desktop.canvas.photo.redraw"),
        };
        let credits = self.price().1;
        let problem = self.problem(cx);
        spend("repaint-submit", height, Some(credits), label, problem.is_some() || self.busy, p)
            .tooltip(tooltip::text(problem.clone().unwrap_or_else(|| t("common.refine.rights"))))
            .on_click(cx.listener(move |this, _, _, cx| match &problem {
                _ if this.busy => {}
                Some(problem) => toast::show(cx, problem.clone(), false),
                None => this.submit(cx),
            }))
    }

    /// 原图读取失败时代替参数的提示
    fn broken(&self, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        bar::bar("repaint-broken", p)
            .child(self.leave(None, p, cx))
            .child(rule(p))
            .child(div().px(px(8.)).t_body().text_color(p.warning).child(t("canvas.picture.failed")))
            .child(press("retry-photo", "refresh", t("common.retry"), true, p).on_click(cx.listener(|_, _, _, cx| cx.emit(super::Retry))))
    }

    fn prompt_field(&self, p: Palette) -> Div {
        div()
            .w_full()
            .h(px(PROMPT))
            .rounded(px(8.))
            .bg(p.background)
            .child(Textarea::new(&self.prompt).disabled(self.busy).appearance(false).bordered(false).h(px(PROMPT)))
    }

    fn split_bar(&self, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let chosen = self.grid.chosen().len();
        let (columns, rows) = (self.grid.columns.len() + 1, self.grid.rows.len() + 1);
        let at = self.anchors[0].clone();
        let problem = self.problem(cx);
        let ready = problem.is_none() && !self.busy;
        let send = |group: bool| {
            let problem = problem.clone();
            cx.listener(move |this: &mut Self, _: &ClickEvent, _, cx| match &problem {
                _ if this.busy => {}
                Some(problem) => toast::show(cx, problem.clone(), false),
                None => {
                    this.group = group;
                    this.submit(cx);
                }
            })
        };
        bar::bar("picture-split", p)
            .track_focus(&self.focus)
            .child(self.leave(Some(t("canvas.picture.split")), p, cx))
            .child(rule(p))
            .child(select("picture-grid", Some("grid-lines"), format!("{columns} × {rows}"), !self.busy, &at.clone(), p).on_click(
                cx.listener(move |this, _, _, cx| {
                    if !this.busy {
                        let target = cx.weak_entity();
                        let entry = menu::Entry::Custom(std::rc::Rc::new(move |_, cx, close| lattice(target.clone(), close, cx)));
                        this.open_menu(&at, vec![entry], 184., cx);
                    }
                }),
            ))
            .child(rule(p))
            .child(
                div()
                    .px(px(12.))
                    .flex_none()
                    .t_body()
                    .text_color(p.secondary)
                    .child(t_with("desktop.canvas.photo.chosen", &[("count", number::integer(chosen as i64))])),
            )
            .child(rule(p))
            .child(press("split-group", "focus", t("desktop.canvas.photo.group"), ready && chosen > 1, p).on_click(send(true)))
            .child(rule(p))
            .child(press("repaint-submit", "add-square", t("desktop.canvas.photo.send"), ready, p).on_click(send(false)))
    }

    /// 图片上方的条
    pub(in crate::canvas) fn top(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let content = match self.tool.as_str() {
            "erase" | "inpaint" => self.mask_bar(p, cx),
            "crop" if self.original == Some(false) => self.broken(p, cx),
            "crop" => {
                let problem = self.problem(cx);
                let blocked = problem.is_some() || self.busy;
                bar::bar("picture-crop", p).child(self.leave(None, p, cx)).child(rule(p)).child(self.ratio_button(p, cx)).child(
                    bar::confirm("repaint-submit", t("common.confirm"), blocked, p).on_click(cx.listener(move |this, _, _, cx| {
                        match &problem {
                            _ if this.busy => {}
                            Some(problem) => toast::show(cx, problem.clone(), false),
                            None => this.submit(cx),
                        }
                    })),
                )
            }
            _ => return None,
        };
        let shown = !matches!(self.tool.as_str(), "erase" | "inpaint") || self.over_menu();
        Some(content.track_focus(&self.focus).when(shown, |d| d.children(self.dropdown(false, window, cx))).into_any_element())
    }

    /// 打开的菜单属于上方的条
    fn over_menu(&self) -> bool {
        self.menu.as_ref().is_some_and(|(bounds, _)| bounds.origin == self.anchors[3].get().origin)
    }

    /// 图片下方的条或面板
    pub(in crate::canvas) fn bottom(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let tool = self.tool.as_str();
        if tool == "crop" {
            return None;
        }
        if self.original == Some(false) {
            return Some(self.broken(p, cx).into_any_element());
        }
        if tool == "split" {
            return Some(self.split_bar(p, cx).children(self.dropdown(true, window, cx)).into_any_element());
        }
        let extending = tool == "outpaint";
        let mut row = if tool == "inpaint" || self.describing {
            div().id("repaint-settings").h_flex().items_center().w_full().h(px(32.)).gap(px(4.))
        } else {
            bar::bar("repaint-settings", p)
        };
        if extending {
            row = row.child(self.leave(None, p, cx)).child(rule(p));
        }
        let [quality, resolution] = self.outputs(p, cx);
        row = row.child(quality);
        if extending {
            row = row.child(self.ratio_button(p, cx));
        }
        row = row.child(resolution);
        if extending {
            row =
                row.child(glyph("outpaint-describe", "prompt", t("canvas.outpaint.placeholder"), self.describing, !self.busy, p).on_click(
                    cx.listener(|this, _, window, cx| {
                        this.describing = !this.describing;
                        if this.describing {
                            this.prompt.update(cx, |input, cx| input.focus(window, cx));
                        } else {
                            this.focus.focus(window, cx);
                        }
                        cx.notify();
                    }),
                ));
        }
        let wide = tool == "inpaint" || self.describing;
        let row = row.when(wide, |d| d.child(div().flex_1())).child(rule(p)).child(self.send(32., p, cx));
        let dropdown = if self.over_menu() && !extending { None } else { self.dropdown(true, window, cx) };
        let body = if wide {
            bar::panel("repaint-panel", 430., 16., p).p(px(8.)).v_flex().gap(px(8.)).child(self.prompt_field(p)).child(row)
        } else {
            row
        };
        Some(body.when(extending, |d| d.track_focus(&self.focus)).children(dropdown).into_any_element())
    }
}

/// 行列选择：悬停预览，点击确定
fn lattice(target: WeakEntity<Repaint>, close: menu::Action, cx: &mut App) -> AnyElement {
    let p = cx.theme();
    let (columns, rows) = target.upgrade().map_or((2, 2), |this| (this.read(cx).grid.columns.len() + 1, this.read(cx).grid.rows.len() + 1));
    let mut body = div().v_flex().gap(px(4.)).p(px(4.));
    for row in 1..=LINES {
        let mut line = div().h_flex().gap(px(4.));
        for column in 1..=LINES {
            let on = column <= columns && row <= rows;
            let target = target.clone();
            let close = close.clone();
            line = line.child(
                div()
                    .id(("picture-lattice", row * 10 + column))
                    .size(px(29.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(if on { p.accent } else { p.border })
                    .bg(if on { p.accent.opacity(0.12) } else { p.background.into() })
                    .cursor_pointer()
                    .hover(|d| d.border_color(p.accent))
                    .tooltip(tooltip::text(format!("{column} × {row}")))
                    .on_click(move |_, window, cx| {
                        let _ = target.update(cx, |this, cx| {
                            this.grid = super::picture::Grid::even(column, row);
                            this.grid.edited = true;
                            cx.notify();
                        });
                        close(window, cx);
                    }),
            );
        }
        body = body.child(line);
    }
    body.into_any_element()
}
