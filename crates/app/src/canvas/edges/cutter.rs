//! 连线命中、点选与剪断。曲线按屏幕坐标取样，缩放时保持相同的命中距离

use super::*;

const REACH: f32 = 6.;
const DWELL: Duration = Duration::from_millis(300);

#[derive(Clone)]
pub(in crate::canvas) struct Wire {
    pub(in crate::canvas) target: String,
    input: Value,
}

impl Wire {
    pub(in crate::canvas) fn matches(&self, input: &Value) -> bool {
        self.input["node"] == input["node"]
            && self.input["role"] == input["role"]
            && self.input["index"].as_u64().unwrap_or_default() == input["index"].as_u64().unwrap_or_default()
    }

    fn same(&self, other: &Self) -> bool {
        self.target == other.target && self.matches(&other.input)
    }
}

#[derive(Default)]
pub(in crate::canvas) struct Cutter {
    picked: Option<Wire>,
    hover: Option<(Wire, XY)>,
    note: bool,
    dwell: Option<Task<()>>,
    leave: Option<Task<()>>,
}

impl Cutter {
    fn hovered(&self, wire: &Wire) -> Option<XY> {
        self.hover.as_ref().filter(|(old, _)| old.same(wire)).map(|(_, at)| *at)
    }

    fn blur(&mut self) {
        self.hover = None;
        self.note = false;
        self.dwell = None;
        self.leave = None;
    }

    pub(in crate::canvas) fn deselect(&mut self) -> bool {
        self.picked.take().is_some()
    }
}

fn distance(at: XY, from: XY, to: XY) -> f32 {
    let (dx, dy) = (to.0 - from.0, to.1 - from.1);
    let (x, y) = (at.0 - from.0, at.1 - from.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0. { ((x * dx + y * dy) / length).clamp(0., 1.) } else { 0. };
    (x - t * dx).hypot(y - t * dy)
}

fn nearest(lines: &[Line], at: XY) -> Option<&Wire> {
    let mut nearest = None;
    let mut best = REACH;
    for line in lines {
        for curve in std::iter::once(line.start).chain(line.end) {
            if curve.iter().all(|p| p.0 < at.0 - REACH)
                || curve.iter().all(|p| p.0 > at.0 + REACH)
                || curve.iter().all(|p| p.1 < at.1 - REACH)
                || curve.iter().all(|p| p.1 > at.1 + REACH)
            {
                continue;
            }
            let mut from = curve[0];
            for i in 1..=16 {
                let to = sample(curve, i as f32 / 16.);
                let d = distance(at, from, to);
                if d <= best {
                    nearest = line.wire.as_ref();
                    best = d;
                }
                from = to;
            }
        }
    }
    nearest
}

impl Canvas {
    pub(in crate::canvas) fn leave_edge(&mut self, cx: &mut Context<Self>) {
        if self.cutter.hover.is_none() || self.cutter.leave.is_some() {
            return;
        }
        self.cutter.dwell = None;
        self.cutter.leave = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(DWELL).await;
            let _ = this.update(cx, |this, cx| {
                this.cutter.blur();
                cx.notify();
            });
        }));
    }

    pub(in crate::canvas) fn hover_edge(&mut self, lines: &[Line], at: XY, cx: &mut Context<Self>) {
        let Some(wire) = nearest(lines, at).filter(|_| self.hit(self.world(at.0, at.1), true).is_none()) else {
            return self.leave_edge(cx);
        };
        if self.cutter.hovered(wire).is_some() && self.cutter.leave.is_none() {
            return;
        }
        self.cutter.blur();
        self.cutter.hover = Some((wire.clone(), at));
        if self.node(&wire.target).is_some_and(|n| n["kind"] != "draft") {
            self.cutter.dwell = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(DWELL).await;
                let _ = this.update(cx, |this, cx| {
                    this.cutter.note = true;
                    cx.notify();
                });
            }));
        }
        cx.notify();
    }

    pub(in crate::canvas) fn press_edge(
        &mut self,
        lines: &[Line],
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(wire) = nearest(lines, self.local(event.position)) else { return false };
        let Some(node) = self.node(&wire.target).filter(|node| node["kind"] == "draft") else { return false };
        if event.button == MouseButton::Right {
            let inputs = self.edge_inputs(node);
            if let Some(index) = inputs.iter().position(|n| wire.matches(n)) {
                let at = Bounds::new(event.position, size(px(1.), px(1.)));
                self.edit_edge(&wire.target, index, &wire.input, at, window, cx);
            }
        } else {
            self.select(vec![], cx);
            self.cutter.picked = Some(wire.clone());
        }
        true
    }

    pub(in crate::canvas) fn cut_selected_edge(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(wire) = self.cutter.picked.take() else { return false };
        self.cutter.blur();
        self.cut_edge_input(&wire, window, cx);
        true
    }

    pub(super) fn mark_edge(&self, line: &mut Line, node: &Value, input: &Value) {
        if !self.can_edit_edges() || line.skipped || !matches!(node["kind"].as_str(), Some("draft" | "generation" | "asset")) {
            return;
        }
        let wire = Wire { target: key(node).to_owned(), input: input.clone() };
        if node["kind"] == "draft"
            && (self.cutter.hovered(&wire).is_some() || self.cutter.picked.as_ref().is_some_and(|old| old.same(&wire)))
        {
            line.highlight = true;
            line.active = true;
        }
        line.wire = Some(wire);
    }

    pub(super) fn edge_button(
        &self,
        line: &Line,
        label: Option<Rect>,
        grid: &mut Grid,
        p: Palette,
        cx: &Context<Self>,
    ) -> Option<AnyElement> {
        let wire = line.wire.as_ref()?;
        let hovered = self.cutter.hovered(wire);
        if !line.highlight {
            let at = hovered.filter(|_| self.cutter.note)?;
            let note = t("canvas.edges.locked");
            let width = note.chars().map(|c| if c.is_ascii() { 7. } else { 12. }).sum::<f32>() + 20.;
            let x = (at.0 - width / 2.).clamp(0., (self.visible_size().0 - width).max(0.));
            return Some(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px((at.1 - 32.).max(0.)))
                    .rounded(px(8.))
                    .px(px(10.))
                    .h(px(24.))
                    .h_flex()
                    .items_center()
                    .bg(p.surface)
                    .shadow(p.popover())
                    .whitespace_nowrap()
                    .t_caption()
                    .text_color(p.primary)
                    .child(note)
                    .into_any_element(),
            );
        }
        let middle = line.point(0.5);
        let room = |(x, y): XY| x > 24. && y > 24. && x < self.size.0 - self.inspector_width() - 24. && y < self.size.1 - 24.;
        let mut at = label.map_or(middle, |r| (r.x + r.w + 16., r.y + r.h / 2.));
        if !room(at) || grid.at(at.0, at.1).iter().any(|r| r.contains(at)) {
            at = hovered.or_else(|| grid.place(line, 24.).map(|r| (r.x + r.w / 2., r.y + r.h / 2.)))?;
        }
        let stay = wire.clone();
        let wire = wire.clone();
        Some(
            div()
                .id(SharedString::from(format!(
                    "cut-edge-{}-{}-{}-{}",
                    wire.target, wire.input["node"], wire.input["role"], wire.input["index"]
                )))
                .absolute()
                .left(px(at.0 - 12.))
                .top(px(at.1 - 12.))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .border_1()
                .border_color(p.accent)
                .bg(p.surface)
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .child(icon("agent-editing", 16, p.accent))
                .tooltip(ui::tooltip::text(t("canvas.edges.cut")))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.cutter.hovered(&stay).is_none() {
                        this.cutter.blur();
                        this.cutter.hover = Some((stay.clone(), at));
                        cx.notify();
                    }
                    this.cutter.leave = None;
                    cx.stop_propagation();
                }))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.cutter.blur();
                    this.cutter.deselect();
                    this.cut_edge_input(&wire, window, cx);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .into_any_element(),
        )
    }
}
