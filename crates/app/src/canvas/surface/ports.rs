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
        let half = 12. * factor;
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

/// 端口的用途说明
pub(super) fn port_hint(node: &Value, port: Port) -> String {
    let name = t(match media(node) {
        "text" => "canvas.labels.text",
        "script" => "canvas.labels.script",
        "video" => "common.video",
        "audio" => "common.audio",
        _ => "common.image",
    });
    match port {
        Port::Input if node["kind"] == "draft" => t_with("desktop.canvas.wire.into", &[("name", name)]),
        Port::Input => t("canvas.plus.newSource"),
        _ => t_with("desktop.canvas.wire.from", &[("name", name)]),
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
        if self.node_ui_scale() == 1.
            && !self.frame_picked()
            && self.selected.len() > 1
            && self.selected.last().is_some_and(|id| id == key(node))
        {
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

    #[allow(clippy::too_many_arguments)]
    pub(super) fn draw_ports(
        &self,
        node: &Value,
        w: f32,
        h: f32,
        selected: bool,
        target: Option<bool>,
        still: bool,
        p: Palette,
    ) -> impl IntoIterator<Item = Stateful<Div>> {
        let count = self.port_count(node);
        let factor = self.node_ui_scale();
        let framed = self.framed_radius(node).is_some();
        // 连线接入的一侧
        let entry = target.and(match &self.drag {
            Some(Drag::Wire { port: Port::Input, .. }) => Some(Port::Output),
            Some(Drag::Wire { .. }) => Some(Port::Input),
            _ => None,
        });
        Port::ALL.into_iter().filter_map(move |port| {
            let refused = target == Some(false);
            if refused && entry != Some(port) {
                return None;
            }
            let offset = self.port_offset(node, port, count).or_else(|| refused.then_some(0.))?;
            let target = target.is_some();
            let (x, y) = port.center(w, h, offset);
            let hit = port.bounds(w, h, offset, factor);
            let badge = port == Port::Output && count > 1;
            let active = matches!(&self.drag, Some(Drag::Wire { source, port: start, .. }) if source == key(node) && *start == port);
            if self.drag.is_some() && !active && !target && !selected {
                return None;
            }
            let show = selected || active || target;
            let label = port_hint(node, port);
            // 连线端平时为圆点，悬停或选中时换成加号。画框内的节点平时不显示
            let middle = (x - hit.x, y - hit.y);
            let circle = |side: f32| {
                div()
                    .absolute()
                    .left(px(middle.0 - side / 2.))
                    .top(px(middle.1 - side / 2.))
                    .size(px(side))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
            };
            let dot = circle(10. * factor)
                .bg(if active || target { p.accent } else { p.tertiary })
                .child(div().size(px(6. * factor)).rounded_full().bg(p.surface));
            let halo = (entry == Some(port) && !refused).then(|| circle(36. * factor).bg(p.accent.opacity(0.14)));
            let side = 22. * factor;
            let tone = if show { p.accent } else { p.tertiary };
            let active = active || refused;
            let plus = circle(side)
                .bg(if active { p.accent } else { p.surface })
                .border_1()
                .border_color(tone)
                .group_hover("canvas-port", |d| d.border_color(p.accent).bg(if active { p.accent } else { p.surface_hover }))
                .child(icon(
                    if refused { "close" } else { "plus" },
                    (16. * factor).round().max(1.) as u32,
                    if active { p.inverse } else { tone },
                ))
                .when(badge, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-7.))
                            .right(px(-7.))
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
            let grown = if show && !still {
                plus.with_animation(
                    SharedString::from(format!("port-grow-{}-{}", key(node), port as usize)),
                    Animation::new(Duration::from_millis(220)),
                    move |d, t| {
                        let t = ui::motion::cubic_out(t);
                        let side = side * (0.45 + 0.55 * t);
                        d.opacity(t).size(px(side)).left(px(middle.0 - side / 2.)).top(px(middle.1 - side / 2.))
                    },
                )
                .into_any_element()
            } else {
                plus.when(!show, |d| d.opacity(0.).group_hover("canvas-card", |d| d.opacity(1.))).into_any_element()
            };
            Some(
                div()
                    .id(("port", port as usize))
                    .group("canvas-port")
                    .absolute()
                    .left(px(hit.x))
                    .top(px(hit.y))
                    .w(px(hit.w))
                    .h(px(hit.h))
                    .when(self.drag.is_none(), |d| d.cursor(CursorStyle::PointingHand).tooltip(ui::tooltip::text(label)))
                    .when(!show && !framed, |d| {
                        d.child(div().absolute().inset_0().group_hover("canvas-card", |d| d.opacity(0.)).child(dot))
                    })
                    .children(halo)
                    .child(grown),
            )
        })
    }
}
