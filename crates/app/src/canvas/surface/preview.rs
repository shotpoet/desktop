//! 未选中且不显示名称的草稿，直接绘制卡片、文字与端口。点击与拖线共用画布的命中逻辑

use super::*;

#[derive(Clone, Copy)]
pub(in crate::canvas) struct WirePreview {
    pub(super) landing: edit::Landing,
    size: Rect,
    glyph: &'static str,
}

fn draft_icon(kind: &str) -> &'static str {
    match kind {
        "video" => "type-video",
        "audio" => "music",
        _ => "type-image",
    }
}

impl Canvas {
    pub(super) fn preview_wire(&self, sources: &[String], point: XY, cx: &App) -> Option<WirePreview> {
        let kind = self.continuation_kind(sources)?;
        let node = self.continuation_draft(sources, kind, None, cx);
        let size = layout::NodeSizes::new(&self.nodes).rect(&node);
        Some(WirePreview { landing: edit::Landing { point, left: false }, size, glyph: draft_icon(kind) })
    }

    // 拖动、选类型和等待回执共用同一落点，预览不加入选区或协作数据
    pub(super) fn placed_wire_preview(&mut self, blank: bool) -> Option<(Rect, &'static str)> {
        let preview = self.wire_preview?;
        if self.read_only || self.auto || self.denied {
            self.wire_preview = None;
            return None;
        }
        if let Some(Drag::Wire { start, end, left, .. }) = self.drag {
            let (x, y) = self.screen(end.0, end.1);
            let (w, h) = self.visible_size();
            if !blank || x < 0. || x > w || y < 0. || y > h || (x - start.0).hypot(y - start.1) <= 4. {
                return None;
            }
            return Some((edit::Landing { point: end, left }.place(preview.size), preview.glyph));
        }
        if self.panel == Some(Panel::Add) && self.wire_drop.is_some() {
            return Some((preview.landing.place(preview.size), preview.glyph));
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
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .rounded(px((14. * self.scale).clamp(5., 16.)))
            .bg(p.background)
            .border_2()
            .border_color(p.accent)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(glyph, (48. * self.scale).min(w.min(h) * 0.6).max(1.) as u32, p.tertiary))
            .children([0., w].map(|edge| {
                div()
                    .absolute()
                    .left(px(edge - 8.))
                    .top(px(h / 2. - 8.))
                    .size(px(12.))
                    .rounded_full()
                    .bg(p.surface)
                    .border_2()
                    .border_color(p.border_strong)
            }))
    }
}

fn port(bounds: Bounds<Pixels>, right: bool) -> Bounds<Pixels> {
    let side = px(if right { 20. } else { 10. });
    let edge = if right { bounds.right() } else { bounds.left() };
    Bounds::new(point(edge - side * 0.5, bounds.center().y - side * 0.5), size(side, side))
}

pub(super) fn draft(rect: Rect, text: String, scale: f32, ports: bool, auto: bool, p: Palette) -> AnyElement {
    canvas(
        move |bounds, window, _| {
            let body = (!auto).then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal));
            let ends = ports.then(|| {
                [false, true].map(|right| {
                    let area = port(bounds, right);
                    let hit = (right || !auto).then(|| window.insert_hitbox(area, HitboxBehavior::Normal));
                    (area, hit)
                })
            });
            (body, ends)
        },
        move |bounds, (body, ends), window, cx| {
            if let Some(body) = body {
                window.set_cursor_style(CursorStyle::OpenHand, &body);
            }
            window.paint_drop_shadows(bounds, px(5.).into(), &p.tile());
            window.paint_quad(fill(bounds, p.surface).corner_radii(px(5.)).border_widths(px(2.)).border_color(p.border));
            let area = bounds.inset(px(2. + 24. * scale));
            let mut run = window.text_style().to_run(text.len());
            run.color = p.secondary.into();
            let lines = (f32::from(area.size.height) / 7.).ceil().max(1.) as usize;
            if let Ok(text) = window.text_system().shape_text(text.into(), px(5.), &[run], Some(area.size.width), Some(lines)) {
                window.with_content_mask(Some(ContentMask { bounds: bounds.inset(px(2.)) }), |window| {
                    let mut pos = area.origin;
                    for line in text {
                        let _ = line.paint(pos, px(7.), TextAlign::Left, Some(area), window, cx);
                        pos.y += line.size(px(7.)).height;
                        if pos.y >= area.bottom() {
                            break;
                        }
                    }
                });
            }
            if let Some(ends) = ends {
                let center = ends[1].0.center();
                for (rect, hit) in ends {
                    if let Some(hit) = hit {
                        window.set_cursor_style(CursorStyle::PointingHand, &hit);
                    }
                    window.paint_quad(
                        fill(rect, p.surface).corner_radii(rect.size.width * 0.5).border_widths(px(1.)).border_color(p.border_strong),
                    );
                }
                for (w, h) in [(1., 9.), (9., 1.)] {
                    let pos = center - point(px(w * 0.5), px(h * 0.5));
                    window.paint_quad(fill(Bounds::new(pos, size(px(w), px(h))), p.secondary));
                }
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
