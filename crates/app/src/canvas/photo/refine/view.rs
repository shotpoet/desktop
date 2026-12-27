//! 图片和视频精修的原件预览与输出选项

use super::*;
use crate::ui::{dialog, number::decimal, segmented::segmented};
use gpui_kit::component::input::Textarea;

fn options<T: Clone + PartialEq + 'static>(
    id: &'static str,
    items: Vec<(T, SharedString)>,
    selected: &T,
    cx: &Context<Canvas>,
    change: fn(&mut Review, T),
) -> AnyElement {
    let handle = cx.weak_entity();
    segmented(id, items, selected, cx, move |value, _, cx| {
        let _ = handle.update(cx, |canvas, cx| {
            let studio = &mut canvas.studio;
            if let Some(review) = &mut studio.review
                && !studio.saving
                && review.checking.is_none()
            {
                change(review, value);
                review.error = None;
                review.select_defaults(&studio.quote);
                cx.notify();
            }
        });
    })
    .into_any_element()
}

fn field(label: &str, content: impl IntoElement, p: Palette) -> Div {
    div().v_flex().flex_none().gap(px(8.)).child(div().t_body().text_color(p.secondary).child(t(label))).child(content)
}

impl Review {
    fn fields(&self, studio: &Studio, cx: &Context<Canvas>) -> Div {
        let p = cx.theme();
        let hint = |text: String| div().t_caption().text_color(p.secondary).child(text);
        let content = div().v_flex().flex_none().gap(px(14.));
        let (models, sizes) = self.sizes(&studio.quote);
        match self.tool {
            Tool::Cutout => {
                let input = Textarea::new(&self.prompt).disabled(studio.saving || self.checking.is_some()).h(px(70.));
                let count = self.prompt.read(cx).value().chars().count();
                content.child(field("common.refine.keep", input, p).child(
                    div().h_flex().gap(px(8.)).justify_between().child(hint(t("common.refine.keepHint"))).child(
                        div().t_caption().text_color(if count > 500 { p.warning } else { p.secondary }).child(format!("{count}/500")),
                    ),
                ))
            }
            Tool::Layers => {
                let counts = (3..=6).map(|n| (n, n.to_string().into())).collect();
                let control = options("layer-count", counts, &self.count, cx, |s, n| s.count = n);
                content.child(field("canvasRefine.layerCount", control, p).child(hint(t("canvasRefine.layerHint"))))
            }
            Tool::Image => {
                let Some(model) = models.iter().find(|m| m.version == self.version) else { return content };
                let known = |v: &str| matches!(v, "standard" | "professional" | "max");
                let versions = models
                    .iter()
                    .map(|m| {
                        let title = if known(&m.version) { t(&format!("common.refine.versions.{}", m.version)) } else { m.version.clone() };
                        (m.version.clone(), title.into())
                    })
                    .collect();
                let version = options("image-upscaler", versions, &self.version, cx, |s, v| s.version = v);
                let factors = model.factors.iter().map(|f| (*f, format!("{f}×").into())).collect();
                let factor = options("image-factor", factors, &self.factor, cx, |s, f| s.factor = f);
                content
                    .child(
                        field("common.refine.version", version, p)
                            .when(known(&model.version), |d| d.child(hint(t(&format!("common.refine.versionHints.{}", model.version))))),
                    )
                    .child(field("common.refine.factor", factor, p).child(hint(self.enlarged())))
            }
            Tool::Video => {
                let Some(size) = sizes.iter().find(|s| s.label == self.resolution) else { return content };
                let values = sizes.iter().map(|s| (s.label.clone(), s.label.clone().into())).collect();
                let resolution = options("video-resolution", values, &self.resolution, cx, |s, r| s.resolution = r);
                let rates = size.rates();
                content.child(field("common.refine.resolution", resolution, p)).when(rates.len() > 1 || self.smooth, |d| {
                    d.child(field("common.refine.fps", options("video-fps", rates, &self.smooth, cx, |s, b| s.smooth = b), p))
                })
            }
        }
    }

    fn preview(&self, height: f32, store: &AppStore, p: Palette) -> Div {
        let w = num(&self.output["width"]);
        let h = num(&self.output["height"]);
        let ratio = if w.min(h) > 0. { w / h } else { 16. / 9. };
        let area = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px((456. / ratio).min(height * 0.4)))
            .rounded(px(12.))
            .bg(p.surface_hover)
            .overflow_hidden();
        if let Some(player) = &self.player {
            return area.child(player.clone());
        }
        if let Some(image) = poster(&self.output).and_then(|path| store.image(path)) {
            return area.child(img(image).size_full().object_fit(ObjectFit::Contain));
        }
        area.child(icon(if self.tool == Tool::Video { "type-video" } else { "type-image" }, 28, p.tertiary))
    }
}

impl Canvas {
    pub(in crate::canvas::photo) fn refinement_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.studio.review.as_ref()?;
        if !self.studio.saving && !state.valid(self) {
            self.dismiss_refinement(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        self.submit_refinement(cx);
        let state = self.studio.review.as_ref()?;
        if !state.focus.contains_focused(window, cx) {
            state.focus.focus(window, cx);
        }
        let p = cx.theme();
        let size = window.viewport_size();
        let store = self.store.read(cx);
        let locked = self.studio.saving || state.checking.is_some();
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
        let retry =
            !locked && !waiting && (self.failed || self.studio.quote_failed || state.tool == Tool::Video && state.seconds.is_none());
        let disabled = waiting || locked || issue.is_some() || self.busy || state.prompt.read(cx).is_composing();
        let mut footer = div().h_flex().flex_none().gap(px(8.)).items_center().justify_end();
        if !waiting
            && !self.studio.quote_failed
            && let Ok(bill) = bill
        {
            let cost = t_with("common.erase.cost", &[("count", bill.total.to_string())]);
            footer = footer.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_flex()
                    .items_center()
                    .gap(px(5.))
                    .text_color(p.secondary)
                    .t_body()
                    .child(icon("credit-solid", 16, p.secondary))
                    .child(cost),
            );
        }
        let status = if locked || waiting {
            Some(t(if self.studio.saving {
                "canvasRefine.processing"
            } else if locked {
                "canvasVersions.checking"
            } else {
                "canvasRefine.checking"
            }))
        } else {
            issue.or_else(|| state.error.clone())
        };
        let panel =
            div()
                .id("refine-output")
                .track_focus(&state.focus)
                .w(px(520f32.min(f32::from(size.width) - 32.)))
                .max_h(size.height - px(32.))
                .v_flex()
                .overflow_y_scroll()
                .p(px(28.))
                .gap(px(16.))
                .rounded(px(20.))
                .bg(p.surface)
                .text_color(p.primary)
                .shadow(p.dialog())
                .child(
                    div()
                        .h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(8.))
                        .child(div().flex_1().t_title().child(t(state.tool.title())))
                        .children(state.seconds.map(|sec| {
                            div().t_small().text_color(p.secondary).child(t_with("composer.seconds", &[("seconds", decimal(sec, 1))]))
                        })),
                )
                .child(state.preview(f32::from(size.height), store, p))
                .child(state.fields(&self.studio, cx))
                .children(status.map(|text| {
                    div().flex_none().t_small().text_color(if locked || waiting { p.secondary } else { p.warning }).child(text)
                }))
                .child(
                    footer
                        .child(
                            button::outline("refine-cancel", t("common.cancel"))
                                .disabled(self.studio.saving)
                                .on_click(cx.listener(|this, _, window, cx| this.dismiss_refinement(window, cx))),
                        )
                        .when(retry, |d| {
                            d.child(
                                button::outline("refine-retry", t("common.retry"))
                                    .on_click(cx.listener(|this, _, _, cx| this.retry_refinement(cx))),
                            )
                        })
                        .when(!retry, |d| {
                            d.child(
                                button::dark("refine-submit", t("common.refine.confirm"))
                                    .busy(disabled)
                                    .on_click(cx.listener(|this, _, _, cx| this.confirm_refinement(cx))),
                            )
                        }),
                )
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        if this.studio.review.as_ref().is_some_and(|s| !s.prompt.read(cx).is_composing()) {
                            this.dismiss_refinement(window, cx);
                        }
                    }
                }));
        let target = cx.weak_entity();
        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |this, cx| this.dismiss_refinement(window, cx));
        }))
    }
}
