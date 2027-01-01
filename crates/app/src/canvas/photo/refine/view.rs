//! 精修的参数面板。图层分离的面板在来源下方，其余工具在来源右侧显示待生成的结果卡

use super::*;
use crate::ui::wash::Wash as _;
use crate::{
    canvas::surface::node_icon,
    ui::{
        number::decimal,
        popup::{Align, Place, Side},
    },
};
use gpui_kit::component::input::Textarea;
use stage::INSET;

const PANEL: f32 = 456.;
const NARROW: f32 = 464.;
/// 结果卡的边长、与来源的距离、标题行的高度
const RESULT: f32 = 248.;
const LINK: f32 = 104.;
const TITLE: f32 = 32.;
const GAP: f32 = 16.;
/// 参数行的高度与标签列的宽度
const ROW: f32 = 36.;
const LABEL: f32 = 116.;
const KEEP: f32 = 76.;

impl Tool {
    fn glyph(self) -> &'static str {
        match self {
            Self::Cutout => "cutout",
            Self::Image | Self::Video => "picture-upscale",
            Self::Layers => "layers",
            Self::Depth => "depth",
        }
    }

    fn hint(self) -> String {
        let key = match self {
            Self::Cutout => "cutout",
            Self::Image => "image",
            Self::Video => "video",
            Self::Layers => "layers",
            Self::Depth => "depth",
        };
        t(&format!("desktop.canvas.photo.result.{key}"))
    }
}

/// 一行参数：名称与控件
fn row(label: String, control: impl IntoElement, p: Palette) -> Div {
    div()
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(ROW))
        .child(div().w(px(LABEL)).flex_none().truncate().t_body().text_color(p.secondary).child(label))
        .child(div().flex_1().min_w_0().h_flex().items_center().gap(px(4.)).child(control))
}

/// 等宽的单选按钮，选中的为黑底
fn options<T: Clone + PartialEq + 'static>(
    id: &'static str,
    items: Vec<(T, SharedString)>,
    selected: &T,
    p: Palette,
    cx: &Context<Canvas>,
    change: fn(&mut Review, T),
) -> Div {
    div().h_flex().w_full().gap(px(4.)).children(items.into_iter().enumerate().map(|(i, (value, label))| {
        let on = value == *selected;
        div()
            .id((id, i))
            .role(Role::RadioButton)
            .aria_label(label.clone())
            .aria_selected(on)
            .flex()
            .flex_1()
            .max_w(px(100.))
            .min_w_0()
            .items_center()
            .justify_center()
            .h(px(ROW))
            .rounded(px(8.))
            .cursor_pointer()
            .bg(if on { p.primary } else { p.background })
            .text_color(if on { p.surface } else { p.primary })
            .when(on, |d| d.t_body_strong())
            .when(!on, |d| d.t_body().wash(p.surface_hover))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                let value = value.clone();
                this.change_review(cx, move |review| change(review, value));
            }))
    }))
}

impl Review {
    /// 参数行数不同，面板高度随之变化
    fn height(&self, quote: &Value) -> f32 {
        let rows = match self.tool {
            Tool::Layers => return 196.,
            Tool::Cutout => return 56. + KEEP + 8. + 20. + GAP + ROW + GAP,
            Tool::Depth => return 56. + 40. + GAP + ROW + GAP,
            Tool::Image => 3.,
            Tool::Video => {
                let (_, sizes) = self.sizes(quote);
                let rates = sizes.iter().find(|s| s.label == self.resolution).map_or(0, |s| s.rates().len());
                if rates > 1 || self.smooth { 3. } else { 2. }
            }
        };
        56. + rows * (ROW + 8.) - 8. + GAP + ROW + GAP
    }

    fn fields(&self, studio: &Studio, p: Palette, cx: &Context<Canvas>) -> Div {
        let text = |text: String| div().t_body().text_color(p.primary).child(text);
        let content = div().v_flex().flex_none().gap(px(8.));
        let (models, sizes) = self.sizes(&studio.quote);
        match self.tool {
            Tool::Cutout => {
                let count = self.prompt.read(cx).value().chars().count();
                let input = Textarea::new(&self.prompt).disabled(studio.saving).appearance(false).bordered(false).h(px(KEEP));
                content.child(div().h(px(KEEP)).rounded(px(12.)).bg(p.background).child(input)).child(
                    div()
                        .h_flex()
                        .h(px(20.))
                        .gap(px(8.))
                        .t_caption()
                        .text_color(p.secondary)
                        .child(div().flex_1().min_w_0().truncate().child(t("common.refine.keepHint")))
                        .child(div().flex_none().when(count > 500, |d| d.text_color(p.warning)).child(format!("{count}/500"))),
                )
            }
            Tool::Depth => content.child(div().h(px(40.)).t_body().text_color(p.secondary).child(t("common.refine.depthHint"))),
            Tool::Layers => {
                let counts = (3..=6).map(|n| (n, n.to_string().into())).collect();
                content
                    .child(row(t("canvasRefine.layerCount"), options("layer-count", counts, &self.count, p, cx, |s, n| s.count = n), p))
                    .child(div().h(px(32.)).t_caption().text_color(p.secondary).child(t("canvasRefine.layerHint")))
            }
            Tool::Image => {
                let Some(model) = models.iter().find(|m| m.version == self.version) else { return content };
                let title = |v: &str| {
                    if matches!(v, "standard" | "professional" | "max") { t(&format!("common.refine.versions.{v}")) } else { v.to_owned() }
                };
                let at = self.trigger.clone();
                let versions: Vec<_> = models.iter().map(|m| (m.version.clone(), title(&m.version))).collect();
                let version = bar::select("image-upscaler", Some("box-3d"), title(&self.version), !studio.saving, &self.trigger, p)
                    .h(px(ROW))
                    .bg(p.background)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let current = this.studio.review.as_ref().map(|review| review.version.clone()).unwrap_or_default();
                        let entries = versions
                            .iter()
                            .map(|(version, name)| {
                                let value = version.clone();
                                bar::choice(name.clone(), *version == current, cx, move |this: &mut Canvas, _, cx| {
                                    let value = value.clone();
                                    this.change_review(cx, move |review| review.version = value);
                                })
                            })
                            .collect();
                        let view = cx.new(|_| menu::MenuView::new(entries, 180.));
                        cx.subscribe(&view, |this, _, _, cx| this.change_review(cx, |review| review.menu = None)).detach();
                        if let Some(review) = &mut this.studio.review {
                            review.menu = Some((at.get(), view));
                        }
                        cx.notify();
                    }));
                let factors = model.factors.iter().map(|f| (*f, format!("{f}×").into())).collect();
                content
                    .child(row(t("common.refine.version"), version, p))
                    .child(row(t("common.refine.factor"), options("image-factor", factors, &self.factor, p, cx, |s, f| s.factor = f), p))
                    .child(row(t("desktop.canvas.photo.outputSize"), text(self.enlarged()), p))
            }
            Tool::Video => {
                let Some(size) = sizes.iter().find(|s| s.label == self.resolution) else { return content };
                let values = sizes.iter().map(|s| (s.label.clone(), s.label.clone().into())).collect();
                let resolution = options("video-resolution", values, &self.resolution, p, cx, |s, r| s.resolution = r);
                let rates = size.rates();
                let seconds =
                    self.seconds.map_or_else(|| "–".to_owned(), |sec| t_with("composer.seconds", &[("seconds", decimal(sec, 1))]));
                content
                    .child(row(t("common.refine.resolution"), resolution, p))
                    .when(rates.len() > 1 || self.smooth, |d| {
                        d.child(row(t("common.refine.fps"), options("video-fps", rates, &self.smooth, p, cx, |s, b| s.smooth = b), p))
                    })
                    .child(row(t("common.duration"), text(seconds), p))
            }
        }
    }

    fn picture(&self, store: &AppStore, p: Palette) -> Div {
        let area = div().size_full().rounded(px(12.)).overflow_hidden().bg(p.surface_hover).flex().items_center().justify_center();
        if let Some(player) = &self.player {
            return area.child(player.clone());
        }
        if let Some(image) = poster(&self.output).and_then(|path| store.image(path)) {
            return area.child(img(image).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover));
        }
        area.child(icon(if self.tool == Tool::Video { "type-video" } else { "type-image" }, 28, p.tertiary))
    }
}

impl Canvas {
    fn change_review(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Review)) {
        let studio = &mut self.studio;
        if let Some(review) = &mut studio.review
            && !studio.saving
        {
            change(review);
            review.error = None;
            review.select_defaults(&studio.quote);
            cx.notify();
        }
    }

    /// 参数面板：标题与关闭按钮、参数、状态和提交
    fn refinement_panel(&self, state: &Review, height: f32, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let store = self.store.read(cx);
        let locked = self.studio.saving;
        let layers = state.tool == Tool::Layers;
        let waiting = state.loading.is_some() || self.studio.quoting.is_some();
        let bill = state.bill(&self.studio.quote, cx);
        let issue = if self.failed {
            Some(t("canvas.chat.syncFailed"))
        } else if self.studio.quote_failed {
            Some(t("canvasRefine.noQuote"))
        } else {
            match &bill {
                Ok(b) => state.funds(b, store),
                Err(msg) => Some(msg.clone()),
            }
        };
        let retry = !locked
            && !waiting
            && (self.failed
                || self.studio.quote_failed
                || state.tool == Tool::Video && state.seconds.is_none()
                || bill.is_ok() && issue.is_some());
        let blocked = waiting || locked || issue.is_some() || self.busy || state.prompt.read(cx).is_composing();
        let status = if locked || waiting {
            Some(t(if locked { "canvasRefine.processing" } else { "canvasRefine.checking" }))
        } else {
            issue.or_else(|| state.error.clone())
        };
        let credits = bill.ok().filter(|_| !self.studio.quote_failed).map(|bill| bill.total);
        let action = if layers { t("desktop.canvas.photo.divide") } else { t("composer.generate") };
        let submit = if retry {
            bar::spend("refine-retry", ROW, None, t("common.retry"), false, p)
                .on_click(cx.listener(|this, _, _, cx| this.retry_refinement(cx)))
        } else {
            let reason = status.clone().filter(|_| blocked);
            bar::spend("refine-submit", ROW, credits, action, blocked, p).on_click(cx.listener(move |this, _, _, cx| match &reason {
                Some(reason) => toast::show(cx, reason.clone(), false),
                None => this.confirm_refinement(cx),
            }))
        };
        let close = cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss_refinement(window, cx));
        let title = div().flex_1().min_w_0().truncate().t_heading().child(t(state.tool.title()));
        let note = status.map(|text| {
            div().flex_1().min_w_0().truncate().t_caption().text_color(if locked || waiting { p.secondary } else { p.warning }).child(text)
        });
        let body = bar::panel("refine-output", if layers { NARROW } else { PANEL }, 16., p)
            .track_focus(&state.focus)
            .h(px(height))
            .px(px(15.))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(if layers { 51. } else { 55. }))
                    .gap(px(8.))
                    .child(title)
                    .when(layers, |d| d.children(note.is_some().then(|| div().w(px(200.)).flex())))
                    .when(!layers, |d| {
                        d.child(bar::glyph("refine-close", "close", t("common.close"), false, !locked, p).mr(px(-4.)).on_click(close))
                    }),
            )
            .child(state.fields(&self.studio, p, cx));
        let foot = div().absolute().left(px(15.)).right(px(15.)).bottom(px(15.)).h_flex().items_center().gap(px(8.));
        if layers {
            let cancel = div()
                .id("refine-cancel")
                .flex()
                .flex_1()
                .items_center()
                .justify_center()
                .h(px(ROW))
                .rounded(px(8.))
                .bg(p.background)
                .t_body()
                .cursor_pointer()
                .wash(p.surface_hover)
                .child(t("common.cancel"))
                .on_click(cx.listener(|this, _, window, cx| this.dismiss_refinement(window, cx)));
            return body
                .children(note.map(|note| div().absolute().top(px(17.)).right(px(15.)).w(px(260.)).flex().text_right().child(note)))
                .child(foot.child(cancel).child(submit.flex_1()));
        }
        body.child(foot.justify_end().children(note).child(submit))
    }

    pub(in crate::canvas::photo) fn refinement_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.studio.review.as_ref()?;
        if !self.studio.saving && !state.valid(self) {
            self.dismiss_refinement(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        if !state.focus.contains_focused(window, cx) {
            state.focus.focus(window, cx);
        }
        let p = cx.theme();
        let viewport = window.viewport_size();
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height));
        let layers = state.tool == Tool::Layers;
        let foot = state.height(&self.studio.quote);
        let (w, h) = (num(&state.output["width"]).max(1.), num(&state.output["height"]).max(1.));
        let rect = *self.boxes.get(&state.node)?;
        // 图层分离以来源为主，其余工具的来源缩小放在结果卡左侧
        let head = if layers { bar::BAR + GAP } else { 0. };
        let most = if layers {
            ((width - 160.).min(880.), height - head - TITLE - GAP - foot - 64.)
        } else {
            (if state.tool == Tool::Video { 320. } else { 240. }, RESULT - INSET * 2.)
        };
        let scale = (most.0 / w).min(most.1.max(120.) / h);
        let (iw, ih) = (w * scale, h * scale);
        let tall = if layers { ih + INSET * 2. } else { RESULT };
        let top = ((height - head - TITLE - tall - GAP - foot) / 2.).max(12.) + head + TITLE;
        let (x, y) = if layers {
            ((width - iw) / 2., top + INSET)
        } else {
            let whole = iw + INSET * 2. + LINK + RESULT + PANEL - RESULT - 144.;
            ((width - whole) / 2. + INSET, top + (RESULT - ih) / 2.)
        };
        let scene = self.photo_scene(rect, (x, y), iw, p, window, cx);
        let progress = scene.progress;
        let (x, y) = scene.place(rect.x, rect.y);
        let iw = rect.w * scene.zoom();
        let ih = iw * h / w;

        let state = self.studio.review.as_ref()?;
        let node = self.node(&state.node)?;
        let store = self.store.read(cx);
        let card = Rect { x: x - INSET, y: y - INSET, w: iw + INSET * 2., h: ih + INSET * 2. };
        let size = format!("{} × {}", w as u32, h as u32);
        let mut canvas = div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(stage::veil(progress, p))
            .child(stage::title_row(node_icon(node), edit::title(node), Some(size), card.x, card.y, card.w, p))
            .child(stage::sheet(card.x, card.y, card.w, card.h, p).p(px(INSET - 2.)).child(state.picture(store, p)));
        let panel = self.refinement_panel(state, foot, p, cx);
        let (middle, under, bar) = if layers {
            let close = cx.listener(|this, _: &ClickEvent, window, cx| this.dismiss_refinement(window, cx));
            let bar = bar::bar("refine-bar", p)
                .child(bar::glyph("refine-close", "close", t("common.close"), false, !self.studio.saving, p).on_click(close))
                .child(bar::rule(p))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(8.))
                        .pr(px(12.))
                        .child(icon("layers", 20, p.primary))
                        .child(div().t_body().child(t(state.tool.title()))),
                )
                .into_any_element();
            (card.x + card.w / 2., card.y + card.h + 12., Some(bar))
        } else {
            let left = card.x + card.w + LINK;
            let middle = card.y + card.h / 2.;
            let result = div()
                .absolute()
                .inset_0()
                .opacity(progress)
                .child(
                    div()
                        .absolute()
                        .left(px(card.x + card.w))
                        .top(px(middle - 1.))
                        .w(px(LINK * progress))
                        .h(px(2.))
                        .rounded(px(1.))
                        .bg(p.accent),
                )
                .child(stage::title_row(state.tool.glyph(), t(state.tool.title()), None, left, middle - RESULT / 2., RESULT, p))
                .child(
                    stage::sheet(left, middle - RESULT / 2., RESULT, RESULT, p)
                        .v_flex()
                        .items_center()
                        .justify_center()
                        .gap(px(14.))
                        .px(px(16.))
                        .child(icon(state.tool.glyph(), 32, p.tertiary))
                        .child(div().t_body().text_center().text_color(p.secondary).child(state.tool.hint())),
                );
            canvas = canvas.child(result);
            (left - 144. + PANEL / 2., middle + RESULT / 2. + GAP, None)
        };
        let under = under.min(height - foot - 12.).max(12.);
        let dropdown = state.menu.clone().map(|(bounds, view)| {
            let target = cx.weak_entity();
            menu::show(window, cx, &view, bounds, Place::new(Side::Below, Align::Start, 8.).menu(), move |_, cx| {
                let _ = target.update(cx, |this, cx| this.change_review(cx, |review| review.menu = None));
            })
        });
        Some(
            div()
                .id("photo-studio")
                .absolute()
                .inset_0()
                .overflow_hidden()
                .occlude()
                .opacity((progress * 3.).min(1.))
                .child(scene.layer)
                .child(canvas)
                .children(bar.map(|bar| stage::dock(bar, middle, (card.y - TITLE - 12. - bar::BAR).max(12.), -12., progress, width)))
                .child(stage::dock(panel.into_any_element(), middle, under, 16., progress, width))
                .children(dropdown)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if this.studio.review.as_ref().is_some_and(|s| !s.prompt.read(cx).is_composing()) {
                            this.dismiss_refinement(window, cx);
                        }
                    }
                }))
                .into_any_element(),
        )
    }
}
