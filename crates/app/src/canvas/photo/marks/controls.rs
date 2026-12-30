//! 标注编号与时间、画布参考素材、模型参数和生成费用

use super::*;
use crate::ui::popup::{Align, Place, Side};
use gpui_kit::component::input::Textarea;

fn title(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        _ => value.to_string(),
    }
}

impl Marks {
    fn select(&mut self, key: &str, value: Value, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if self.busy {
            return;
        }
        if key == "capture" {
            self.focus.focus(window, cx);
            self.capture(
                match value.as_str() {
                    Some("first") => Submit::First,
                    Some("last") => Submit::Last,
                    Some("use") => Submit::Reference,
                    _ => Submit::Current,
                },
                cx,
            );
            cx.notify();
            return;
        } else if key == "asset" {
            let Some((name, asset)) = self.choices.get(value.as_u64().unwrap_or_default() as usize) else { return };
            if self.assets.contains(asset) {
                return;
            }
            let field = if asset.kind == "image" { "ref" } else { &asset.kind };
            let index = self.assets.iter().filter(|a| a.kind == asset.kind).count() + 1;
            let part = json!({(field):index,"name":name});
            self.assets.push(asset.clone());
            self.prompt.update(cx, |s, cx| {
                let at = s.cursor();
                s.focus(window, cx);
                let _ = s.replace_range_with_token(at..at, prompt::as_token(&part), window, cx);
            });
        } else {
            if key == "model"
                && let Some(model) = self.models.iter().find(|m| m.id == value)
            {
                self.draft["kind"] = json!(if model.kind == Kind::Video { "video" } else { "image" });
            }
            self.draft[key] = value;
        }
        self.error = None;
        self.normalize();
        cx.notify();
    }

    fn remove_asset(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.assets.len() || self.busy {
            return;
        }
        let links = |assets: &[Asset]| {
            assets.iter().map(|a| json!({"role":if a.kind=="image"{"ref"}else{&a.kind},"node":a.node,"index":a.index})).collect::<Vec<_>>()
        };
        let before = links(&self.assets);
        self.assets.remove(i);
        let mut parts = self.parts(cx);
        prompt::remap(&mut parts, &before, &links(&self.assets));
        self.set_parts(parts, window, cx);
        self.normalize();
        self.error = None;
        cx.notify();
    }

    pub(super) fn pick(&self, key: &'static str, label: String, choices: Vec<(String, Value)>, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let trigger = BoundsCell::default();
        let current = self.draft[key].clone();
        div()
            .id(SharedString::from(format!("marks-{key}")))
            .min_w_0()
            .flex_none()
            .h(px(32.))
            .rounded(px(9.))
            .px(px(8.))
            .max_w(px(if key == "model" { 155. } else { 110. }))
            .h_flex()
            .items_center()
            .gap(px(4.))
            .bg(p.surface_hover)
            .child(div().min_w_0().truncate().t_small().child(label))
            .child(trigger.track())
            .when(choices.len() > 1 || key == "asset" && !choices.is_empty(), |d| {
                d.cursor_pointer().child(icon("chevron-down", 12, p.secondary)).on_click(cx.listener(move |s, _, _, cx| {
                    if s.busy {
                        return;
                    }
                    let entries = choices
                        .iter()
                        .map(|(name, value)| {
                            let target = cx.weak_entity();
                            let v = value.clone();
                            menu::Entry::Item(
                                menu::Item::new(name.clone(), move |window, cx| {
                                    let _ = target.update(cx, |s, cx| s.select(key, v.clone(), window, cx));
                                })
                                .checked(*value == current),
                            )
                        })
                        .collect();
                    let view = cx.new(|_| menu::MenuView::new(entries, 234.).max_height(300.));
                    cx.subscribe(&view, |s, _, _, cx| {
                        s.menu = None;
                        cx.notify()
                    })
                    .detach();
                    s.menu = Some((trigger.get(), view));
                    cx.notify();
                }))
            })
    }

    fn settings(&self, cx: &Context<Self>) -> Stateful<Div> {
        let mut row = div().id("marks-settings").w_full().h(px(36.)).h_flex().gap(px(5.)).items_center().overflow_x_scroll().flex_none();
        let models =
            self.models.iter().filter(|m| matches!(m.kind, Kind::Video | Kind::Image)).map(|m| (m.name.clone(), json!(m.id))).collect();
        let Some(model) = self.current() else { return row };
        let d = &self.draft;
        let caps = model.capabilities_of(Some(params::mode(d, &self.inputs())));
        let resolution = d["resolution"].as_str().unwrap_or_default();
        let ratios = caps.ratios_by_resolution.get(resolution).unwrap_or(&caps.ratios);
        let options = |choices: &[String]| choices.iter().map(|s| (s.clone(), json!(s))).collect();
        row = row.child(self.pick("model", model.name.clone(), models, cx));
        if !ratios.is_empty() {
            row = row.child(self.pick("ratio", title(&d["ratio"]), options(ratios), cx))
        }
        if !resolution.is_empty() {
            row = row.child(self.pick("resolution", resolution.to_owned(), options(&caps.resolutions), cx))
        }
        let qualities = model.qualities_of(resolution, caps);
        if !qualities.is_empty() {
            let name = |q: &str| match q {
                "high" | "low" | "medium" | "max" | "xhigh" => t(&format!("composer.quality.{q}")),
                _ => q.to_owned(),
            };
            let list = qualities.iter().map(|q| (name(q), json!(q))).collect();
            row = row.child(self.pick("quality", name(d["quality"].as_str().unwrap_or_default()), list, cx));
        }
        row = row.child(self.pick("outputs", format!("{}×", d["outputs"]), (1..=4).map(|n| (format!("{n}×"), json!(n))).collect(), cx));
        if model.kind == Kind::Video {
            let secs = caps.duration_by_resolution.get(resolution).unwrap_or(&caps.durations);
            let list = secs.iter().map(|n| (format!("{n}s"), json!(n))).collect();
            row = row.child(self.pick("duration", format!("{}s", d["duration"]), list, cx));
            if caps.sound == "optional" {
                let on = d["sound"] == true;
                row = row.child(
                    tool("marks-sound", if on { "sound" } else { "sound-off" }, "common.sound", on, cx.theme())
                        .on_click(cx.listener(move |s, _, w, cx| s.select("sound", json!(!on), w, cx))),
                );
            }
        } else if caps.transparent {
            let on = d["transparent"] == true;
            let list = vec![(t("composer.background.opaque"), json!(false)), (t("composer.background.transparent"), json!(true))];
            row = row.child(self.pick("transparent", list[usize::from(on)].0.clone(), list, cx));
        }
        row
    }

    fn tags(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let mut row = div().id("marks-tags").h_flex().items_center().gap(px(6.)).h(px(32.)).w_full().overflow_x_scroll().flex_none();
        if self.items.is_empty() && self.assets.is_empty() {
            return row.child(div().t_caption().text_color(p.secondary).child(t("canvasMarks.hint")));
        }
        let tag = || {
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .rounded(px(8.))
                .pl(px(7.))
                .pr(px(4.))
                .py(px(4.))
                .bg(p.surface_hover)
                .t_small()
        };
        for item in &self.items {
            let (id, frame) = (item.id, item.frame);
            let mut label = format!("#{id}");
            if let (Some(v), Some(frame)) = (&self.video, frame) {
                label.push_str(&format!("  {}", video::time(v.seconds(frame))))
            }
            row = row.child(
                tag()
                    .child(div().id(("marks-jump", id as usize)).text_color(p.accent).cursor_pointer().child(label).on_click(cx.listener(
                        move |s, _, window, cx| {
                            s.focus.focus(window, cx);
                            if let Some(frame) = frame {
                                s.seek(frame, false, cx)
                            }
                        },
                    )))
                    .child(
                        div()
                            .id(("marks-delete", id as usize))
                            .cursor_pointer()
                            .child(icon("close", 14, p.secondary))
                            .on_click(cx.listener(move |s, _, window, cx| s.remove(id, window, cx))),
                    ),
            );
        }
        for (i, asset) in self.assets.iter().enumerate() {
            let name = self.choices.iter().find(|(_, a)| a == asset).map_or_else(|| t("canvas.history.changed"), |(name, _)| name.clone());
            row = row.child(
                tag().child(div().max_w(px(100.)).truncate().child(name)).child(
                    div()
                        .id(("marks-unlink", i))
                        .cursor_pointer()
                        .child(icon("close", 14, p.secondary))
                        .on_click(cx.listener(move |s, _, w, cx| s.remove_asset(i, w, cx))),
                ),
            );
        }
        row
    }
}

impl Render for Marks {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let current = self.cost(self.store.read(cx));
        self.quote = current.as_ref().ok().copied();
        let mut can_submit = self.ready && !self.busy && !self.enhancing && self.drag.is_none() && !self.prompt.read(cx).is_composing();
        let validation = self.order(Submit::Generate, cx).err();
        can_submit &= validation.is_none();
        let issue = validation.filter(|e| self.ready && *e != t("canvas.run.blocked.prompt"));
        let caption = if let Some(error) = self.error.clone().or_else(|| current.as_ref().err().cloned()).or(issue) {
            div().text_color(p.warning).child(error)
        } else if !self.ready {
            div().text_color(p.secondary).child(t("canvas.addTo.loading"))
        } else {
            let (_, total) = current.unwrap();
            div()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .text_color(p.secondary)
                .child(icon("credit-solid", 16, p.secondary))
                .child(t_with("common.erase.cost", &[("count", total.to_string())]))
        };
        let choices = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, (_, asset))| !self.assets.contains(asset) && (asset.kind == "image" || self.draft["kind"] == "video"))
            .map(|(i, (name, _))| (name.clone(), json!(i)))
            .collect();
        let menu = self.menu.as_ref().map(|(bounds, view)| {
            let target = cx.weak_entity();
            menu::show(window, cx, view, *bounds, Place::new(Side::Above, Align::Start, 4.).menu(), move |_, cx| {
                let _ = target.update(cx, |s, cx| {
                    s.menu = None;
                    cx.notify()
                });
            })
        });
        let mut panel = div().id("marks-panel").track_focus(&self.focus).w_full().v_flex().gap(px(7.)).pb(px(10.));
        if let Some(v) = &self.video {
            panel = panel.child(self.timeline(v, cx));
        }
        panel
            .child(self.tags(cx))
            .child(
                div().w_full().h(px(66.)).flex_none().rounded(px(12.)).bg(p.surface_hover).child(
                    Textarea::new(&self.prompt)
                        .disabled(self.busy)
                        .appearance(false)
                        .bordered(false)
                        .h(px(66.))
                        .on_token_click(cx.listener(|_, event: &InlineTokenClickEvent, _, cx| cx.emit(PromptToken(event.clone())))),
                ),
            )
            .child(self.settings(cx))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(38.))
                    .w_full()
                    .child(
                        tool("marks-undo", "undo", "canvas.tools.undo", false, p)
                            .when(self.undo.is_empty(), |d| d.opacity(0.4))
                            .on_click(cx.listener(|s, _, w, cx| s.undo(false, w, cx))),
                    )
                    .child(
                        tool("marks-redo", "redo", "canvas.tools.redo", false, p)
                            .when(self.redo.is_empty(), |d| d.opacity(0.4))
                            .on_click(cx.listener(|s, _, w, cx| s.undo(true, w, cx))),
                    )
                    .child(self.pick("asset", t("canvasMarks.reference"), choices, cx))
                    .child(caption.flex_1().min_w_0().t_caption())
                    .child(button::dark("marks-submit", t("composer.generate")).disabled(!can_submit).busy(self.busy).on_click(
                        cx.listener(|s, _, _, cx| {
                            if s.ready && !s.busy {
                                cx.emit(Submit::Generate)
                            }
                        }),
                    )),
            )
            .children(menu)
    }
}
