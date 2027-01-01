//! 选中标记后的操作条：填写修改要求，或拖动到新的位置。结果写入提示词

use super::*;
use crate::ui::wash::Wash as _;
use gpui_kit::component::input::Textarea;

const TOOLS: f32 = 251.;
const CARD: f32 = 340.;

pub(super) struct Change {
    input: Entity<TextareaState>,
    /// 参考素材在可选列表中的序号
    assets: Vec<usize>,
    trigger: BoundsCell,
}

/// 把带占位符的文案拆成文字与引用
fn sentence(text: &str, slots: &[(&str, Value)]) -> Vec<Value> {
    let mut parts = vec![];
    let mut rest = text;
    while let Some((at, slot, value)) =
        slots.iter().filter_map(|(slot, value)| rest.find(slot).map(|at| (at, *slot, value))).min_by_key(|(at, ..)| *at)
    {
        if at > 0 {
            parts.push(json!(rest[..at]));
        }
        parts.push(value.clone());
        rest = &rest[at + slot.len()..];
    }
    if !rest.is_empty() {
        parts.push(json!(rest));
    }
    parts
}

impl Marks {
    /// 收起标记的操作条
    pub(super) fn release(&mut self) {
        self.chosen = None;
        self.moving = false;
        self.change = None;
    }

    pub(super) fn changing(&self, window: &Window, cx: &App) -> bool {
        self.change.as_ref().is_some_and(|change| change.input.read(cx).focus_handle(cx).is_focused(window))
    }

    /// 在提示词末尾写入一句，末尾没有说明的同一标记并入这一句
    fn write(&mut self, ids: &[u32], sentence: Vec<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let mut parts = self.parts(cx);
        let items = parts.as_array_mut().unwrap();
        while items.last().is_some_and(|part| {
            part.as_str().is_some_and(|text| text.trim().is_empty()) || mark_id(part).is_some_and(|id| ids.contains(&id))
        }) {
            items.pop();
        }
        if !items.is_empty() {
            items.push(json!("\n"));
        }
        items.extend(sentence);
        self.set_parts(parts, window, cx);
        self.error = None;
        cx.notify();
    }

    /// 标记拖到新位置后，原位置与新位置各为一个标记
    pub(super) fn place(&mut self, from: u32, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        self.release();
        self.remember();
        self.last = mark.id;
        let mut next = self.items.clone();
        next.push(mark);
        self.apply(next, window, cx);
        let text =
            sentence(&t("desktop.canvas.photo.moveSentence"), &[("{from}", json!({"mark":from})), ("{to}", json!({"mark":mark.id}))]);
        self.write(&[from, mark.id], text, window, cx);
    }

    fn start_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("desktop.canvas.photo.changeHint")));
        cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        input.update(cx, |input, cx| input.focus(window, cx));
        self.moving = false;
        self.change = Some(Change { input, assets: vec![], trigger: BoundsCell::default() });
        cx.notify();
    }

    fn finish_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(id), Some(change)) = (self.chosen, self.change.take()) else { return };
        let text = change.input.read(cx).value().trim().to_owned();
        let mut line = vec![json!({"mark":id}), json!(" ")];
        for index in change.assets {
            let Some((name, asset)) = self.choices.get(index).cloned() else { continue };
            if !self.assets.contains(&asset) {
                self.assets.push(asset.clone());
            }
            let order = self.assets.iter().filter(|a| a.kind == asset.kind).position(|a| *a == asset).unwrap_or_default() + 1;
            let field = if asset.kind == "image" { "ref" } else { &asset.kind };
            line.push(json!({(field):order,"name":name}));
            line.push(json!(" "));
        }
        line.push(json!(format!("{text} ")));
        self.release();
        self.normalize();
        self.write(&[id], line, window, cx);
        self.focus.focus(window, cx);
    }

    /// 标记处的画面缩略图
    fn crop(&self, mark: &Mark, image: Option<&Arc<Image>>, p: Palette) -> Div {
        let r = mark.region;
        let side = 20.;
        let (w, h) = ((r.width * self.size.0).max(1.), (r.height * self.size.1).max(1.));
        let scale = side / w.min(h);
        let (iw, ih) = (self.size.0 * scale, self.size.1 * scale);
        let (x, y) = ((r.x + r.width / 2.) * iw - side / 2., (r.y + r.height / 2.) * ih - side / 2.);
        div().relative().size(px(side)).flex_none().rounded(px(4.)).overflow_hidden().bg(p.surface_hover).children(
            image.map(|image| img(image.clone()).absolute().left(px(-x)).top(px(-y)).w(px(iw)).h(px(ih)).object_fit(ObjectFit::Fill)),
        )
    }

    fn change_card(&self, mark: &Mark, change: &Change, p: Palette, cx: &Context<Self>) -> AnyElement {
        let image = self.image.as_ref();
        let text = change.input.read(cx).value();
        let blocked = text.trim().is_empty();
        let trigger = change.trigger.clone();
        let quiet = |id: &'static str, label: String| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(8.))
                .t_body()
                .cursor_pointer()
                .wash(p.surface_hover)
                .child(label)
        };
        let references = change.assets.iter().enumerate().filter_map(|(at, index)| {
            let (name, asset) = self.choices.get(*index)?;
            let cover = self.store.read(cx).image(&asset.path);
            Some(
                div()
                    .id(("mark-reference", at))
                    .group("mark-reference")
                    .relative()
                    .size(px(48.))
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .cursor_pointer()
                    .children(cover.map(|image| img(image).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover)))
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .bg(p.overlay_image)
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.)
                            .group_hover("mark-reference", |d| d.opacity(1.))
                            .child(icon("delete", 24, p.on_image)),
                    )
                    .tooltip(ui::tooltip::text(name.clone()))
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if let Some(change) = &mut s.change {
                            change.assets.remove(at);
                            cx.notify();
                        }
                    })),
            )
        });
        let references: Vec<_> = references.collect();
        let tall = !references.is_empty();
        bar::panel("mark-change", CARD, 12., p)
            .h(px(if tall { 204. } else { 140. }))
            .px(px(3.))
            .py(px(3.))
            .v_flex()
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(32.))
                    .gap(px(6.))
                    .pl(px(6.))
                    .child(self.crop(mark, image, p))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .t_body()
                            .child(t_with("desktop.canvas.photo.mark", &[("number", mark.id.to_string())])),
                    )
                    .child(quiet("mark-cancel", t("common.cancel")).on_click(cx.listener(|s, _, window, cx| {
                        s.change = None;
                        s.focus.focus(window, cx);
                        cx.notify();
                    }))),
            )
            .when(tall, |d| d.child(div().h_flex().gap(px(8.)).px(px(8.)).py(px(8.)).children(references)))
            .child(div().flex_1().min_h_0().child(Textarea::new(&change.input).appearance(false).bordered(false).h(px(64.))))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.))
                    .pb(px(4.))
                    .child(
                        bar::glyph("mark-picture", "picture", t("canvasMarks.reference"), false, !self.choices.is_empty(), p)
                            .child(change.trigger.track())
                            .on_click(cx.listener(move |s, _, _, cx| {
                                let entries = s
                                    .choices
                                    .iter()
                                    .enumerate()
                                    .filter(|(_, (_, asset))| asset.kind == "image" || s.draft["kind"] == "video")
                                    .map(|(index, (name, _))| {
                                        let on = s.change.as_ref().is_some_and(|change| change.assets.contains(&index));
                                        bar::choice(name.clone(), on, cx, move |s: &mut Self, _, _| {
                                            if let Some(change) = &mut s.change {
                                                if on { change.assets.retain(|i| *i != index) } else { change.assets.push(index) }
                                            }
                                        })
                                    })
                                    .collect();
                                s.open_menu(&trigger, entries, cx);
                            })),
                    )
                    .child(bar::confirm("mark-done", t("desktop.canvas.photo.done"), blocked, p).rounded(px(10.)).on_click(cx.listener(
                        move |s, _, window, cx| {
                            if !blocked {
                                s.finish_change(window, cx);
                            }
                        },
                    ))),
            )
            .into_any_element()
    }

    /// 选中标记的操作条，显示在标记下方，空间不足时在上方
    pub(super) fn tools(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.busy || self.drag.is_some() {
            return None;
        }
        let mark = self.visible().find(|m| Some(m.id) == self.chosen).copied()?;
        let p = cx.theme();
        let bounds = self.bounds.get().size;
        let (width, height) = (f32::from(bounds.width), f32::from(bounds.height));
        let r = mark.region;
        if self.moving {
            return Some(
                div()
                    .absolute()
                    .left(px((r.x + r.width) * width + 16.))
                    .top(px((r.y + r.height) * height - 12.))
                    .h(px(24.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .rounded_full()
                    .bg(p.surface)
                    .border_1()
                    .border_color(p.border)
                    .shadow(p.thumb())
                    .t_caption()
                    .text_color(p.primary)
                    .child(t("desktop.canvas.photo.moveHint"))
                    .into_any_element(),
            );
        }
        let (content, wide, tall) = match &self.change {
            Some(change) => (self.change_card(&mark, change, p, cx), CARD, if change.assets.is_empty() { 140. } else { 204. }),
            None => (
                bar::bar("mark-actions", p)
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(6.))
                            .pl(px(8.))
                            .pr(px(8.))
                            .child(self.crop(&mark, self.image.as_ref(), p))
                            .child(div().t_body().child(t_with("desktop.canvas.photo.mark", &[("number", mark.id.to_string())]))),
                    )
                    .child(bar::rule(p))
                    .child(
                        bar::press("mark-modify", "edit", t("desktop.canvas.photo.change"), true, p)
                            .on_click(cx.listener(|s, _, window, cx| s.start_change(window, cx))),
                    )
                    .child(bar::press("mark-move", "move-to", t("desktop.canvas.photo.move"), self.items.len() < 10, p).on_click(
                        cx.listener(|s, _, _, cx| {
                            s.moving = s.items.len() < 10;
                            cx.notify();
                        }),
                    ))
                    .into_any_element(),
                TOOLS,
                bar::BAR,
            ),
        };
        let origin = self.bounds.get().origin;
        let below = (r.y + r.height) * height + 12.;
        let limit = f32::from(window.viewport_size().height) - f32::from(origin.y) - self.height() - 24.;
        let top = if below + tall > limit { (r.y * height - 12. - tall).max(8. - f32::from(origin.y)) } else { below };
        let left = ((r.x + r.width / 2.) * width - wide / 2.).clamp(12. - f32::from(origin.x), (width - 12.).max(0.));
        let content = ui::motion::enter(SharedString::from(format!("mark-tools-{}-{wide}", mark.id)), 0, content);
        Some(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(wide))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(content)
                .into_any_element(),
        )
    }
}
