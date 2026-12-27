//! 按原始指令计入每帧预算，椭圆弧和画布路径共用相同的分段上限

use super::*;
use svgtypes::PathSegment::*;

// 把端点变换到单位圆，按弧长和方向选取圆心，再还原到椭圆坐标系
fn arc(pen: &mut PathBuilder, ts: Transform, from: Point, to: Point, mut r: Point, angle: f32, flags: (bool, bool)) {
    if from == to {
        return;
    }
    if r.x < 1e-6 || r.y < 1e-6 {
        return connect(pen, mapped(ts, to.x, to.y));
    }
    let (large, sweep) = flags;
    let (s, c) = angle.sin_cos();
    let half = Point::from_xy(0.5, 0.5);
    let d = (from - to) * half;
    let mut x = (c * d.x + s * d.y) / r.x;
    let mut y = (c * d.y - s * d.x) / r.y;
    let len = x.hypot(y);
    if len < f32::EPSILON || r.x.max(r.y) * len > 1e6 {
        return connect(pen, mapped(ts, to.x, to.y));
    }
    let offset = if len > 1. {
        r.scale(len);
        x /= len;
        y /= len;
        0.
    } else {
        let shift = (1. - len * len).sqrt() / len;
        if large == sweep { -shift } else { shift }
    };
    let (u, v) = (y * offset, -x * offset);
    let center = (from + to) * half + Point::from_xy(c * u * r.x - s * v * r.y, s * u * r.x + c * v * r.y);
    let angles = ((y - v).atan2(x - u), (-y - v).atan2(-x - u));
    ellipse(pen, ts, center, r, angle, angles, !sweep);
}

pub(super) fn append(pen: &mut PathBuilder, ts: Transform, data: &str, budget: &mut usize) -> Result<()> {
    let mut current = Point::zero();
    let mut start = current;
    let (mut cubic, mut quad) = (None, None);
    let clamp = |v: f64| v.clamp(-1e6, 1e6) as f32;
    let map = |p: Point| mapped(ts, p.x, p.y);
    for segment in svgtypes::PathParser::from(data) {
        *budget = budget.checked_sub(1).context("too many drawing commands")?;
        let segment = segment.context("invalid SVG path")?;
        let base = if segment.is_abs() { Point::zero() } else { current };
        let point = |x, y| Point::from_xy(clamp(x + f64::from(base.x)), clamp(y + f64::from(base.y)));
        let mut line = |end| {
            connect(pen, map(end));
            end
        };
        let (prev_cubic, prev_quad) = (cubic.take(), quad.take());
        current = match segment {
            MoveTo { x, y, .. } => {
                start = point(x, y);
                let p = map(start);
                pen.move_to(p.x, p.y);
                start
            }
            LineTo { x, y, .. } => line(point(x, y)),
            HorizontalLineTo { x, .. } => line(Point::from_xy(point(x, 0.).x, current.y)),
            VerticalLineTo { y, .. } => line(Point::from_xy(current.x, point(0., y).y)),
            CurveTo { x2, y2, x, y, .. } | SmoothCurveTo { x2, y2, x, y, .. } => {
                let control =
                    if let CurveTo { x1, y1, .. } = segment { point(x1, y1) } else { current + current - prev_cubic.unwrap_or(current) };
                let (next, end) = (point(x2, y2), point(x, y));
                cubic = Some(next);
                let (a, b, c) = (map(control), map(next), map(end));
                pen.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y);
                end
            }
            Quadratic { x, y, .. } | SmoothQuadratic { x, y, .. } => {
                let control =
                    if let Quadratic { x1, y1, .. } = segment { point(x1, y1) } else { current + current - prev_quad.unwrap_or(current) };
                quad = Some(control);
                let end = point(x, y);
                let (a, b) = (map(control), map(end));
                pen.quad_to(a.x, a.y, b.x, b.y);
                end
            }
            EllipticalArc { rx, ry, x_axis_rotation, large_arc, sweep, x, y, .. } => {
                let end = point(x, y);
                let r = Point::from_xy(clamp(rx.abs()), clamp(ry.abs()));
                arc(pen, ts, current, end, r, (x_axis_rotation % 360.).to_radians() as f32, (large_arc, sweep));
                end
            }
            ClosePath { .. } => {
                pen.close();
                start
            }
        };
    }
    Ok(())
}
