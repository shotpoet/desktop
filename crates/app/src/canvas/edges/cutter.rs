//! 连线命中、点选与剪断。曲线按屏幕坐标取样，缩放时保持相同的命中距离

use super::*;
use crate::ui::wash::Wash as _;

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

    /// 节点是否为选中连线的一端
    pub(in crate::canvas) fn touches(&self, id: &str) -> bool {
        self.picked.as_ref().is_some_and(|wire| wire.target == id || wire.input["node"] == id)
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
        if !self.can_edit_edges()
            || (line.dashed && !line.stale)
            || !matches!(node["kind"].as_str(), Some("draft" | "generation" | "asset"))
        {
            return;
        }
        let wire = Wire { target: key(node).to_owned(), input: input.clone() };
        if node["kind"] == "draft"
            && (self.cutter.hovered(&wire).is_some() || self.cutter.picked.as_ref().is_some_and(|old| old.same(&wire)))
        {
            line.highlight = true;
            line.dashed = false;
            line.tone = Tone::Accent;
        }
        line.wire = Some(wire);
    }

    /// 连线上方的胶囊：悬停时为用途，选中时为断开，来源更新后为查看更新
    pub(super) fn edge_pill(&self, line: &Line, index: usize, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if line.stale && !line.highlight && self.scale >= 0.25 {
            return self.stale_pill(line, p, cx);
        }
        let wire = line.wire.as_ref()?;
        let hovered = self.cutter.hovered(wire);
        let id = |kind: &str| {
            SharedString::from(format!("{kind}-{}-{}-{}-{}", wire.target, wire.input["node"], wire.input["role"], wire.input["index"]))
        };
        let clamp = |(x, y): XY| (x.clamp(80., (self.visible_size().0 - 80.).max(80.)), y.clamp(70., self.size.1.max(70.)));
        if !line.highlight {
            let at = hovered.filter(|_| self.cutter.note)?;
            return Some(drawing::pill(id("edge-locked"), "lock", t("canvas.edges.locked"), clamp(at), p).into_any_element());
        }
        let at = clamp(line.point(0.5));
        let picked = self.cutter.picked.as_ref().is_some_and(|old| old.same(wire));
        let (kind, glyph, label) = if picked {
            ("cut-edge", "close", t("desktop.canvas.wire.cut"))
        } else {
            ("edge-role", "link", t(&format!("canvas.edges.menu.{}", wire.input["role"].as_str().unwrap_or("ref"))))
        };
        let (stay, wire) = (wire.clone(), wire.clone());
        let cell = crate::ui::popup::BoundsCell::default();
        let anchor = cell.clone();
        let element = id(kind);
        let pill = drawing::pill(element.clone(), glyph, label, at, p)
            .cursor_pointer()
            .wash(p.surface_hover)
            .child(cell.track())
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
                cx.stop_propagation();
                if picked {
                    this.cutter.blur();
                    this.cutter.deselect();
                    this.cut_edge_input(&wire, window, cx);
                } else {
                    this.edit_edge(&wire.target, index, &wire.input, anchor.get(), window, cx);
                }
                cx.notify();
            }));
        Some(rise(pill, element, at.1 - 58., cx))
    }

    fn stale_pill(&self, line: &Line, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let target = line.wire.as_ref()?.target.clone();
        if self.in_run(&target) {
            return None;
        }
        let at = line.point(0.5);
        let id = SharedString::from(format!("edge-stale-{target}-{}", at.1 as i32));
        Some(
            drawing::pill(id, "link", t("desktop.canvas.wire.update"), at, p)
                .cursor_pointer()
                .wash(p.surface_hover)
                .tooltip(ui::tooltip::text(t("canvas.stale.refresh")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.select(vec![target.clone()], cx);
                    this.plan_nodes(vec![target.clone()], cx);
                }))
                .into_any_element(),
        )
    }
}

/// 淡入并上移 4
fn rise(pill: Stateful<Div>, id: SharedString, top: f32, cx: &App) -> AnyElement {
    if cx.reduce_motion() {
        return pill.into_any_element();
    }
    pill.with_animation(id, Animation::new(Duration::from_millis(220)), move |pill, t| {
        let t = ui::motion::cubic_out(t);
        pill.opacity(t).top(px(top + 4. * (1. - t)))
    })
    .into_any_element()
}
