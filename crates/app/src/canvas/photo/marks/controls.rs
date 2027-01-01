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
        let enabled = !self.busy && (choices.len() > 1 || matches!(key, "asset" | "capture") && !choices.is_empty());
        let glyph = (key == "asset").then_some("picture");
        let button = bar::select(SharedString::from(format!("marks-{key}")), glyph, label, enabled, &trigger, p)
            .max_w(px(if key == "model" { 190. } else { 140. }));
        if !enabled {
            return button;
        }
        button.on_click(cx.listener(move |s, _, _, cx| {
            let entries = choices
                .iter()
                .map(|(name, value)| {
                    let v = value.clone();
                    bar::choice(name.clone(), *value == current, cx, move |s: &mut Self, window, cx| s.select(key, v.clone(), window, cx))
                })
                .collect();
            s.open_menu(&trigger, entries, cx);
        }))
    }

    pub(super) fn open_menu(&mut self, at: &BoundsCell, entries: Vec<menu::Entry>, cx: &mut Context<Self>) {
        let view = cx.new(|_| menu::MenuView::new(entries, 234.).max_height(300.));
        cx.subscribe(&view, |s, _, _, cx| {
            s.menu = None;
            cx.notify()
        })
        .detach();
        self.menu = Some((at.get(), view));
        cx.notify();
    }

    fn settings(&self, cx: &Context<Self>) -> Stateful<Div> {
        let mut row = div().id("marks-settings").flex_1().min_w_0().h(px(32.)).h_flex().gap(px(4.)).items_center().overflow_x_scroll();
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
                    bar::glyph("marks-sound", if on { "sound" } else { "sound-off" }, t("common.sound"), on, !self.busy, cx.theme())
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
        let mut row = div().id("marks-tags").h_flex().items_center().gap(px(6.)).h(px(32.)).flex_1().min_w_0().overflow_x_scroll();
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
                .bg(p.background)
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

impl Marks {
    /// 图片上方的条：取消、标记方式与撤销
    pub(in crate::canvas::photo) fn top(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = cx.theme();
        let mut row = bar::bar("marks-tools", p)
            .child(
                bar::press("close-photo", "close", t("common.cancel"), !self.busy, p)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(bar::Leave))),
            )
            .child(bar::rule(p));
        for (pick, glyph, label) in [
            (Pick::Point, "pin", "desktop.canvas.photo.markPoint"),
            (Pick::Rect, "marquee", "desktop.canvas.photo.markRect"),
            (Pick::Brush, "pencil", "desktop.canvas.photo.markBrush"),
        ] {
            row = row.child(bar::glyph(label, glyph, t(label), self.pick == pick, !self.busy, p).on_click(cx.listener(
                move |s, _, window, cx| {
                    s.pick = pick;
                    s.focus.focus(window, cx);
                    cx.notify();
                },
            )));
        }
        let undo = !self.busy && !self.undo.is_empty();
        Some(
            row.child(bar::rule(p))
                .child(
                    bar::glyph("marks-undo", "undo", t("canvas.tools.undo"), false, undo, p)
                        .on_click(cx.listener(|s, _, w, cx| s.undo(false, w, cx))),
                )
                .into_any_element(),
        )
    }

    /// 图片下方的面板：标记与参考、修改要求、生成参数
    pub(in crate::canvas::photo) fn bottom(&mut self, enhance: Option<Div>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let current = self.cost(self.store.read(cx));
        self.quote = current.as_ref().ok().copied();
        let waiting = !self.ready || self.busy || self.enhancing || self.drag.is_some() || self.prompt.read(cx).is_composing();
        let validation = self.order(Submit::Generate, cx).err();
        let issue = self.error.clone().or_else(|| current.as_ref().err().cloned());
        let shown = issue.clone().or_else(|| validation.clone().filter(|e| self.ready && *e != t("canvas.run.blocked.prompt")));
        let reason = issue.or(validation);
        let credits = current.ok().map(|(_, total)| total);
        let choices = self
            .choices
            .iter()
            .enumerate()
            .filter(|(_, (_, asset))| !self.assets.contains(asset) && (asset.kind == "image" || self.draft["kind"] == "video"))
            .map(|(i, (name, _))| (name.clone(), json!(i)))
            .collect();
        let menu = self.menu.as_ref().map(|(bounds, view)| {
            let target = cx.weak_entity();
            menu::show(window, cx, view, *bounds, Place::new(Side::Above, Align::Start, 8.).menu(), move |_, cx| {
                let _ = target.update(cx, |s, cx| {
                    s.menu = None;
                    cx.notify()
                });
            })
        });
        let submit = bar::spend("marks-submit", 32., credits, t("composer.generate"), waiting || reason.is_some(), p).on_click(
            cx.listener(move |s, _, _, cx| match &reason {
                _ if !s.ready || s.busy || s.enhancing => {}
                Some(reason) => toast::show(cx, reason.clone(), false),
                None => cx.emit(Submit::Generate),
            }),
        );
        bar::panel("marks-panel", 660., 16., p)
            .track_focus(&self.focus)
            .p(px(11.))
            .v_flex()
            .gap(px(8.))
            .children(self.video.as_ref().map(|v| self.timeline(v, cx)))
            .child(
                div()
                    .h_flex()
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .child(self.pick("asset", t("canvasMarks.reference"), choices, cx))
                    .child(self.tags(cx))
                    .children(shown.map(|e| div().max_w(px(260.)).truncate().t_caption().text_color(p.warning).child(e))),
            )
            .child(
                div().w_full().h(px(72.)).flex_none().rounded(px(8.)).bg(p.background).child(
                    Textarea::new(&self.prompt)
                        .disabled(self.busy)
                        .appearance(false)
                        .bordered(false)
                        .h(px(72.))
                        .on_token_click(cx.listener(|_, event: &InlineTokenClickEvent, _, cx| cx.emit(PromptToken(event.clone())))),
                ),
            )
            .child(div().h_flex().w_full().items_center().gap(px(8.)).child(self.settings(cx)).children(enhance).child(submit))
            .children(menu)
            .into_any_element()
    }
}
