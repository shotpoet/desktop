//! 蒙版工具、画笔大小、扩图比例与输出参数

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Drag, Frame, Mode, Repaint, Step};
use crate::{
    canvas::surface::tool,
    i18n::{t, t_with},
    theme::{Palette, ThemeExt, Typography},
    ui::{button, icon, popup::BoundsCell, segmented::segmented},
};

const GAP: f32 = 12.;
const TOOLBAR: f32 = 34.;
const FIELD: f32 = 40.;
const PROMPT: f32 = 56.;
const FOOTER: f32 = 36.;
const RIGHTS: f32 = 16.;
const RATIOS: [(&str, f32); 7] =
    [("free", 0.), ("original", 0.), ("1:1", 1.), ("4:3", 4. / 3.), ("3:4", 3. / 4.), ("16:9", 16. / 9.), ("9:16", 9. / 16.)];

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

impl Repaint {
    pub(in crate::canvas) fn height(&self) -> f32 {
        if self.tool == "crop" {
            return FIELD + FOOTER + 2. * GAP;
        }
        if self.tool == "split" {
            return FIELD + FOOTER + 3. * GAP + 24.;
        }
        let top = if self.tool == "outpaint" {
            FIELD
        } else if self.mode.freehand() {
            TOOLBAR + GAP + FIELD
        } else {
            TOOLBAR
        };
        let prompt = if self.tool == "erase" { 0. } else { GAP + PROMPT };
        top + prompt + GAP + FIELD + GAP + RIGHTS + GAP + FOOTER + GAP
    }

    fn toolbar(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut row = div().h_flex().items_center().justify_center().gap(px(4.)).h(px(TOOLBAR));
        for (mode, glyph, label) in [
            (Mode::Brush, "inpaint", "canvas.mask.brush"),
            (Mode::Eraser, "eraser", "canvas.mask.eraser"),
            (Mode::Rect, "marquee", "canvas.mask.rect"),
            (Mode::Lasso, "lasso", "canvas.mask.lasso"),
        ] {
            row = row.child(tool(label, glyph, label, self.mode == mode, p).on_click(cx.listener(move |this, _, window, cx| {
                if !this.busy {
                    this.focus.focus(window, cx);
                    this.mode = mode;
                    this.spot = None;
                    cx.notify();
                }
            })));
        }
        row = row.child(div().h(px(16.)).w(px(1.)).mx(px(4.)).bg(p.border));
        for (glyph, label, enabled) in [
            ("invert", "canvas.mask.invert", true),
            ("delete", "canvas.mask.clear", self.selected()),
            ("undo", "canvas.tools.undo", !self.steps.is_empty()),
            ("redo", "canvas.tools.redo", !self.undone.is_empty()),
        ] {
            let enabled = enabled && !self.busy;
            row = row.child(tool(label, glyph, label, false, p).when(!enabled, |d| d.opacity(0.4).cursor_default()).when(enabled, |d| {
                d.on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    match glyph {
                        "invert" => this.push(Step::Invert, cx),
                        "delete" => this.push(Step::Clear, cx),
                        _ => this.undo(glyph == "redo", cx),
                    }
                }))
            }));
        }
        row
    }

    fn brush_size(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let fraction = (self.brush - 1.) / 39.;
        let label = format!("{} {}", t("canvas.mask.size"), self.brush);
        slider("repaint-size", label, fraction, &self.slider, p)
            .track_focus(&self.slider_focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.begin(Drag::Size, event, window, cx);
                }),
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
            }))
    }

    fn ratios(&self, cx: &Context<Self>) -> impl IntoElement {
        let options = RATIOS
            .iter()
            .map(|&(key, value)| {
                let label = if value == 0. { t(&format!("canvas.picture.{key}")) } else { key.to_owned() };
                (key, label.into())
            })
            .collect();
        let handle = cx.entity();
        segmented("outpaint-ratio", options, &self.ratio, cx, move |ratio, window, cx| {
            handle.update(cx, |this, cx| {
                if this.busy {
                    return;
                }
                this.focus.focus(window, cx);
                this.ratio = ratio;
                match ratio {
                    "free" => {}
                    "original" if this.tool == "crop" => this.frame = Frame::centered(1., 1.),
                    "original" => this.frame = Frame::centered(1.5, 1.5),
                    _ => {
                        if let Some((_, target)) = RATIOS.iter().find(|(key, _)| *key == ratio) {
                            let wide = target / this.aspect();
                            this.frame = if this.tool == "crop" {
                                Frame::centered(wide.min(1.), wide.recip().min(1.))
                            } else {
                                Frame::centered(wide.max(1.), wide.recip().max(1.))
                            };
                        }
                    }
                }
                cx.notify();
            });
        })
    }

    fn slices(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut row = div().h_flex().h(px(FIELD)).items_center().gap(px(24.));
        let cols = self.grid.columns.len() + 1;
        let rows = self.grid.rows.len() + 1;
        for (vertical, n, key) in [(true, cols, "columns"), (false, rows, "rows")] {
            let mut group = div().h_flex().items_center().gap(px(4.)).t_body().child(t(&format!("canvas.picture.{key}")));
            for (plus, glyph, label) in [(false, "minus", "canvas.picture.fewer"), (true, "plus", "canvas.picture.more")] {
                let enabled = !self.busy && if plus { n < 5 } else { n > 1 };
                let id = ("picture-count", usize::from(vertical) * 2 + usize::from(plus));
                group =
                    group.child(tool(id, glyph, label, false, p).when(!enabled, |b| b.opacity(0.4).cursor_default()).when(enabled, |b| {
                        b.on_click(cx.listener(move |this, _, _, cx| {
                            let n = if plus { n + 1 } else { n - 1 };
                            let (x, y) = if vertical { (n, rows) } else { (cols, n) };
                            this.grid = super::picture::Grid::even(x, y);
                            this.grid.edited = true;
                            cx.notify();
                        }))
                    }));
                if !plus {
                    group = group.child(div().w(px(20.)).text_center().tabular().child(n.to_string()));
                }
            }
            row = row.child(group);
        }
        row
    }

    fn settings(&self, cx: &Context<Self>) -> Div {
        let resolutions = self.resolutions.iter().enumerate().map(|(i, r)| (i, r.name.into())).collect();
        let qualities = self
            .resolutions
            .get(self.resolution)
            .into_iter()
            .flat_map(|r| &r.qualities)
            .map(|&(q, _)| (q, t(&format!("composer.quality.{q}")).into()))
            .collect();
        let handle = cx.entity();
        let size = segmented("repaint-resolution", resolutions, &self.resolution, cx, move |index, window, cx| {
            handle.update(cx, |this, cx| {
                if !this.busy {
                    this.focus.focus(window, cx);
                    this.resolution = index;
                    cx.notify();
                }
            });
        });
        let handle = cx.entity();
        let selected = self.price().0;
        let quality = segmented("repaint-quality", qualities, &selected, cx, move |quality, window, cx| {
            handle.update(cx, |this, cx| {
                if !this.busy {
                    this.focus.focus(window, cx);
                    this.quality = quality;
                    cx.notify();
                }
            });
        });
        div()
            .h_flex()
            .gap(px(8.))
            .h(px(FIELD))
            .w_full()
            .child(div().flex_1().min_w_0().child(size))
            .child(div().flex_1().min_w_0().child(quality))
    }

    fn footer(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let credits = self.price().1;
        let mut info = div().h_flex().items_center().gap(px(4.)).t_body().text_color(p.secondary).flex_1().min_w_0();
        if self.original == Some(false) {
            info = info.child(t("canvas.picture.failed")).child(
                button::outline("retry-photo", t("common.retry")).small().on_click(cx.listener(|_, _, _, cx| cx.emit(super::Retry))),
            );
        } else if self.original.is_none() {
            info = info.child(t("canvas.addTo.loading"));
        } else if self.tool == "crop" {
            let (w, h) = self.size;
            info = info.child(format!(
                "{} × {}",
                (self.frame.w * w as f32).round().max(1.) as u32,
                (self.frame.h * h as f32).round().max(1.) as u32
            ));
        } else if self.tool == "split" {
            info = info.t_caption().child(t("canvas.picture.splitHint"));
        } else if let Some(note) = self.note() {
            info = info.child(note);
        } else if credits > 0 {
            info = info.child(icon("credit-solid", 16, p.secondary)).child(t_with("common.erase.cost", &[("count", credits.to_string())]));
        }
        let label = match self.tool.as_str() {
            "crop" => t("canvas.picture.crop"),
            "split" => t_with("canvas.picture.splitInto", &[("count", self.grid.chosen().len().to_string())]),
            _ => t("common.refine.confirm"),
        };
        div().h_flex().items_center().gap(px(8.)).h(px(FOOTER)).child(info).child(
            button::dark("repaint-submit", label)
                .disabled(self.disabled(cx))
                .busy(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
        )
    }
}

impl Render for Repaint {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        for old in self.stale.drain(..) {
            let _ = window.drop_image(old);
        }
        let p = cx.theme();
        let mut body = div().id("repaint-controls").track_focus(&self.focus).v_flex().w_full().gap(px(GAP)).pb(px(GAP));
        if self.tool == "crop" {
            return body.child(self.ratios(cx)).child(self.footer(cx));
        }
        if self.tool == "split" {
            return body.child(self.slices(cx)).child(self.footer(cx));
        }
        if self.tool == "outpaint" {
            body = body.child(self.ratios(cx));
        } else {
            body = body.child(self.toolbar(cx)).when(self.mode.freehand(), |d| d.child(self.brush_size(cx)));
        }
        if self.tool != "erase" {
            body = body.child(
                div()
                    .w_full()
                    .h(px(PROMPT))
                    .rounded(px(12.))
                    .bg(p.surface_hover)
                    .child(Textarea::new(&self.prompt).disabled(self.busy).appearance(false).bordered(false).h(px(PROMPT))),
            );
        }
        let rights = div().h(px(RIGHTS)).w_full().truncate().t_caption().text_color(p.tertiary).child(t("common.refine.rights"));
        body.child(self.settings(cx)).child(rights).child(self.footer(cx))
    }
}
