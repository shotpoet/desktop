//! 拖线落点预览与缩小后的草稿

use super::*;

#[derive(Clone, Copy)]
pub(in crate::canvas) struct WirePreview {
    pub(super) landing: edit::Landing,
}

fn draft_icon(kind: &str) -> &'static str {
    match kind {
        "video" => "clapper",
        "audio" => "music",
        _ => "picture",
    }
}

impl Canvas {
    pub(super) fn preview_wire(&self, sources: &[String], point: XY) -> Option<WirePreview> {
        self.continuation_kind(sources).map(|_| WirePreview { landing: edit::Landing { point, left: false } })
    }

    // 等待回执时在落点显示预览，不加入选区或协作数据
    pub(super) fn placed_wire_preview(&mut self) -> Option<(Rect, &'static str)> {
        let preview = self.wire_preview?;
        if self.read_only || self.auto || self.denied {
            self.wire_preview = None;
            return None;
        }
        if matches!(self.drag, Some(Drag::Wire { .. })) || (self.panel == Some(Panel::Add) && self.wire_drop.is_some()) {
            return None;
        }
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        let pending = self.pending_nodes().filter(|n| n["kind"] == "draft" && layout::positioned(n)).find_map(|n| {
            let r = sizes.rect(n);
            let placed = preview.landing.place(r);
            (r.x == placed.x && r.y == placed.y).then(|| (r, draft_icon(media(n))))
        });
        if pending.is_none() {
            self.wire_preview = None;
        }
        pending
    }

    pub(super) fn wire_card(&self, rect: Rect, glyph: &'static str, p: Palette) -> Div {
        let (x, y) = self.screen(rect.x, rect.y);
        let (w, h) = (rect.w * self.scale, rect.h * self.scale);
        let factor = self.node_ui_scale();
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px(self.card_radius((w, h))))
            .bg(p.surface.opacity(0.72))
            .border_1()
            .border_dashed()
            .border_color(p.accent)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(glyph, (32. * factor).min(w.min(h) * 0.6).max(1.) as u32, p.tertiary))
    }
}

pub(super) fn draft(rect: Rect, text: String, radius: f32, cursor: Option<CursorStyle>, p: Palette) -> AnyElement {
    canvas(
        move |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, body, window, cx| {
            if let Some(cursor) = cursor {
                window.set_cursor_style(cursor, &body);
            }
            let corners = px(radius);
            window.paint_quad(fill(bounds, p.surface).corner_radii(corners));
            window.paint_quad(outline(bounds, p.border, BorderStyle::Solid).corner_radii(corners));
            let area = bounds.inset(px(3.));
            let mut run = window.text_style().to_run(text.len());
            run.color = p.secondary.into();
            let lines = (f32::from(area.size.height) / 7.).floor().max(1.) as usize;
            if let Ok(text) = window.text_system().shape_text(text.into(), px(5.), &[run], Some(area.size.width), Some(lines)) {
                window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
                    let height = text.iter().map(|line| line.size(px(7.)).height).sum::<Pixels>();
                    let mut pos = area.origin;
                    pos.y += ((area.size.height - height) * 0.5).max(px(0.));
                    for line in text {
                        let _ = line.paint(pos, px(7.), TextAlign::Left, Some(area), window, cx);
                        pos.y += line.size(px(7.)).height;
                        if pos.y >= area.bottom() {
                            break;
                        }
                    }
                });
            }
        },
    )
    .absolute()
    .left(px(rect.x))
    .top(px(rect.y))
    .w(px(rect.w))
    .h(px(rect.h))
    .into_any_element()
}
