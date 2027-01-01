//! 以一张参考图为输入的模型与规格选择

use super::super::inspector::params;
use super::*;
use crate::ui::wash::Wash as _;
use crate::ui::{
    model_icon::{model_icon, model_icon_opt},
    popup,
};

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

    /// 一个视角的积分
    pub(super) fn price(&self) -> Option<i64> {
        let price = params::unit_price(self.current()?, &self.draft, &json!([{"role":"ref"}]))?;
        Some(price * self.draft["outputs"].as_i64().unwrap_or(1).max(1))
    }

    /// 模型与生成参数，`compact` 时参数按钮只显示图标
    pub(super) fn buttons(&self, compact: bool, p: Palette, cx: &Context<Self>) -> Div {
        let current = self.current();
        let enabled = current.is_some_and(|m| !m.capabilities_of(Some(InputMode::Image)).resolutions.is_empty());
        let trigger = |id: &'static str, bounds: &BoundsCell, enabled: bool| {
            div()
                .id(id)
                .relative()
                .h(px(36.))
                .h_flex()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .rounded(px(8.))
                .t_body()
                .when(enabled, |el| el.wash(p.surface_hover))
                .child(bounds.track())
                .when(!enabled, |d| d.opacity(0.36))
                .when(enabled, |d| d.cursor_pointer())
        };
        let label = current.map_or_else(|| t("composer.models"), |m| m.name.clone());
        let summary = summary(&self.draft);
        let at = self.anchors[1].clone();
        div()
            .h_flex()
            .min_w_0()
            .gap(px(4.))
            .child(
                trigger("camera-models", &self.anchors[1], current.is_some())
                    .max_w(px(if compact { 170. } else { 220. }))
                    .child(model_icon_opt(current, &self.icons, p))
                    .child(div().min_w_0().truncate().child(label.clone()))
                    .child(icon("chevron-down", 16, p.primary))
                    .tooltip(tooltip::text(label))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let entries = this
                            .models
                            .iter()
                            .map(|model| {
                                let (id, icons, shown) = (model.id.clone(), this.icons.clone(), model.clone());
                                let target = cx.weak_entity();
                                let item = menu::Item::new(model.name.clone(), move |_, cx| {
                                    let _ = target.update(cx, |this, cx| this.change("model", json!(id), cx));
                                })
                                .leading(move |p| model_icon(&shown, &icons, p).into_any_element())
                                .checked(this.draft["model"] == model.id);
                                menu::Entry::Item(item)
                            })
                            .collect();
                        this.open_menu(&at, entries, 260., cx);
                    })),
            )
            .child(
                trigger("camera-settings", &self.anchors[2], enabled)
                    .child(icon("sliders", 20, p.primary))
                    .when(!compact, |d| d.child(div().min_w_0().truncate().child(summary.clone())))
                    .tooltip(tooltip::text(summary))
                    .when(enabled, |d| {
                        d.on_click(cx.listener(|this, _, _, cx| {
                            this.tuning = true;
                            cx.notify();
                        }))
                    }),
            )
    }

    /// 生成参数面板
    pub(super) fn tuning(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.tuning {
            return None;
        }
        let p = cx.theme();
        let available = f32::from(window.viewport_size().height) - 32.;
        let body = div()
            .v_flex()
            .w(px(344.))
            .max_h(px(available))
            .rounded(px(16.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .text_color(p.primary)
            .shadow(p.popover())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.settings(self.current()?, cx));
        let entity = cx.entity().downgrade();
        Some(popup::popup(window, cx, self.anchors[2].get(), Place::new(Side::Above, Align::Start, 8.), body, move |_, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.tuning = false;
                cx.notify();
            });
        }))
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
