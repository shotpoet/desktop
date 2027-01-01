//! 节点画面、状态与选框。选框在画面外绘制，不参与布局和命中

use super::*;
use crate::stages::storyboard::kit::{blob, progress_ring};
use crate::ui::popup::BoundsCell;

fn selection_frame(radius: f32, factor: f32, p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let gap = px((5. * factor).max(1.));
            let bounds = bounds.dilate(gap);
            let radius = px(radius) + gap;
            let arm = radius + px(14. * factor);
            let border = outline(bounds, p.accent, BorderStyle::Solid).corner_radii(radius).border_widths(px((2.5 * factor).max(1.5)));
            if bounds.size.width.min(bounds.size.height) < arm * 2.5 {
                window.paint_quad(border);
                return;
            }
            for x in [bounds.left(), bounds.right() - arm] {
                for y in [bounds.top(), bounds.bottom() - arm] {
                    let clip = Bounds::new(point(x, y), size(arm, arm));
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| window.paint_quad(border.clone()));
                }
            }
        },
    )
    .absolute()
    .inset_0()
}

fn cover(glyph: &str, label: &str, (w, h): XY, color: Rgba) -> Div {
    let side = (w.min(h) * 0.48).clamp(2., 36.);
    div()
        .size_full()
        .v_flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(4.))
        .t_caption()
        .text_color(color)
        .child(icon(glyph, side as u32, color))
        .when(w >= 80. && h >= 76., |d| d.child(div().max_w_full().truncate().child(t(label))))
}

/// 生成中的画面：两团光斑缓慢漂移，中央的进度环持续转动，下方为当前阶段
fn generating(id: &str, label: &str, (w, h): XY, radius: Pixels, p: Palette) -> AnyElement {
    let side = (w.min(h) * 0.48).clamp(2., 36.);
    let glow = px(w.min(h) * 0.3);
    let name = |part: &str| SharedString::from(format!("generating-{part}-{id}"));
    div()
        .relative()
        .size_full()
        .rounded(radius)
        .bg(p.surface_hover)
        .when(w.min(h) >= 76., |d| {
            d.child(blob(name("accent"), p.accent, glow, Some(px(w * 0.12)), Some(px(h * 0.12)), 0.)).child(blob(
                name("warning"),
                p.warning,
                glow,
                Some(px(w * 0.58)),
                Some(px(h * 0.6)),
                0.5,
            ))
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .v_flex()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(4.))
                .t_caption()
                .text_color(p.accent)
                .child(progress_ring(name("ring"), side, p.accent))
                .when(w >= 80. && h >= 76., |d| d.child(div().max_w_full().truncate().child(t(label)))),
        )
        .into_any_element()
}

impl Canvas {
    pub(in crate::canvas) fn card_radius(&self, (w, h): XY) -> f32 {
        (16. * self.scale).clamp(3., 24.).min(w.min(h) * 0.5)
    }

    fn draft_status(&self, node: &Value) -> Option<String> {
        if let Some(status) = self.member_status(key(node)) {
            return Some(status);
        }
        if node["bypass"] == true {
            return Some(t("canvas.node.bypassed"));
        }
        let waiting = self.edge_inputs(node).iter().any(|input| {
            self.input_source(input).is_some_and(|(source, result)| {
                source["kind"] == "draft" || matches!(result["status"].as_str(), Some("pending" | "running" | "queued"))
            })
        });
        waiting.then(|| t("canvas.node.waiting"))
    }

    fn draft_face(&self, node: &Value, text: String, (w, h): XY, p: Palette) -> AnyElement {
        let status = self.draft_status(node);
        let compact = h < 200. * self.scale;
        let short = text.chars().map(|c| if c > '\u{2e7f}' { 2 } else { 1 }).take(73).sum::<usize>() <= 72;
        let (font, line, pad) = if compact {
            (18., 26., 20.)
        } else if short {
            (34., 48., 32.)
        } else {
            (24., 36., 32.)
        };
        let pad = (pad * self.scale).min(w * 0.16).min(h * 0.16);
        let font = (font * self.scale).max(5.);
        let line = (line * self.scale).max(7.);
        let note_line = (26. * self.scale).max(10.);
        let gap = (if compact { 8. } else { 16. }) * self.scale;
        let note = status.filter(|_| w >= 68. && h >= 2. * pad + line + gap + note_line);
        let rows = if compact { 1 } else { 2 };
        let footer = if note.is_some() { gap + note_line * rows as f32 } else { 0. };
        let lines = ((h - 2. * pad - footer) / line).floor().clamp(1., 6.) as usize;
        let skipped = node["bypass"] == true;
        let mut face = div().size_full().v_flex().justify_center().gap(px(gap)).p(px(pad)).text_color(p.tertiary);
        if text.is_empty() || w < 2. * pad + font || h < 2. * pad + line {
            let side = (48. * self.scale).min(w.min(h) * 0.45).max(2.) as u32;
            face = face.items_center().child(icon(node_icon(node), side, p.tertiary));
        } else {
            face = face.child(
                div().flex_1().min_h_0().flex().items_center().overflow_hidden().child(
                    div()
                        .w_full()
                        .font_family("Times New Roman")
                        .text_size(px(font))
                        .line_height(px(line))
                        .text_color(if skipped { p.disabled } else { p.secondary })
                        .when(skipped, |d| d.line_through())
                        .line_clamp(lines)
                        .text_ellipsis()
                        .child(text),
                ),
            );
        }
        face.when_some(note, |d, note| {
            d.child(
                div()
                    .flex_none()
                    .max_w_full()
                    .text_size(px((18. * self.scale).max(8.)))
                    .line_height(px(note_line))
                    .line_clamp(rows)
                    .text_ellipsis()
                    .child(note),
            )
        })
        .into_any_element()
    }

    pub(in crate::canvas) fn media_face(&self, node: &Value, size: XY, p: Palette, cx: &App) -> AnyElement {
        let out = output(node);
        let radius = px(self.card_radius(size));
        let known_size = num(&out["aspect"]) > 0. || (num(&out["width"]) > 0. && num(&out["height"]) > 0.);
        let fit = if node["cut"].is_object() || known_size { ObjectFit::Cover } else { ObjectFit::Contain };
        if node["scene"].is_object()
            && let Some(image) = self.director_thumbnail(node)
        {
            return img(image).object_fit(ObjectFit::Contain).size_full().rounded(radius).into_any_element();
        }
        if let Some(image) = preview(node).and_then(|path| self.store.read(cx).image(path)) {
            return img(image).object_fit(fit).size_full().rounded(radius).into_any_element();
        }
        if let Some(image) = self.imports.preview(key(node)).or_else(|| self.video_posters.get(node).map(|poster| poster.image.clone())) {
            return img(image).object_fit(fit).size_full().rounded(radius).into_any_element();
        }
        if matches!(out["status"].as_str(), Some("pending" | "running" | "queued")) && !cx.reduce_motion() {
            return generating(key(node), self.generation_stage(node, out), size, radius, p);
        }
        if node["cut"].is_object() {
            return div().size_full().bg(p.surface_hover).into_any_element();
        }
        let (glyph, label, color) = match out["status"].as_str() {
            Some("failed") if out["error"] == "Cancelled by the user" => ("close", "errors.agent.assetCancelled", p.tertiary),
            Some("failed") => ("retry", "canvas.list.status.failed", p.warning),
            Some("pending" | "running" | "queued") => ("progress-ring", self.generation_stage(node, out), p.accent),
            _ if node["scene"].is_object() => (node_icon(node), "canvas.director.label", p.tertiary),
            _ if media(node) == "audio" => (node_icon(node), "common.audio", p.tertiary),
            _ if media(node) == "video" => (node_icon(node), "common.video", p.tertiary),
            _ if preview(node).is_some() => (node_icon(node), "common.image", p.tertiary),
            _ => (node_icon(node), "canvas.results.unavailable", p.tertiary),
        };
        cover(glyph, label, size, color).into_any_element()
    }

    /// 图片与视频节点右上角的替换和版本历史，悬停或选中时显示
    fn corner_tools(&self, node: &Value, (w, h): XY, selected: bool, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if !matches!(media(node), "image" | "video")
            || !matches!(node["kind"].as_str(), Some("generation" | "asset"))
            || w < 150.
            || h < 54.
            || self.drag.is_some()
            || self.hand
            || self.space
            || self.commenting()
        {
            return None;
        }
        let replace = self.can_import(cx) && self.can_replace(node);
        let history = self.owner() && array(&node["versions"]).len() > 1;
        if !replace && !history {
            return None;
        }
        let id = key(node).to_owned();
        let button = |name: &'static str, glyph: &'static str, label: &'static str| {
            div()
                .id(name)
                .relative()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .cursor_pointer()
                .hover(|d| d.bg(p.on_image.opacity(0.14)))
                .child(icon(glyph, 16, p.on_image))
                .tooltip(ui::tooltip::text(t(label)))
        };
        let row = div()
            .id("node-corner")
            .absolute()
            .top(px(7.))
            .right(px(7.))
            .h_flex()
            .rounded(px(9.))
            .bg(p.overlay_image)
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(!selected, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.)))
            .when(replace, |d| {
                let id = id.clone();
                d.child(button("node-replace", "replace", "canvas.node.replace").on_click(cx.listener(
                    move |this, event: &ClickEvent, window, cx| {
                        this.select(vec![id.clone()], cx);
                        let at = this.local(event.position());
                        this.start_replace(window, cx);
                        if this.panel == Some(Panel::Replace) {
                            this.anchor = Some(at);
                        }
                    },
                )))
            })
            .when(history, |d| {
                let anchor = BoundsCell::default();
                d.child(
                    button("node-history", "history", "canvas.history.title")
                        .child(anchor.track())
                        .on_click(cx.listener(move |this, _, _, cx| this.show_node_history(&id, anchor.clone(), cx))),
                )
            });
        Some(row.into_any_element())
    }

    pub(super) fn card(
        &self,
        node: &Value,
        groups: &[&Value],
        target: Option<bool>,
        moving: bool,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let id = key(node);
        let r = *self.boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let (w, h) = (r.w * self.scale, r.h * self.scale);
        if x + w < -36. || y + h < -36. || x > self.size.0 + 36. || y > self.size.1 + 36. {
            return None;
        }
        let selected = self.selected.iter().any(|s| s == id);
        let marked = matches!(self.drag, Some(Drag::Select { start, end: Some(end), .. })
            if Rect::between(start, end).overlaps(Rect {x, y, w, h}) && node["upload"]["output"]["pending"] != true);
        let draft = node["kind"] == "draft";
        let ports = self.card_ports(node);
        let radius = self.card_radius((w, h));
        let cursor = (!self.hand && !self.space && !self.commenting() && self.drag.is_none())
            .then(|| if self.movable(id) { CursorStyle::OpenHand } else { CursorStyle::PointingHand });
        let content = if draft {
            let text = panels::prompt_text(self.card_draft(node));
            if w <= 52.
                && w.min(h) >= 12.
                && self.scale < 0.15
                && !ports
                && !selected
                && !marked
                && !moving
                && target.is_none()
                && node["bypass"] != true
                && !text.is_empty()
            {
                return Some(preview::draft(Rect { x, y, w, h }, text, radius, cursor, p));
            }
            self.draft_face(node, text, (w, h), p)
        } else if matches!(media(node), "text" | "script") {
            self.text_face(node, h, selected, p, cx)
        } else {
            self.media_face(node, (w, h), p, cx)
        };
        let body = div()
            .relative()
            .size_full()
            .rounded(px(radius))
            .overflow_hidden()
            .when(draft, |d| d.bg(p.background).border(px(1.5)).border_dashed().border_color(p.border_strong))
            .when(!draft, |d| d.bg(p.surface).shadow(if moving { p.popover() } else { p.tile() }))
            .when(!draft && !selected && cursor.is_some(), |d| d.group_hover("canvas-card", |style| style.shadow(p.popover())))
            .child(content)
            .children(self.node_playback(node, (w, h), selected, p, cx))
            .children(self.result_pager(node, (w, h), p, cx))
            .children(self.stale_badge(node, (w, h), selected, p, cx))
            .children(self.corner_tools(node, (w, h), selected, p, cx));
        let mut card = div()
            .id(SharedString::from(format!("node-{id}")))
            .group("canvas-card")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .when_some(cursor, |d, cursor| d.cursor(cursor))
            .child(body);
        if let Some(valid) = target {
            let outline = div().absolute().inset(px(-2.)).rounded(px(radius + 2.)).border_2();
            card = card.child(if valid { outline.border_color(p.accent) } else { outline.border_dashed().border_color(p.warning) });
        } else if (selected || marked) && !self.renaming_node(node) {
            card = card.child(selection_frame(radius, self.node_ui_scale(), p));
        }
        let head = self.header_height(node, r);
        if head > 0. {
            card = card.child(self.node_header(node, groups, w, head, p, cx));
        }
        if ports && target != Some(false) {
            card = card.children(self.draw_ports(node, w, h, selected, target.is_some(), p));
        }
        card = card.children(self.resize_handle(node, selected, p, cx));
        Some(card.into_any_element())
    }
}
