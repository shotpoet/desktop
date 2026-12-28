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

    fn bounds(self, w: f32, h: f32, offset: f32) -> Rect {
        let (x, y) = self.center(w, h, offset);
        if offset == 0. {
            return Rect { x: x - 10., y: y - 10., w: 20., h: 20. };
        }
        let gap = (offset - 12.).max(0.);
        let mut rect = Rect { x: x - 12., y: y - 12., w: 24., h: 24. };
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
        !self.read_only && self.scale > 0.12 && node["kind"] != "tool" && node["upload"]["output"]["pending"] != true
    }

    fn port_count(&self, node: &Value) -> usize {
        if self.selected.len() > 1 && self.selected.last().is_some_and(|id| id == key(node)) { self.usable_selection() } else { 0 }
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
            (self.scale * 32.).clamp(10., 24.)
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
        Port::ALL
            .into_iter()
            .find(|&port| self.port_offset(node, port, count).is_some_and(|offset| port.bounds(w, h, offset).contains((x, y))))
    }

    pub(super) fn draw_ports(&self, node: &Value, w: f32, h: f32, selected: bool, p: Palette) -> impl IntoIterator<Item = Div> {
        let count = self.port_count(node);
        Port::ALL.into_iter().filter_map(move |port| {
            let offset = self.port_offset(node, port, count)?;
            let (x, y) = port.center(w, h, offset);
            let hit = port.bounds(w, h, offset);
            let badge = port == Port::Output && count > 1;
            let plus = self.auto || badge;
            let size = if plus { 24. } else { 12. };
            let button = div()
                .absolute()
                .top(px(y - hit.y - size / 2.))
                .left(px(x - hit.x - size / 2.))
                .size(px(size))
                .rounded_full()
                .bg(p.surface)
                .border_1()
                .border_color(if selected { p.accent } else { p.border_strong })
                .flex()
                .items_center()
                .justify_center()
                .when(plus, |d| d.child(icon("plus", 14, p.secondary)))
                .when(badge, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-8.))
                            .right(px(-9.))
                            .rounded_full()
                            .bg(p.accent)
                            .text_color(p.inverse)
                            .t_label()
                            .px(px(4.))
                            .child(count.to_string()),
                    )
                });
            Some(
                div()
                    .absolute()
                    .left(px(hit.x))
                    .top(px(hit.y))
                    .w(px(hit.w))
                    .h(px(hit.h))
                    .cursor_pointer()
                    .when(!selected, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.)).hover(|d| d.opacity(1.)))
                    .child(button),
            )
        })
    }
}
