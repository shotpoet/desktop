//! 以一张参考图为输入的模型与规格选择

use super::super::inspector::params;
use super::*;
use crate::ui::{
    icon,
    model_icon::{model_icon, model_icon_opt},
    popup::{self, Align, Place, Side},
    tooltip,
};
use gpui_kit::component::input::Input;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Menu {
    Models,
    Settings,
}

fn aspect(ratio: &str) -> Option<f64> {
    let (w, h) = ratio.split_once(':')?;
    let value = w.parse::<f64>().ok()? / h.parse::<f64>().ok()?;
    (value.is_finite() && value > 0.).then_some(value)
}

fn normalize(draft: &mut Value, models: &[Model]) {
    params::normalize(draft, &json!([{"role":"ref"}]), models);
}

pub(super) fn reference_draft(node: &Value, models: &[Model], previous: &Value) -> Value {
    let generation = &node["generation"];
    let model = [&generation["model"], &previous["model"]]
        .into_iter()
        .find_map(|id| models.iter().find(|m| m.id == *id))
        .or_else(|| models.first());
    let mut draft = json!({"kind":"image","model":model.map(|m|&m.id),"ratio":"16:9",
        "resolution":previous["resolution"],"quality":previous["quality"],"outputs":1,"prompt":[]});
    normalize(&mut draft, models);
    if let Some(model) = models.iter().find(|m| m.id == draft["model"]) {
        let caps = model.capabilities_of(Some(InputMode::Image));
        let resolution = draft["resolution"].as_str().unwrap_or_default();
        let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
        let image = output(node);
        let target = match (image["width"].as_f64(), image["height"].as_f64()) {
            (Some(w), Some(h)) if w > 0. && h > 0. => w / h,
            _ => generation["ratio"].as_str().and_then(aspect).unwrap_or(1.),
        };
        if let Some((best, _)) =
            ratios.iter().filter_map(|r| Some((r, (aspect(r)? / target).ln().abs()))).min_by(|a, b| a.1.total_cmp(&b.1))
        {
            draft["ratio"] = json!(best);
        }
    }
    draft
}

fn quality(q: &str, short: bool) -> String {
    match q {
        "max" | "xhigh" if short => t(&format!("composer.quality.{q}Short")),
        "max" | "xhigh" | "low" | "medium" | "high" => t(&format!("composer.quality.{q}")),
        _ => q.to_owned(),
    }
}

fn ratio_label(s: &str) -> String {
    if s == "auto" { t("common.ratioAuto") } else { s.to_owned() }
}

fn summary(draft: &Value) -> String {
    let mut labels = vec![
        ratio_label(draft["ratio"].as_str().unwrap_or_default()),
        draft["resolution"].as_str().unwrap_or_default().to_owned(),
        quality(draft["quality"].as_str().unwrap_or_default(), false),
    ];
    if draft["transparent"] == true {
        labels.push(t("composer.background.transparent"));
    }
    labels.push(format!("{}x", draft["outputs"]));
    labels.retain(|s| !s.is_empty());
    labels.join(" · ")
}

impl Camera {
    fn current(&self) -> Option<&Model> {
        self.models.iter().find(|m| m.id == self.draft["model"])
    }

    fn change(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        self.draft[key] = value;
        normalize(&mut self.draft, &self.models);
        cx.notify();
    }

    pub(super) fn buttons(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let current = self.current();
        let enabled = current.is_some_and(|m| !m.capabilities_of(Some(InputMode::Image)).resolutions.is_empty());
        let trigger = |id: &'static str, menu, bounds: &BoundsCell, enabled: bool| {
            div()
                .id(id)
                .relative()
                .min_w(px(36.))
                .h(px(36.))
                .h_flex()
                .gap(px(8.))
                .px(px(8.))
                .rounded(px(12.))
                .text_color(p.primary)
                .t_body()
                .child(bounds.track())
                .when(!enabled, |el| el.opacity(0.48))
                .when(enabled, |el| {
                    el.cursor_pointer().hover(|s| s.bg(p.surface_hover)).on_click(cx.listener(move |this, _, window, cx| {
                        if menu == Menu::Models {
                            this.search.update(cx, |s, cx| s.set_value("", window, cx));
                        }
                        this.menu = Some(menu);
                        cx.notify();
                    }))
                })
        };
        let label = current.map_or_else(|| t("composer.models"), |m| m.name.clone());
        let settings = summary(&self.draft);
        div()
            .h_flex()
            .min_w_0()
            .gap(px(4.))
            .child(
                trigger("camera-models", Menu::Models, &self.model_button, current.is_some())
                    .max_w(px(240.))
                    .child(model_icon_opt(current, &self.icons, p))
                    .child(div().min_w_0().truncate().child(label.clone()))
                    .tooltip(tooltip::text(label)),
            )
            .child(
                trigger("camera-settings", Menu::Settings, &self.settings_button, enabled)
                    .child(icon("sliders", 20, p.primary))
                    .child(div().min_w_0().truncate().child(settings.clone()))
                    .tooltip(tooltip::text(settings)),
            )
    }

    pub(super) fn menu(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let available = f32::from(window.viewport_size().height) - 32.;
        let base = div()
            .v_flex()
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let (bounds, body) = match self.menu? {
            Menu::Models => {
                (&self.model_button, base.w(px(400.)).h(px(available.min(600.))).p(px(8.)).gap(px(8.)).child(self.picker(window, cx)))
            }
            Menu::Settings => (&self.settings_button, base.w(px(344.)).max_h(px(available)).child(self.settings(self.current()?, cx))),
        };
        let entity = cx.entity().downgrade();
        Some(popup::popup(window, cx, bounds.get(), Place::new(Side::Above, Align::Start, 4.), body, move |_, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.menu = None;
                cx.notify();
            });
        }))
    }

    fn picker(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let keyword = self.search.read(cx).value().trim().to_lowercase();
        let models = self
            .models
            .iter()
            .enumerate()
            .filter(|(_, m)| {
                keyword.is_empty() || m.name.to_lowercase().contains(&keyword) || m.description.to_lowercase().contains(&keyword)
            })
            .collect::<Vec<_>>();
        let list = div()
            .id("camera-model-list")
            .min_h_0()
            .flex_1()
            .overflow_y_scroll()
            .when(models.is_empty(), |el| el.child(div().p(px(16.)).t_small().text_color(p.secondary).child(t("composer.noModels"))))
            .children(models.into_iter().map(|(i, m)| {
                let selected = self.draft["model"] == m.id;
                let pill =
                    || div().h_flex().h(px(16.)).px(px(6.)).gap(px(2.)).rounded(px(5.)).bg(p.alpha1).t_label().text_color(p.secondary);
                let labels = div()
                    .h_flex()
                    .gap(px(4.))
                    .child(model_icon(m, &self.icons, p))
                    .child(div().t_body().min_w_0().truncate().child(m.name.clone()))
                    .when(m.is_subscription, |el| {
                        el.child(div().size(px(16.)).rounded(px(5.)).bg(p.accent).flex().items_center().justify_center().child(icon(
                            "upgrade-mini",
                            12,
                            p.inverse,
                        )))
                    })
                    .when(m.is_new, |el| el.child(pill().bg(p.tertiary).text_color(p.inverse).child(t("composer.newTag"))));
                let tags = div()
                    .h_flex()
                    .gap(px(4.))
                    .children(m.starting_price().map(|price| {
                        pill().pl(px(2.)).child(icon("credit-solid", 12, p.tertiary)).child(crate::ui::compact_credits(price))
                    }))
                    .child(pill().child(t("composer.tags.imageRef")));
                let details = div()
                    .v_flex()
                    .min_w_0()
                    .flex_1()
                    .gap(px(4.))
                    .child(labels)
                    .when(!m.description.is_empty(), |el| {
                        el.child(div().t_label().text_color(p.tertiary).line_clamp(2).child(m.description.clone()))
                    })
                    .child(tags);
                div()
                    .id(("camera-model", i))
                    .role(Role::RadioButton)
                    .aria_label(m.name.clone())
                    .aria_selected(selected)
                    .flex()
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .cursor_pointer()
                    .hover(|style| style.bg(p.surface_hover))
                    .when(selected, |el| el.bg(p.surface_hover))
                    .child(details)
                    .when(selected, |el| el.child(icon("check", 16, p.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        this.change("model", json!(this.models[i].id), cx);
                    }))
            }));
        div()
            .v_flex()
            .min_h_0()
            .flex_1()
            .gap(px(8.))
            .child(div().px(px(8.)).pt(px(8.)).t_body().child(t("composer.models")))
            .child(
                div()
                    .mx(px(8.))
                    .h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .px(px(8.))
                    .h(px(36.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(if self.search.read(cx).focus_handle(cx).is_focused(window) { p.accent } else { p.border })
                    .child(icon("search", 20, p.disabled))
                    .child(Input::new(&self.search).appearance(false).bordered(false).aria_label(t("composer.searchModels"))),
            )
            .child(div().px(px(8.)).t_caption().text_color(p.tertiary).child(t("common.image")))
            .child(list)
    }

    fn settings(&self, model: &Model, cx: &Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let caps = model.capabilities_of(Some(InputMode::Image));
        let resolution = self.draft["resolution"].as_str().unwrap_or_default();
        let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
        let qualities = model.qualities_of(resolution, caps);
        let label = |key: &str| div().v_flex().gap(px(4.)).flex_none().child(div().t_caption().text_color(p.secondary).child(t(key)));
        let group = |key: &'static str, title: &str, options: Vec<(Value, SharedString)>| {
            let entity = cx.entity().downgrade();
            let value = if key == "transparent" { json!(self.draft[key] == true) } else { self.draft[key].clone() };
            label(title).child(segmented(key, options, &value, cx, move |value, _, cx| {
                let _ = entity.update(cx, |this, cx| this.change(key, value, cx));
            }))
        };
        let mut fields = div().id("camera-fields").overflow_y_scroll().min_h_0().v_flex().gap(px(16.)).p(px(16.));
        if !ratios.is_empty() {
            fields = fields.child(label("common.ratio").child(self.ratios(ratios, cx)));
        }
        fields =
            fields.child(group("resolution", "common.resolution", caps.resolutions.iter().map(|s| (json!(s), s.clone().into())).collect()));
        if !qualities.is_empty() {
            fields =
                fields.child(group("quality", "common.quality", qualities.iter().map(|q| (json!(q), quality(q, true).into())).collect()));
        }
        if caps.transparent {
            fields = fields.child(group(
                "transparent",
                "composer.background.title",
                vec![(json!(false), t("composer.background.opaque").into()), (json!(true), t("composer.background.transparent").into())],
            ));
        }
        fields.child(group("outputs", "common.output", (1..=4).map(|i| (json!(i), i.to_string().into())).collect()))
    }

    fn ratios(&self, ratios: &[String], cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let count = ratios.len();
        let columns = count.div_ceil(count.div_ceil(7));
        div().v_flex().bg(p.surface_hover).p(px(2.)).rounded(px(12.)).children(ratios.chunks(columns).enumerate().map(|(row, items)| {
            div().h_flex().children(items.iter().enumerate().map(|(i, r)| {
                let selected = self.draft["ratio"] == *r;
                let v = aspect(r).unwrap_or(1.) as f32;
                let glyph = div()
                    .relative()
                    .when(r == "auto", |el| {
                        el.child(div().absolute().size(px(4.)).top(px(3.)).right(px(3.)).border_t_1().border_r_1().border_color(p.primary))
                            .child(
                                div().absolute().size(px(4.)).bottom(px(3.)).left(px(3.)).border_b_1().border_l_1().border_color(p.primary),
                            )
                    })
                    .w(px((16. * v).round().clamp(2., 16.)))
                    .h(px((16. / v).round().clamp(2., 16.)))
                    .rounded(px(3.))
                    .border_1()
                    .border_color(p.primary);
                let ratio = json!(r);
                div()
                    .id(("camera-ratio", row * columns + i))
                    .v_flex()
                    .w(relative(1. / columns as f32))
                    .h(px(56.))
                    .gap(px(4.))
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .rounded(px(10.))
                    .t_caption()
                    .when(selected, |el| el.bg(p.surface).shadow(p.thumb()))
                    .child(div().size(px(20.)).flex().items_center().justify_center().child(glyph))
                    .child(ratio_label(r))
                    .on_click(cx.listener(move |this, _, _, cx| this.change("ratio", ratio.clone(), cx)))
            }))
        }))
    }
}
