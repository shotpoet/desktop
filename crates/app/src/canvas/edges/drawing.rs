//! 正在拖动的连线：跟随指针的虚线、目标端口的吸附，以及松手后收回的动画

use super::*;
use std::time::Instant;

/// 指针进入端口这个范围后连线吸附到端口
const SNAP: f32 = 44.;
const BACK: Duration = Duration::from_millis(320);

/// 拖线悬在某个节点上的判定结果
pub(in crate::canvas) struct Aim {
    pub(in crate::canvas) id: String,
    /// 不可接入时为原因，可接入时为接入后的用途
    pub(in crate::canvas) verdict: Result<String, String>,
    /// 连线已经吸附到端口
    pub(in crate::canvas) snapped: bool,
}

/// 松手后的连线：接入时收到目标端口，未接入时退回来源端口
pub(in crate::canvas) struct Returning {
    source: String,
    port: surface::Port,
    from: XY,
    target: Option<String>,
    start: Instant,
}

fn screen_rect(canvas: &Canvas, id: &str) -> Option<Rect> {
    let r = canvas.boxes.get(id)?;
    let (x, y) = canvas.screen(r.x, r.y);
    Some(Rect { x, y, w: r.w * canvas.scale, h: r.h * canvas.scale })
}

fn origin(rect: Rect, from: surface::Port) -> XY {
    match from {
        surface::Port::First => (rect.x + rect.w / 2., rect.y),
        surface::Port::Last => (rect.x + rect.w / 2., rect.y + rect.h),
        _ => port(rect, from == surface::Port::Input),
    }
}

impl Canvas {
    /// 连线进入目标的一侧
    fn entry(&self, source: &str, from: surface::Port, target: &str) -> Option<(XY, bool)> {
        let (from_rect, rect) = (screen_rect(self, source)?, screen_rect(self, target)?);
        let left = if self.auto { rect.x + rect.w / 2. >= from_rect.x + from_rect.w / 2. } else { from != surface::Port::Input };
        Some((port(rect, left), left))
    }

    pub(in crate::canvas) fn aim_snaps(&self, source: &str, from: surface::Port, target: &str, end: XY) -> bool {
        let (x, y) = self.screen(end.0, end.1);
        self.entry(source, from, target).is_some_and(|(at, _)| (at.0 - x).hypot(at.1 - y) <= SNAP * self.node_ui_scale().max(0.4))
    }

    pub(in crate::canvas) fn return_wire(&mut self, source: &str, from: surface::Port, end: XY, target: Option<&str>, cx: &App) {
        if !cx.reduce_motion() {
            self.returning = Some(Returning {
                source: source.to_owned(),
                port: from,
                from: end,
                target: target.map(str::to_owned),
                start: Instant::now(),
            });
        }
    }

    /// 推进收回动画，结束后清除
    pub(in crate::canvas) fn settle_wire(&mut self, window: &mut Window) {
        if let Some(wire) = &self.returning {
            if wire.start.elapsed() >= BACK {
                self.returning = None;
            }
            window.request_animation_frame();
        }
    }

    fn wire_line(&self, source: Rect, from: surface::Port, b: XY, enter_left: bool, tone: Tone, dashed: bool) -> Line {
        let a = origin(source, from);
        let mut wire = Line::new(a, b, if enter_left { 1. } else { -1. }, self.scale, tone, dashed);
        if matches!(from, surface::Port::First | surface::Port::Last) {
            let dir = if from == surface::Port::First { -1. } else { 1. };
            wire.start[1] = (a.0, a.1 + dir * (60. * self.scale).max((b.1 - a.1).abs() * 0.5));
        } else if (from == surface::Port::Input) == enter_left {
            // 两端位于同一侧，起点的切线仍朝卡片外
            wire.start[1].0 = 2. * a.0 - wire.start[1].0;
        }
        wire
    }

    pub(super) fn drawn_wire(&self, preview: Option<Rect>, aim: Option<&Aim>) -> Option<Line> {
        if let Some(Drag::Wire { source, end, port: from, left: toward_left, moved: true, .. }) = &self.drag {
            let rect = screen_rect(self, source)?;
            if let Some(aim) = aim.filter(|aim| aim.snapped || aim.verdict.is_err())
                && let Some((at, left)) = self.entry(source, *from, &aim.id)
            {
                return Some(self.wire_line(rect, *from, at, left, Tone::Accent, true));
            }
            return Some(self.wire_line(rect, *from, self.screen(end.0, end.1), !*toward_left, Tone::Ink, true));
        }
        if let Some(wire) = &self.returning {
            let rect = screen_rect(self, &wire.source)?;
            let progress = ui::motion::cubic_out(wire.start.elapsed().as_secs_f32() / BACK.as_secs_f32());
            let from = self.screen(wire.from.0, wire.from.1);
            let joined = wire.target.as_deref().and_then(|target| self.entry(&wire.source, wire.port, target));
            let (to, left) = joined.unwrap_or_else(|| (origin(rect, wire.port), wire.port != surface::Port::Input));
            let at = (from.0 + (to.0 - from.0) * progress, from.1 + (to.1 - from.1) * progress);
            let mut line = if joined.is_some() {
                self.wire_line(rect, wire.port, at, left, Tone::Accent, false)
            } else {
                self.wire_line(rect, wire.port, at, left, Tone::Ink, true)
            };
            if joined.is_none() {
                line.opacity = 1. - progress;
            }
            return Some(line);
        }
        // 连接菜单打开时，连线停在松手的位置
        let drop = self.wire_drop.filter(|_| matches!(self.panel, Some(Panel::Add | Panel::Feed)))?;
        let (source, from) = if self.panel == Some(Panel::Feed) {
            (self.selected.first()?, surface::Port::Input)
        } else {
            (self.sources.last()?, surface::Port::Output)
        };
        let rect = screen_rect(self, source)?;
        let at = preview.map_or_else(|| self.screen(drop.point.0, drop.point.1), |rect| port(rect, !drop.left));
        Some(self.wire_line(rect, from, at, !drop.left, Tone::Accent, true))
    }

    /// 拖线经过节点时，线上方显示接入后的用途或不可接入的原因
    pub(super) fn aim_pill(&self, line: Option<&Line>, aim: Option<&Aim>, p: Palette) -> Option<AnyElement> {
        let aim = aim?;
        let middle = line?.point(0.5);
        let label = match &aim.verdict {
            Ok(label) | Err(label) => label.clone(),
        };
        Some(pill("wire-aim", "link", label, middle, p).into_any_element())
    }
}

/// 连线上方的胶囊：高 32，中心位于线上方 42
pub(super) fn pill(id: impl Into<ElementId>, glyph: &'static str, label: String, at: XY, p: Palette) -> Stateful<Div> {
    let width = label.chars().map(|c| if c.is_ascii() { 7.6 } else { 14. }).sum::<f32>() + 46.;
    div()
        .id(id)
        .absolute()
        .left(px(at.0 - width / 2.))
        .top(px(at.1 - 58.))
        .w(px(width))
        .h(px(32.))
        .h_flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded_full()
        .bg(p.surface)
        .border_1()
        .border_color(p.border)
        .whitespace_nowrap()
        .t_body()
        .text_color(p.primary)
        .child(icon(glyph, 20, p.primary))
        .child(label)
}
