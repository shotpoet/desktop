//! 节点的卡面：底板、描边、画面与悬停工具

use super::*;
use crate::ui::popup::BoundsCell;
use crate::ui::wash::Wash as _;

/// 卡面圆角与媒体内缩在小尺寸下按短边收敛
const RADIUS: f32 = 16.;
const INSET: f32 = 4.;

impl Canvas {
    pub(in crate::canvas) fn card_radius(&self, (w, h): XY) -> f32 {
        RADIUS.min(w.min(h) * 0.16).max(1.)
    }

    /// 画框内的图片与视频不留白，返回它的圆角
    pub(in crate::canvas) fn framed_radius(&self, node: &Value) -> Option<f32> {
        if !matches!(media(node), "image" | "video") {
            return None;
        }
        if self.grid_slot(node).is_some() {
            return Some(12.);
        }
        node["frame"].as_str().is_some_and(|id| self.frame_boxes.contains_key(id)).then_some(8.)
    }

    pub(in crate::canvas) fn node_radius(&self, node: &Value, size: XY) -> f32 {
        let radius = self.card_radius(size);
        self.framed_radius(node).map_or(radius, |framed| framed.min(radius))
    }

    /// 媒体四周的留白，按卡片的屏幕尺寸计算
    pub(in crate::canvas) fn media_inset(&self, node: &Value, (w, h): XY) -> f32 {
        if self.framed_radius(node).is_some() { 0. } else { INSET.min(w.min(h) * 0.04) }
    }

    /// 媒体区域的尺寸，不含四周留白
    pub(in crate::canvas) fn media_size(&self, node: &Value, size: XY) -> XY {
        let inset = self.media_inset(node, size) * 2.;
        ((size.0 - inset).max(1.), (size.1 - inset).max(1.))
    }

    pub(in crate::canvas) fn media_radius(&self, node: &Value, size: XY) -> f32 {
        if self.framed_radius(node).is_some() { self.node_radius(node, size) } else { self.card_radius(size) * 0.75 }
    }

    /// 结果尚未就绪或已失败
    fn awaiting(&self, node: &Value) -> bool {
        let out = output(node);
        matches!(out["status"].as_str(), Some("pending" | "running" | "queued" | "failed"))
            && preview(node).is_none_or(|path| path.is_empty())
            && self.video_posters.get(node).is_none()
            && self.imports.preview(key(node)).is_none()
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

    pub(in crate::canvas) fn media_face(&self, node: &Value, size: XY, p: Palette, cx: &App) -> AnyElement {
        let out = output(node);
        let radius = px(self.media_radius(node, size));
        let known_size = num(&out["aspect"]) > 0. || (num(&out["width"]) > 0. && num(&out["height"]) > 0.);
        let fit = if node["cut"].is_object() || known_size { ObjectFit::Cover } else { ObjectFit::Contain };
        if node["scene"].is_object()
            && let Some(image) = self.director_thumbnail(node)
        {
            return img(image)
                .object_fit(ObjectFit::Contain)
                .w(px(size.0))
                .h(px(size.1))
                .aspect_ratio(size.0 / size.1)
                .rounded(radius)
                .into_any_element();
        }
        if let Some(image) = preview(node).and_then(|path| self.store.read(cx).image(path)) {
            return img(image).object_fit(fit).w(px(size.0)).h(px(size.1)).aspect_ratio(size.0 / size.1).rounded(radius).into_any_element();
        }
        if let Some(image) = self.imports.preview(key(node)).or_else(|| self.video_posters.get(node).map(|poster| poster.image.clone())) {
            return img(image).object_fit(fit).w(px(size.0)).h(px(size.1)).aspect_ratio(size.0 / size.1).rounded(radius).into_any_element();
        }
        if node["cut"].is_object() {
            return div().size_full().rounded(radius).bg(p.surface_hover).into_any_element();
        }
        if matches!(out["status"].as_str(), Some("pending" | "running" | "queued" | "failed")) {
            return self.pending_face(node, size, p, cx);
        }
        let label = match media(node) {
            _ if node["scene"].is_object() => "canvas.director.label",
            "audio" => "common.audio",
            "video" => "common.video",
            _ if preview(node).is_some() => "common.image",
            _ => "canvas.results.unavailable",
        };
        let (w, h) = size;
        let side = (w.min(h) * 0.48).clamp(2., 36.);
        div()
            .size_full()
            .v_flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .px(px(4.))
            .t_caption()
            .text_color(p.tertiary)
            .child(icon(node_icon(node), side as u32, p.tertiary))
            .when(w >= 80. && h >= 76., |d| d.child(div().max_w_full().truncate().child(t(label))))
            .into_any_element()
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
                .wash(p.on_image.opacity(0.14))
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
        let whole = self.frame_picked();
        let selected = !whole && self.selected.iter().any(|s| s == id);
        let marked = matches!(self.drag, Some(Drag::Select { start, end: Some(end), .. })
            if Rect::between(start, end).overlaps(Rect {x, y, w, h}) && node["upload"]["output"]["pending"] != true);
        let draft = node["kind"] == "draft";
        let ports = self.card_ports(node);
        let radius = self.node_radius(node, (w, h));
        let cursor = (!self.hand && !self.space && !self.commenting() && self.drag.is_none())
            .then(|| if self.movable(id) { CursorStyle::OpenHand } else { CursorStyle::PointingHand });
        let size = (w, h);
        let inset = self.media_inset(node, size);
        let inner = self.media_size(node, size);
        let hovered = !selected && cursor.is_some();
        let framed = |face: AnyElement| div().absolute().inset(px(inset)).child(face).into_any_element();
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
            match self.frames_face(node, inner, p, cx) {
                Some(face) => framed(face),
                None => self.blank_face(node, text, self.draft_status(node), size, p, cx),
            }
        } else if matches!(media(node), "text" | "script") {
            self.text_face(node, size, selected, p, cx)
        } else if media(node) == "audio" || self.awaiting(node) {
            self.media_face(node, size, p, cx)
        } else {
            framed(self.media_face(node, inner, p, cx))
        };
        // 声音铺满卡面，画面四周留白
        let playback = if media(node) == "audio" {
            self.node_playback(node, size, selected && self.selected.len() == 1, p, cx)
        } else {
            self.node_playback(node, inner, selected && self.selected.len() == 1, p, cx).map(framed)
        };
        let tilt = self.card_tilt(id);
        let border = match target {
            Some(true) if tilt.is_some_and(|tilt| !tilt.snapped) => p.border,
            Some(_) => p.accent,
            None if (selected || marked) && !self.renaming_node(node) => p.accent,
            None if self.cutter.touches(id) => p.accent,
            None => p.border,
        };
        let thick = target.is_none() && (selected || marked) && border == p.accent && !self.writing_node(node);
        // 描边覆盖在画面之上，粗细变化不影响内容位置
        let edge = div()
            .absolute()
            .inset_0()
            .rounded(px(radius))
            .border_color(border)
            .map(|d| if thick { d.border(px((2. * self.node_ui_scale()).max(1.))) } else { d.border_1() })
            .when(hovered && target.is_none() && !marked, |d| d.group_hover("canvas-card", |d| d.border_color(p.border_strong)));
        // 插画与文字随侧倾轻移，画面只在留白范围内侧倾
        let plain = draft && self.frames_face(node, inner, p, cx).is_none() || matches!(media(node), "text" | "script");
        let limit = if plain { f32::MAX } else { inset };
        let drift = tilt.filter(|_| plain).map_or((0., 0.), |tilt| (tilt.lean.0 * -5., tilt.lean.1 * -4.));
        let content = div().absolute().left(px(drift.0)).top(px(drift.1)).size_full().child(content);
        let body = div()
            .relative()
            .size_full()
            .rounded(px(radius))
            .map(|d| match tilt {
                Some(tilt) => d.child(tilt::face(size, tilt.lean, limit, radius, border, p)),
                None => d.overflow_hidden().bg(p.surface).map(|d| match (moving, self.framed_radius(node).is_some()) {
                    (true, _) => d.shadow(p.maker()),
                    (false, true) => d,
                    (false, false) => d.shadow(p.node()),
                }),
            })
            .child(content)
            .children(playback)
            .children(self.cancel_waiting(node, size, p, cx))
            .children(self.slot_number(node, size, p))
            .when(tilt.is_none(), |d| d.child(edge))
            .children(self.result_pager(node, size, p, cx))
            .children(self.stale_badge(node, size, selected, p, cx))
            .children(self.corner_tools(node, size, selected, p, cx));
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
        let head = self.header_height(node, r);
        if head > 0. {
            card = card.child(self.node_header(node, groups, w, head, p, cx));
        }
        if ports {
            card = card.children(self.draw_ports(node, w, h, selected, target, cx.reduce_motion(), p));
        }
        card = card.children(self.resize_handle(node, selected, p, cx));
        Some(card.into_any_element())
    }
}
