//! 生成器的模型、参数与高级设置弹层

use std::rc::Rc;

use gpui_kit::component::input::{InputEvent, InputState};

use super::*;
use crate::pages::models::model_row;
use crate::ui::wash::Wash as _;
use crate::ui::{
    picker::lined_search,
    popup::{Place, popup},
    switch::switch,
};
use shotpoet_core::api::models::Kind;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Popup {
    Models,
    Params,
    Advanced,
}

fn trigger(id: &'static str, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(36.))
        .px(px(8.))
        .gap(px(6.))
        .rounded(px(8.))
        .bg(if on { p.surface_pressed } else { p.background })
        .t_body()
        .cursor_pointer()
        .wash_press(p.surface_hover, p.surface_pressed)
}

fn heading(text: String, p: Palette) -> Div {
    div().t_caption().text_color(p.tertiary).child(text)
}

fn option(id: SharedString, text: String, on: bool, width: f32, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .w(px(width))
        .h(px(32.))
        .px(px(4.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .t_body()
        .bg(if on { p.primary } else { p.background })
        .text_color(if on { p.inverse } else { p.primary })
        .when(!on, |d| d.cursor_pointer().wash_press(p.surface_hover, p.surface_pressed))
        .child(div().truncate().child(text))
}

fn count_label(kind: &str, count: i64) -> String {
    t_with(if kind == "video" { "desktop.canvas.maker.clips" } else { "desktop.canvas.maker.pictures" }, &[("count", count.to_string())])
}

fn ratio_label(ratio: &str) -> String {
    if matches!(ratio, "auto" | "adaptive") { t("desktop.canvas.maker.adaptive") } else { ratio.to_owned() }
}

impl Canvas {
    fn close_maker_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.maker.popup = None;
        self.focus_maker(window, cx);
        cx.notify();
    }

    pub(super) fn model_button(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let draft = &edit.value["draft"];
        let store = self.store.read(cx);
        let id = string(&draft["model"]);
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let (mark, name) = if fixed {
            let model = if draft["audio"].is_object() { self.audio_model(draft) } else { self.video_edit_model(draft) };
            let glyph = if draft["audio"].is_object() { "music" } else { "clapper" };
            (icon(glyph, 20, p.primary).into_any_element(), model.map(|model| string(&model["name"]).to_owned()))
        } else {
            match store.model(id) {
                Some(model) => (crate::ui::model_icon::model_icon(model, &store.images, p), Some(model.name.clone())),
                None => (icon("image-sparkle", 20, p.primary).into_any_element(), None),
            }
        };
        let name = name.unwrap_or_else(|| if id.is_empty() { t("desktop.canvas.maker.pickModel") } else { id.to_owned() });
        trigger("maker-model", self.inspector.maker.popup == Some(Popup::Models), p)
            .max_w(px(260.))
            .child(self.inspector.maker.model.track())
            .child(mark)
            .child(div().min_w_0().truncate().child(name))
            .child(icon("chevron-down", 16, p.primary))
            .on_click(cx.listener(|this, _, window, cx| this.open_maker_models(window, cx)))
    }

    fn open_maker_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));
        cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.store.update(cx, |store, cx| store.load_models(cx));
        let maker = &mut self.inspector.maker;
        maker.query = Some(query);
        maker.popup = Some(Popup::Models);
        cx.notify();
    }

    /// 参数摘要：比例、分辨率、时长与数量
    fn params_summary(&self, draft: &Value, cx: &App) -> Vec<String> {
        let kind = string(&draft["kind"]);
        let seconds = |value: &Value| value.as_i64().filter(|n| *n > 0).map(|n| t_with("composer.seconds", &[("seconds", n.to_string())]));
        if draft["audio"].is_object() {
            let timed = self.audio_model(draft).is_some_and(|model| {
                matches!(string(&model["operation"]), "music" | "effect") && model["maxSeconds"].as_i64().is_some_and(|n| n > 0)
            });
            return if timed { seconds(&draft["duration"]).into_iter().collect() } else { vec![] };
        }
        if draft["videoEdit"].is_object() {
            return vec![t("desktop.canvas.maker.options")];
        }
        let ratio = string(&draft["ratio"]);
        let count = draft["outputs"].as_i64().unwrap_or(1).max(1);
        let quality = string(&draft["quality"]);
        let model = self.store.read(cx).model(string(&draft["model"]));
        let rated = model.is_some_and(|model| model.qualities_of(string(&draft["resolution"]), &model.capabilities).len() > 1);
        let mut parts = vec![];
        if !ratio.is_empty() {
            parts.push(ratio_label(ratio));
        }
        if let Some(resolution) = draft["resolution"].as_str().filter(|text| !text.is_empty()) {
            parts.push(resolution.to_uppercase());
        }
        if rated && !quality.is_empty() {
            parts.push(controls::quality_label(quality));
        }
        if kind == "video" {
            parts.extend(draft["duration"].as_i64().map(|n| format!("{n}s")));
        }
        parts.push(count_label(kind, count));
        parts
    }

    pub(super) fn params_button(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let draft = &edit.value["draft"];
        let parts = self.params_summary(draft, cx);
        if parts.is_empty() {
            return None;
        }
        let special = draft["videoEdit"].is_object();
        // 比例示意：长边 16 的圆角矩形
        let shape = string(&draft["ratio"]).split_once(':').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)));
        let (w, h) = match shape.filter(|(w, h)| *w > 0. && *h > 0.) {
            Some((w, h)) if w >= h => (16., (16. * h / w).max(7.)),
            Some((w, h)) => ((16. * w / h).max(7.), 16.),
            None => (17., 13.),
        };
        let mark = if draft["kind"] == "audio" {
            icon("time", 20, p.primary).into_any_element()
        } else if special {
            icon("sliders-line", 20, p.primary).into_any_element()
        } else {
            div()
                .flex_none()
                .size(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .child(div().w(px(w)).h(px(h)).rounded(px(4.)).border(px(1.25)).border_color(p.primary))
                .into_any_element()
        };
        Some(
            trigger("maker-params", self.inspector.maker.popup == Some(Popup::Params), p)
                .child(self.inspector.maker.params.track())
                .child(mark)
                .child(div().whitespace_nowrap().child(parts.join(" · ")))
                .child(icon("chevron-down", 16, p.primary))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if special {
                        return this.show_details(cx);
                    }
                    this.inspector.maker.popup = Some(Popup::Params);
                    cx.notify();
                })),
        )
    }

    /// 画布中用过的与上次选用的模型
    fn frequent_models(&self, kind: &str, cx: &App) -> HashSet<String> {
        let mut ids: HashSet<String> = self
            .nodes
            .iter()
            .flat_map(|node| [&node["draft"], &node["generation"]])
            .filter(|record| record["kind"] == kind || record["kind"].is_null())
            .filter_map(|record| record["model"].as_str())
            .map(str::to_owned)
            .collect();
        ids.extend(self.store.read(cx).last_choice(kind)["model"].as_str().map(str::to_owned));
        ids
    }

    fn models_panel(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let maker = &self.inspector.maker;
        let query = maker.query.as_ref()?;
        let keyword = query.read(cx).value().trim().to_lowercase();
        let draft = &edit.value["draft"];
        let store = self.store.read(cx);
        let current = string(&draft["model"]);
        let kind = string(&draft["kind"]);
        let frequent = self.frequent_models(kind, cx);
        let keep = |id: &str, name: &str| {
            (!maker.frequent || frequent.contains(id)) && (keyword.is_empty() || name.to_lowercase().contains(&keyword))
        };
        let pick = |id: String| {
            cx.listener(move |this: &mut Canvas, _: &ClickEvent, window: &mut Window, cx: &mut Context<Canvas>| {
                this.choose_parameter("model", json!(id), window, cx);
                this.close_maker_popup(window, cx);
            })
        };
        let rows: Vec<AnyElement> = if draft["audio"].is_object() || draft["videoEdit"].is_object() {
            let field = if draft["audio"].is_object() { "audio" } else { "videoEdit" };
            let models = if field == "audio" { &self.inspector.audio } else { &self.inspector.video };
            models
                .iter()
                .flatten()
                .filter(|model| model["operation"] == draft[field]["operation"] && keep(string(&model["id"]), string(&model["name"])))
                .map(|model| {
                    let id = string(&model["id"]).to_owned();
                    let on = id == current;
                    div()
                        .id(SharedString::from(format!("maker-model-{id}")))
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .h(px(36.))
                        .px(px(8.))
                        .rounded(px(12.))
                        .t_body()
                        .cursor_pointer()
                        .when(on, |d| d.bg(p.surface_hover))
                        .wash(p.surface_hover)
                        .child(icon(if field == "audio" { "music" } else { "clapper" }, 20, p.primary))
                        .child(div().flex_1().min_w_0().truncate().child(string(&model["name"]).to_owned()))
                        .when(on, |d| d.child(icon("check", 16, p.primary)))
                        .on_click(pick(id))
                        .into_any_element()
                })
                .collect()
        } else {
            let wanted = if kind == "video" { Kind::Video } else { Kind::Image };
            store
                .acct
                .models
                .iter()
                .filter(|model| model.kind == wanted && keep(&model.id, &model.name))
                .map(|model| model_row(model, model.id == current, &store.images, p).on_click(pick(model.id.clone())).into_any_element())
                .collect()
        };
        let empty = rows.is_empty();
        let target = cx.weak_entity();
        let tabs = vec![(false, t("desktop.canvas.maker.allModels").into()), (true, t("desktop.canvas.maker.frequent").into())];
        Some(
            div()
                .w(px(352.))
                .max_h(px((self.size.1 - 120.).clamp(220., 480.)))
                .v_flex()
                .p(px(16.))
                .rounded(px(16.))
                .bg(p.surface)
                .shadow(p.popover())
                .text_color(p.primary)
                .child(div().flex_none().t_body().child(t("desktop.canvas.maker.pickModel")))
                .child(div().flex_none().mt(px(8.)).child(segmented("maker-model-tab", tabs, &maker.frequent, cx, move |on, _, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.inspector.maker.frequent = on;
                        cx.notify();
                    });
                })))
                .child(div().flex_none().mt(px(16.)).child(lined_search("maker-model-search", query, p)))
                .child(
                    div().id("maker-model-list").mt(px(8.)).min_h_0().overflow_y_scroll().v_flex().gap(px(4.)).children(rows).when(
                        empty,
                        |d| {
                            d.child(
                                div().py(px(24.)).flex().justify_center().t_caption().text_color(p.tertiary).child(t("composer.noModels")),
                            )
                        },
                    ),
                )
                .into_any_element(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn option_grid(
        &self,
        field: &'static str,
        title: String,
        current: &Value,
        choices: Vec<(String, Value)>,
        columns: usize,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<Div> {
        if choices.is_empty() {
            return None;
        }
        let width = (288. - 8. * (columns - 1) as f32) / columns as f32;
        Some(div().v_flex().gap(px(8.)).child(heading(title, p)).child(div().h_flex().flex_wrap().gap(px(8.)).children(
            choices.into_iter().map(|(text, value)| {
                let on = value == *current;
                option(SharedString::from(format!("maker-{field}-{value}")), text, on, width, p).when(!on, |d| {
                    d.on_click(cx.listener(move |this, _, window, cx| this.choose_parameter(field, value.clone(), window, cx)))
                })
            }),
        )))
    }

    /// 时长滑块，停在可选的秒数上
    fn duration_slider(&self, current: i64, choices: Vec<i64>, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let last = choices.len().checked_sub(1)?;
        let index = choices.iter().position(|&n| n >= current).unwrap_or(last);
        let to = if last == 0 { 1. } else { index as f32 / last as f32 };
        let at = element_tween(window, cx, "maker-duration", to, 220, cubic_out);
        let track = self.inspector.maker.duration.clone();
        let values = Rc::new(choices);
        let choose = {
            let (track, values) = (track.clone(), values.clone());
            move |this: &mut Self, x: Pixels, window: &mut Window, cx: &mut Context<Self>| {
                let bounds = track.get();
                let width = f32::from(bounds.size.width).max(1.);
                let slot = (f32::from(x - bounds.left()) / width).clamp(0., 1.) * (values.len() - 1) as f32;
                let next = values[slot.round() as usize];
                if next != current {
                    this.choose_parameter("duration", json!(next), window, cx);
                }
            }
        };
        let moved = choose.clone();
        Some(
            div().v_flex().gap(px(8.)).child(heading(t("common.duration"), p)).child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(16.))
                    .h(px(32.))
                    .child(
                        div()
                            .id("maker-duration-track")
                            .relative()
                            .flex_1()
                            .h(px(32.))
                            .cursor_pointer()
                            .child(track.track())
                            .child(div().absolute().top(px(14.)).left_0().right_0().h(px(4.)).rounded_full().bg(p.surface_hover))
                            .child(div().absolute().top(px(14.)).left_0().w(relative(at)).h(px(4.)).rounded_full().bg(p.primary))
                            .child(
                                div()
                                    .absolute()
                                    .top(px(9.))
                                    .left(relative(at))
                                    .ml(px(-7. - 7. * (2. * at - 1.)))
                                    .size(px(14.))
                                    .rounded_full()
                                    .bg(p.surface)
                                    .border_2()
                                    .border_color(p.primary),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, window, cx| choose(this, event.position.x, window, cx)),
                            )
                            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                                if event.dragging() {
                                    moved(this, event.position.x, window, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(72.))
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.background)
                            .t_body()
                            .child(t_with("composer.seconds", &[("seconds", current.to_string())])),
                    ),
            ),
        )
    }

    fn params_panel(
        &self,
        value: &Value,
        previewing: Option<bool>,
        p: Palette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (draft, inputs) = (&value["draft"], &value["inputs"]);
        let kind = string(&draft["kind"]);
        let mut sections: Vec<Div> = vec![];
        let mut sound = None;
        if draft["audio"].is_object() {
            let model = self.audio_model(draft)?;
            let (low, high) = (model["minSeconds"].as_i64().unwrap_or(1).max(1), model["maxSeconds"].as_i64()?.min(600));
            let current = draft["duration"].as_i64().unwrap_or(low);
            sections.extend(self.duration_slider(current, (low..=high).collect(), p, window, cx));
        } else {
            let store = self.store.read(cx);
            let model = params::model(draft, &store.acct.models)?.clone();
            let caps = model.capabilities_of(Some(params::mode(draft, inputs))).clone();
            let resolution = string(&draft["resolution"]);
            let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
            let durations = caps.duration_by_resolution.get(resolution).unwrap_or(&caps.durations).clone();
            let ratios: Vec<_> = ratios.iter().map(|ratio| (ratio_label(ratio), json!(ratio))).collect();
            sections.extend(self.option_grid("ratio", t("desktop.canvas.maker.ratio"), &draft["ratio"], ratios, 4, p, cx));
            let mut resolutions: Vec<_> = caps.resolutions.iter().map(|name| (name.to_uppercase(), json!(name))).collect();
            if previewing == Some(true) {
                resolutions.retain(|(_, value)| value == direct::PREVIEW);
            }
            sections.extend(self.option_grid("resolution", t("common.resolution"), &draft["resolution"], resolutions, 3, p, cx));
            let qualities: Vec<_> =
                model.qualities_of(resolution, &caps).iter().map(|name| (controls::quality_label(name), json!(name))).collect();
            sections.extend(self.option_grid("quality", t("common.quality"), &draft["quality"], qualities, 3, p, cx));
            let count = draft["outputs"].as_i64().unwrap_or(1).max(1);
            let mut counts = vec![1, 2, 4];
            if !counts.contains(&count) {
                counts.push(count);
                counts.sort_unstable();
            }
            let columns = counts.len();
            let counts = counts.into_iter().map(|n| (count_label(kind, n), json!(n))).collect();
            sections.extend(self.option_grid("outputs", t("desktop.canvas.maker.count"), &json!(count), counts, columns, p, cx));
            if kind == "video" {
                let current = draft["duration"].as_i64().unwrap_or_default();
                sections.extend(self.duration_slider(current, durations, p, window, cx));
                if let Some(on) = previewing {
                    sections.extend(self.option_grid("preview", t("composer.draft.title"), &json!(on), controls::toggle(), 2, p, cx));
                }
                sound = (caps.sound == "optional").then(|| draft["sound"] == true);
            } else if caps.transparent {
                let choices = vec![(t("composer.background.opaque"), json!(false)), (t("composer.background.transparent"), json!(true))];
                let current = json!(draft["transparent"] == true);
                sections.extend(self.option_grid("transparent", t("composer.background.title"), &current, choices, 2, p, cx));
            }
        }
        let target = cx.weak_entity();
        let toggle = sound.map(|on| {
            switch("maker-sound", on, window, cx, move |on, window, cx| {
                let _ = target.update(cx, |this, cx| this.choose_parameter("sound", json!(on), window, cx));
            })
        });
        Some(
            div()
                .w(px(320.))
                .v_flex()
                .rounded(px(20.))
                .bg(p.surface)
                .shadow(p.popover())
                .text_color(p.primary)
                .child(
                    div()
                        .id("maker-params-body")
                        .max_h(px((self.size.1 - 180.).clamp(200., 560.)))
                        .overflow_y_scroll()
                        .p(px(16.))
                        .v_flex()
                        .gap(px(16.))
                        .child(div().t_body().child(t("desktop.canvas.maker.params")))
                        .children(sections),
                )
                .children(toggle.map(|toggle| {
                    div()
                        .h_flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .h(px(52.))
                        .px(px(16.))
                        .border_t_1()
                        .border_color(p.border)
                        .t_body()
                        .child(t("desktop.canvas.maker.sound"))
                        .child(toggle)
                }))
                .into_any_element(),
        )
    }

    fn advanced_panel(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let mut rows = vec![];
        for (id, label, on) in [
            ("maker-auto-wire", "desktop.canvas.maker.autoWire", self.tools.auto_wire),
            ("maker-locate", "desktop.canvas.maker.locate", self.tools.locate),
            ("maker-enter", "desktop.canvas.maker.enterSends", self.tools.enter_sends),
        ] {
            let target = cx.weak_entity();
            let toggle = switch(id, on, window, cx, move |on, _, cx| {
                let _ = target.update(cx, |this, cx| {
                    match id {
                        "maker-auto-wire" => this.tools.auto_wire = on,
                        "maker-locate" => this.tools.locate = on,
                        _ => this.tools.enter_sends = on,
                    }
                    this.tools.save();
                    cx.notify();
                });
            });
            rows.push(div().h_flex().items_center().justify_between().h(px(52.)).t_body().child(t(label)).child(toggle).into_any_element());
        }
        rows.push(
            div()
                .id("maker-details")
                .h_flex()
                .items_center()
                .justify_between()
                .h(px(52.))
                .t_body()
                .cursor_pointer()
                .hover(|d| d.text_color(p.accent))
                .child(t("desktop.canvas.maker.details"))
                .child(icon("chevron-right", 16, p.tertiary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector.maker.popup = None;
                    this.show_details(cx);
                }))
                .into_any_element(),
        );
        div()
            .w(px(250.))
            .px(px(16.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .text_color(p.primary)
            .v_flex()
            .children(
                rows.into_iter()
                    .enumerate()
                    .map(|(index, row)| div().when(index > 0, |d| d.border_t_1().border_color(p.border)).child(row)),
            )
            .into_any_element()
    }

    pub(in crate::canvas) fn maker_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let open = self.inspector.maker.popup?;
        let p = cx.theme();
        let edit = self.inspector.active.as_ref()?;
        let maker = &self.inspector.maker;
        let (anchor, align) = match open {
            Popup::Models => (maker.model.get(), Align::Start),
            Popup::Params => (maker.params.get(), Align::Start),
            Popup::Advanced => (maker.settings.get(), Align::End),
        };
        let value = edit.value.clone();
        let previewing = self.preview_offered(&value, cx).then(|| self.previewing(edit, &value, cx));
        let body = match open {
            Popup::Models => self.models_panel(edit, p, cx)?,
            Popup::Params => self.params_panel(&value, previewing, p, window, cx)?,
            Popup::Advanced => self.advanced_panel(p, window, cx),
        };
        let target = cx.weak_entity();
        Some(popup(window, cx, anchor, Place::new(Side::Above, align, 8.).menu(), body, move |window, cx| {
            let _ = target.update(cx, |this, cx| this.close_maker_popup(window, cx));
        }))
    }

    /// 视频草稿的生成模式，由图片输入的数量与用途决定
    fn video_mode(&self, edit: &Edit) -> Option<&'static str> {
        let draft = &edit.value["draft"];
        if draft["kind"] != "video" || draft["videoEdit"].is_object() || !self.owner() || edit.save_error.is_some() {
            return None;
        }
        let pictures = self.picture_inputs(edit);
        Some(if array(&edit.value["inputs"]).iter().any(|input| input["role"] == "end") {
            "frames"
        } else if pictures.is_empty() {
            "text"
        } else {
            "image"
        })
    }

    fn picture_inputs(&self, edit: &Edit) -> Vec<usize> {
        let inputs = array(&edit.value["inputs"]).iter().enumerate();
        inputs.filter(|(_, input)| self.node(string(&input["node"])).is_some_and(|node| media(node) == "image")).map(|(i, _)| i).collect()
    }

    fn choose_video_mode(&mut self, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let pictures = self.picture_inputs(edit);
        let current = self.video_mode(edit);
        if current == Some(mode) {
            return;
        }
        let needed = match mode {
            "text" => 0,
            "image" => 1,
            _ => 2,
        };
        if pictures.len() < needed {
            return self.open_inputs(false, window, cx);
        }
        let mut value = edit.value.clone();
        let Some(inputs) = value["inputs"].as_array_mut() else { return };
        match mode {
            "text" => {
                let mut index = 0;
                inputs.retain(|_| {
                    index += 1;
                    !pictures.contains(&(index - 1))
                });
            }
            "image" => {
                for &index in &pictures {
                    inputs[index]["role"] = json!("ref");
                }
            }
            _ => {
                for (order, &index) in pictures.iter().enumerate() {
                    inputs[index]["role"] = json!(["start", "end"].get(order).unwrap_or(&"ref"));
                }
                let mut order = 0;
                inputs.retain(|_| {
                    order += 1;
                    !pictures.iter().skip(2).any(|&index| index == order - 1)
                });
            }
        }
        self.normalize_draft(&mut value, cx);
        self.set_parameters(value, true, false, window, cx);
    }

    /// 更多：生成模式、用途、首尾帧与详情
    pub(super) fn open_maker_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let editor = edit.editor.entity_id();
        let draft = &edit.value["draft"];
        let id = edit.key.clone();
        let mut entries = vec![];
        let current = draft["videoEdit"].get("operation").cloned().unwrap_or(json!("normal"));
        if let Some(mode) = self.video_mode(edit) {
            entries.push(menu::Entry::head(t("desktop.canvas.maker.mode")));
            for (glyph, name) in [("text-node", "text"), ("picture", "image"), ("first-last-frame", "frames")] {
                let target = cx.weak_entity();
                entries.push(menu::Entry::Item(
                    menu::Item::new(t(&format!("desktop.canvas.maker.modes.{name}")), move |window, cx| {
                        let _ = target.update(cx, |this, cx| {
                            if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                                this.choose_video_mode(name, window, cx);
                            }
                        });
                    })
                    .icon(glyph)
                    .checked(mode == name),
                ));
            }
            entries.push(menu::Entry::Separator);
        }
        if draft["kind"] == "video" && edit.kind == "draft" {
            let mut modes = vec![(t("common.video"), "normal")];
            modes.extend(
                Self::VIDEO_EDITS
                    .into_iter()
                    .filter(|op| current == *op || self.operation_available(op, true))
                    .map(|op| (t(&format!("canvasInspector.videoEditTools.{op}")), op)),
            );
            if modes.len() > 1 {
                for (label, op) in modes {
                    let target = cx.weak_entity();
                    entries.push(menu::Entry::Item(
                        menu::Item::new(label, move |window, cx| {
                            let _ = target.update(cx, |this, cx| {
                                if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                                    this.choose_parameter("operation", json!(op), window, cx);
                                }
                            });
                        })
                        .checked(current == op),
                    ));
                }
                entries.push(menu::Entry::Separator);
            }
        }
        let mut action = |glyph: &'static str, label: String, run: fn(&mut Canvas, &str, &mut Window, &mut Context<Canvas>)| {
            let (target, id) = (cx.weak_entity(), id.clone());
            entries.push(menu::Entry::Item(
                menu::Item::new(label, move |window, cx| {
                    let _ = target.update(cx, |this, cx| run(this, &id, window, cx));
                })
                .icon(glyph),
            ));
        };
        if self.frame_ratio(&edit.value, cx).is_some() {
            action("aspect-ratio", t("canvas.menu.matchFrame"), |this, _, window, cx| this.match_frame(window, cx));
        }
        let framed = |role: &str| array(&edit.value["inputs"]).iter().any(|input| input["role"] == role);
        if framed("start") && framed("end") {
            action("swap", t("composer.frames.swap"), |this, id, window, cx| this.swap_frames(id, window, cx));
        }
        if edit.kind == "draft" && self.ancestors(&edit.key).len() > 1 {
            action("play", t("canvas.menu.generateTo"), |this, id, _, cx| this.plan_nodes(this.ancestors(id), cx));
        }
        action("info", t("common.info"), |this, _, _, cx| this.show_details(cx));
        let menu = cx.new(|_| MenuView::new(entries, 200.));
        let at = self.inspector.maker.more.get();
        self.show_inspector_menu(at, menu, window, cx);
    }
}
