//! 端口按屏幕像素定位，点击与拖动使用同一组区域

use super::*;

#[derive(Clone, Copy, PartialEq)]
pub(in crate::canvas) enum Port {
    Input,
    Output,
    First,
    Last,
}

impl Port {
    const ALL: [Self; 4] = [Self::Output, Self::Input, Self::First, Self::Last];

    fn center(self, w: f32, h: f32, offset: f32) -> XY {
        match self {
            Self::Input => (-offset, h / 2.),
            Self::Output => (w + offset, h / 2.),
            Self::First => (w / 2., -offset),
            Self::Last => (w / 2., h + offset),
        }
    }

    fn bounds(self, w: f32, h: f32, offset: f32, factor: f32) -> Rect {
        let (x, y) = self.center(w, h, offset);
        let half = if offset == 0. && self != Self::Output { 10. * factor } else { 12. * factor };
        let gap = (offset - half).max(0.);
        let mut rect = Rect { x: x - half, y: y - half, w: 2. * half, h: 2. * half };
        match self {
            Self::Input => rect.w += gap,
            Self::Output => {
                rect.x -= gap;
                rect.w += gap;
            }
            Self::First => rect.h += gap,
            Self::Last => {
                rect.y -= gap;
                rect.h += gap;
            }
        }
        rect
    }
}

impl Canvas {
    pub(super) fn card_ports(&self, node: &Value) -> bool {
        !self.read_only
            && self.scale > 0.12
            && node["kind"] != "tool"
            && node["upload"]["output"]["pending"] != true
            && !self.hand
            && !self.space
            && !self.commenting()
            && !self.editing_body(node)
            && !self.renaming_node(node)
    }

    fn port_count(&self, node: &Value) -> usize {
        if self.node_ui_scale() == 1. && self.selected.len() > 1 && self.selected.last().is_some_and(|id| id == key(node)) {
            self.usable_selection()
        } else {
            0
        }
    }

    fn port_offset(&self, node: &Value, port: Port, count: usize) -> Option<f32> {
        let around = self.auto && node["kind"] == "generation";
        match port {
            Port::Input if self.can_fork_version(node) || (!self.auto && node["kind"] == "draft" && self.accepts_inputs(node)) => {}
            Port::Output if edit::can_feed(node) => {}
            Port::First | Port::Last if around && edit::can_feed(node) => {}
            _ => return None,
        }
        Some(if self.auto {
            (self.scale * 32.).clamp(10. * self.node_ui_scale(), 24.)
        } else if port == Port::Output && count > 1 {
            24.
        } else {
            0.
        })
    }

    pub(super) fn hit_port(&self, node: &Value, r: Rect, (x, y): XY) -> Option<Port> {
        if !self.card_ports(node) {
            return None;
        }
        let (x, y, w, h) = ((x - r.x) * self.scale, (y - r.y) * self.scale, r.w * self.scale, r.h * self.scale);
        if x < -36. || x > w + 36. || y < -36. || y > h + 36. {
            return None;
        }
        let count = self.port_count(node);
        let factor = self.node_ui_scale();
        Port::ALL
            .into_iter()
            .find(|&port| self.port_offset(node, port, count).is_some_and(|offset| port.bounds(w, h, offset, factor).contains((x, y))))
    }

    pub(super) fn draw_ports(
        &self,
        node: &Value,
        w: f32,
        h: f32,
        selected: bool,
        target: bool,
        p: Palette,
    ) -> impl IntoIterator<Item = Stateful<Div>> {
        let count = self.port_count(node);
        let factor = self.node_ui_scale();
        Port::ALL.into_iter().filter_map(move |port| {
            let offset = self.port_offset(node, port, count)?;
            let (x, y) = port.center(w, h, offset);
            let hit = port.bounds(w, h, offset, factor);
            let badge = port == Port::Output && count > 1;
            let plus = self.auto || port == Port::Output;
            let active = matches!(&self.drag, Some(Drag::Wire { source, port: start, .. }) if source == key(node) && *start == port);
            if self.drag.is_some() && !active && !target && !selected {
                return None;
            }
            let show = selected || active || target;
            let color = if active || target { p.accent } else { p.border_strong };
            let hover_size = 15. * factor;
            let size = if plus {
                24. * factor
            } else if active {
                hover_size
            } else {
                12. * factor
            };
            let label = match port {
                Port::Input if node["kind"] == "draft" => "canvas.wire.addInput",
                Port::Input => "canvas.plus.newSource",
                _ => "canvas.plus.continue",
            };
            let button = div()
                .absolute()
                .top(px(y - hit.y - size / 2.))
                .left(px(x - hit.x - size / 2.))
                .size(px(size))
                .map(|d| if plus { d.rounded(px(8. * factor)) } else { d.rounded_full() })
                .bg(p.surface)
                .border_color(color)
                .flex()
                .items_center()
                .justify_center()
                .when(!plus, |d| {
                    d.border(px((2. * factor).max(1.))).when(self.drag.is_none(), |d| {
                        d.group_hover("canvas-port", |s| {
                            s.border_color(p.accent)
                                .size(px(hover_size))
                                .top(px(y - hit.y - hover_size / 2.))
                                .left(px(x - hit.x - hover_size / 2.))
                        })
                    })
                })
                .when(plus, |d| {
                    d.shadow(p.popover())
                        .when(active, |d| d.bg(p.accent))
                        .group_hover("canvas-port", |s| s.border_1().border_color(p.accent))
                        .child(icon("plus", (16. * factor).round() as u32, if active { p.inverse } else { p.secondary }))
                })
                .when(badge, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-6.))
                            .right(px(-6.))
                            .h(px(16.))
                            .min_w(px(16.))
                            .h_flex()
                            .justify_center()
                            .items_center()
                            .rounded_full()
                            .bg(p.primary)
                            .text_color(p.inverse)
                            .t_label()
                            .px(px(4.))
                            .child(count.to_string()),
                    )
                });
            Some(
                div()
                    .id(("port", port as usize))
                    .group("canvas-port")
                    .absolute()
                    .left(px(hit.x))
                    .top(px(hit.y))
                    .w(px(hit.w))
                    .h(px(hit.h))
                    .when(!show, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.)).hover(|d| d.opacity(1.)))
                    .when(self.drag.is_none(), |d| {
                        d.cursor(if plus { CursorStyle::PointingHand } else { CursorStyle::Crosshair }).tooltip(ui::tooltip::text(t(label)))
                    })
                    .child(button),
            )
        })
    }
}
