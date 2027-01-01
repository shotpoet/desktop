//! 画布与节点面板共用结果选择器。屏幕序号跳过已删除项，连线保留原始下标

mod change;

use super::*;
use crate::ui::popup::{self, Align, BoundsCell, Place, Side};
use crate::ui::wash::Wash as _;
pub(super) use change::Choice;

#[derive(Clone, PartialEq)]
struct Entry {
    index: usize,
    id: String,
    path: String,
    ready: bool,
}

#[derive(Clone, PartialEq)]
pub(super) struct Source {
    key: String,
    generation: String,
    chosen: usize,
    shown: Vec<Entry>,
}

fn outputs(node: &Value) -> &[Value] {
    array(&node["generation"]["outputs"])
}

impl Source {
    fn new(node: &Value) -> Option<Self> {
        Self::for_input(node).filter(|source| source.shown.len() > 1)
    }

    pub(super) fn for_input(node: &Value) -> Option<Self> {
        if node["kind"] != "generation" || outputs(node).len() < 2 {
            return None;
        }
        let shown: Vec<_> = outputs(node)
            .iter()
            .enumerate()
            .filter(|(_, out)| out["deletedAt"].is_null())
            .map(|(index, out)| {
                let id = out["id"].as_str().unwrap_or_default().to_owned();
                let path = out["file"].as_str().or_else(|| out[media(node)].as_str()).unwrap_or_default().to_owned();
                Entry { index, ready: layout::output_ready(out), id, path }
            })
            .collect();
        (!shown.is_empty()).then(|| Self {
            key: key(node).into(),
            generation: key(&node["generation"]).into(),
            chosen: node["chosen"].as_u64().unwrap_or(0) as usize,
            shown,
        })
    }

    fn matches(&self, node: &Value, chosen: usize) -> bool {
        Self::new(node).is_some_and(|current| {
            current.key == self.key && current.generation == self.generation && chosen == current.chosen && current.shown == self.shown
        })
    }

    fn ready(&self, index: usize) -> bool {
        self.shown.iter().any(|entry| entry.index == index && entry.ready)
    }

    fn position(&self) -> usize {
        self.shown
            .iter()
            .position(|entry| entry.index == self.chosen && entry.ready)
            .or_else(|| self.shown.iter().position(|entry| entry.ready))
            .unwrap_or_default()
    }

    fn label(&self, node: &Value, number: usize) -> String {
        let index = self.shown[number].index;
        if array(&node["generation"]["videoEdit"]["segments"]).is_empty() {
            t_with("canvas.results.use", &[("number", (number + 1).to_string())])
        } else if index == 0 {
            t("canvas.results.joined")
        } else {
            t_with("canvas.results.part", &[("number", index.to_string())])
        }
    }

    pub(super) fn input_label(node: &Value, input: &Value) -> Option<String> {
        let source = Self::for_input(node)?;
        let number = source.shown.iter().position(|entry| input["index"] == entry.index)?;
        Some(source.label(node, number))
    }

    pub(super) fn input_choices(&self, node: &Value, links: &[Value], slot: usize) -> Vec<(String, Value)> {
        self.shown
            .iter()
            .enumerate()
            .filter(|(_, entry)| {
                entry.ready
                    && !links.iter().enumerate().any(|(i, link)| i != slot && link["node"] == self.key && link["index"] == entry.index)
            })
            .map(|(number, entry)| (self.label(node, number), json!(entry.index)))
            .collect()
    }
}

fn thumbnail<'a>(output: &'a Value, kind: &str) -> Option<&'a str> {
    output["image"].as_str().or_else(|| (kind == "image").then(|| output["file"].as_str()).flatten()).filter(|s| s.starts_with("/api/"))
}

pub(super) struct Picker {
    source: Rc<Source>,
    target: Bounds<Pixels>,
}

impl Canvas {
    fn open_results(&mut self, source: Rc<Source>, target: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.busy || self.in_run(&source.key) || self.closing {
            return;
        }
        let Some(node) = self.node(&source.key).filter(|n| source.matches(n, source.chosen)) else {
            return toast::error(cx, t("canvas.history.changed"));
        };
        let paths = source
            .shown
            .iter()
            .filter(|entry| entry.ready)
            .filter_map(|entry| thumbnail(&outputs(node)[entry.index], media(node)))
            .map(str::to_owned)
            .collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
        self.panel = None;
        self.stop_following(cx);
        self.focus.focus(window, cx);
        self.results = Some(Picker { source, target });
        cx.notify();
    }

    fn dismiss_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.results = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    pub(super) fn result_row(&self, node: &Value, locked: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let source = Rc::new(Source::new(node)?);
        let p = cx.theme();
        let bounds = BoundsCell::default();
        let label = source.label(node, source.position());
        Some(
            div()
                .w_full()
                .h_flex()
                .gap(px(8.))
                .items_center()
                .flex_none()
                .t_small()
                .child(div().flex_1().truncate().text_color(p.secondary).child(t("canvas.results.title")))
                .child(
                    div()
                        .id("result-chooser")
                        .relative()
                        .child(bounds.track())
                        .w(px(158.))
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(9.))
                        .when(!self.read_only && !locked && !self.busy, |el| el.wash(p.surface_hover))
                        .bg(p.background)
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .child(div().flex_1().truncate().child(label))
                        .when(!self.read_only && !locked && !self.busy, |el| {
                            el.child(icon("chevron-down", 14, p.secondary)).cursor_pointer().on_click(
                                cx.listener(move |this, _, window, cx| this.open_results(source.clone(), bounds.get(), window, cx)),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    pub(super) fn result_pager(&self, node: &Value, size: XY, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if self.read_only || size.0 < 106. || size.1 < 54. || self.hand || self.space || self.commenting() {
            return None;
        }
        let source = Rc::new(Source::new(node)?);
        let current = source.position();
        let previous = source.shown[..current].iter().rev().find(|e| e.ready);
        let next = source.shown[current + 1..].iter().find(|e| e.ready);
        let enabled = !self.busy && !self.in_run(&source.key);
        let arrow = |left: bool, target: Option<&Entry>| {
            let (glyph, tip) = if left { ("chevron-left", "canvas.results.previous") } else { ("chevron-right", "canvas.results.next") };
            let source = source.clone();
            div()
                .id(tip)
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .when(enabled && target.is_some(), |el| el.wash(p.on_image.opacity(0.14)))
                .child(icon(glyph, 16, p.on_image))
                .tooltip(ui::tooltip::text(t(tip)))
                .when(!enabled || target.is_none(), |d| d.opacity(0.38))
                .when_some(target.filter(|_| enabled), |d, target| {
                    let index = target.index;
                    d.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| this.choose_result(&source, index, window, cx)))
                })
        };
        let bounds = BoundsCell::default();
        let source_for_grid = source.clone();
        Some(
            div()
                .absolute()
                .top(px(7.))
                .left(px(7.))
                .h(px(28.))
                .h_flex()
                .items_center()
                .rounded(px(9.))
                .bg(p.overlay_image)
                .text_color(p.on_image)
                .occlude()
                .cursor_default()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(arrow(true, previous))
                .child(
                    div()
                        .id("result-count")
                        .relative()
                        .child(bounds.track())
                        .px(px(3.))
                        .h_full()
                        .h_flex()
                        .items_center()
                        .t_caption_strong()
                        .child(format!("{} / {}", current + 1, source.shown.len()))
                        .tooltip(ui::tooltip::text(t("canvas.results.title")))
                        .when(enabled, |d| {
                            d.cursor_pointer().on_click(
                                cx.listener(move |this, _, window, cx| {
                                    this.open_results(source_for_grid.clone(), bounds.get(), window, cx)
                                }),
                            )
                        }),
                )
                .child(arrow(false, next))
                .into_any_element(),
        )
    }

    fn result_tile(&self, node: &Value, source: Rc<Source>, number: usize, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let entry = &source.shown[number];
        let index = entry.index;
        let out = &outputs(node)[index];
        let kind = media(node);
        let title = source.label(node, number);
        let current = number == source.position();
        let mut tile = div()
            .id(("output", index))
            .relative()
            .w(px(148.))
            .h(px(128.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.surface_hover)
            .rounded(px(12.))
            .overflow_hidden()
            .border_2()
            .border_color(if current { p.accent } else { p.surface_hover })
            .text_color(p.secondary)
            .t_caption()
            .tooltip(ui::tooltip::text(title.clone()));
        if !entry.ready {
            tile = tile.child(t(if out["error"].is_string() || out["status"] == "failed" {
                "canvas.list.status.failed"
            } else if out["status"] == "succeeded" && out["pending"] != true {
                "canvas.results.unavailable"
            } else {
                "canvas.list.status.running"
            }));
        } else if let Some(image) = thumbnail(out, kind).and_then(|path| self.store.read(cx).image(path)) {
            tile = tile.child(img(image).size_full().object_fit(ObjectFit::Contain));
        } else {
            let glyph = match kind {
                "audio" => "music",
                "video" => "type-video",
                _ => "type-image",
            };
            tile = tile.child(
                div()
                    .v_flex()
                    .gap(px(4.))
                    .items_center()
                    .px(px(8.))
                    .w_full()
                    .child(icon(glyph, 24, p.tertiary))
                    .child(div().truncate().child(out["name"].as_str().unwrap_or_default().to_owned())),
            );
        }
        let badge = if array(&node["generation"]["videoEdit"]["segments"]).is_empty() { (number + 1).to_string() } else { title };
        tile.child(
            div()
                .absolute()
                .top(px(5.))
                .left(px(5.))
                .bg(p.overlay_image)
                .text_color(p.on_image)
                .rounded(px(7.))
                .h_flex()
                .items_center()
                .h(px(22.))
                .px(px(7.))
                .gap(px(4.))
                .when(current, |d| d.child(icon("check", 13, p.on_image)))
                .child(badge),
        )
        .when(entry.ready && !self.busy, |d| {
            d.cursor_pointer()
                .hover(|s| s.border_color(p.accent))
                .on_click(cx.listener(move |this, _, window, cx| this.choose_result(&source, index, window, cx)))
        })
        .into_any_element()
    }

    pub(super) fn results_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.results.as_ref()?;
        let source = &picker.source;
        let Some(node) = self.node(&source.key).filter(|n| !self.read_only && !self.in_run(key(n)) && source.matches(n, source.chosen))
        else {
            self.dismiss_results(window, cx);
            if !self.read_only {
                toast::error(cx, t("canvas.history.changed"));
            }
            return None;
        };
        let p = cx.theme();
        let target = picker.target;
        let rows = (0..source.shown.len()).step_by(2).map(|i| {
            div()
                .h_flex()
                .gap(px(8.))
                .flex_none()
                .children((i..(i + 2).min(source.shown.len())).map(|j| self.result_tile(node, source.clone(), j, cx)))
        });
        let contents = div()
            .id("result-grid")
            .v_flex()
            .gap(px(8.))
            .p(px(8.))
            .bg(p.surface)
            .w(px(320.))
            .max_h(px(420.).min(window.viewport_size().height - px(32.)))
            .rounded(px(16.))
            .shadow(p.popover())
            .overflow_y_scroll()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(rows);
        let this = cx.weak_entity();
        Some(popup::popup(window, cx, target, Place::new(Side::Below, Align::Start, 8.), contents, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.dismiss_results(window, cx));
        }))
    }
}
