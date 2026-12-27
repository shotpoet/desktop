//! 路径各段使用追加时的坐标变换，圆弧按不超过四分之一圈的三次曲线连接

mod svg;

use super::*;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) fn rectangle(args: &[Value]) -> Option<Rect> {
    let (x, y, w, h) = (n(args, 0), n(args, 1), n(args, 2), n(args, 3));
    Rect::from_xywh(x.min(x + w), y.min(y + h), w.abs(), h.abs())
}

fn mapped(ts: Transform, x: f32, y: f32) -> Point {
    let mut p = Point::from_xy(x, y);
    ts.map_point(&mut p);
    p
}

fn connect(pen: &mut PathBuilder, p: Point) {
    if pen.is_empty() {
        pen.move_to(p.x, p.y);
    } else {
        pen.line_to(p.x, p.y);
    }
}

fn ellipse(pen: &mut PathBuilder, ts: Transform, center: Point, radii: Point, rotation: f32, angles: (f32, f32), reverse: bool) {
    let (start, end) = angles;
    let raw = end - start;
    let sweep = if reverse {
        if raw <= -TAU { -TAU } else { -(-raw).rem_euclid(TAU) }
    } else if raw >= TAU {
        TAU
    } else {
        raw.rem_euclid(TAU)
    };
    let parts = (sweep.abs() / FRAC_PI_2).ceil() as usize;
    let tr = ts.pre_translate(center.x, center.y).pre_rotate(rotation.to_degrees()).pre_scale(radii.x, radii.y);
    let sample = |angle: f32, along: f32| {
        let (s, c) = angle.sin_cos();
        mapped(tr, c - along * s, s + along * c)
    };
    connect(pen, sample(start, 0.));
    if parts == 0 {
        return;
    }
    let step = sweep / parts as f32;
    let k = (step / 4.).tan() * 4. / 3.;
    for i in 0..parts {
        let a = start + i as f32 * step;
        let p = sample(a, k);
        let q = sample(a + step, -k);
        let end = sample(a + step, 0.);
        pen.cubic_to(p.x, p.y, q.x, q.y, end.x, end.y);
    }
}

fn arc_to(pen: &mut PathBuilder, ts: Transform, points: &[Value]) {
    let x = n(points, 0);
    let y = n(points, 1);
    let corner = mapped(ts, x, y);
    let Some(mut source) = pen.last_point() else { return connect(pen, corner) };
    let Some(inverse) = ts.invert() else { return };
    inverse.map_point(&mut source);
    let (ax, ay) = (source.x - x, source.y - y);
    let (bx, by) = (n(points, 2) - x, n(points, 3) - y);
    let al = ax.hypot(ay);
    let bl = bx.hypot(by);
    let r = n(points, 4);
    if r <= 0. || al < 1e-5 || bl < 1e-5 {
        return connect(pen, corner);
    }
    let (ax, ay, bx, by) = (ax / al, ay / al, bx / bl, by / bl);
    let cross = ax * by - ay * bx;
    if cross.abs() < 1e-5 {
        return connect(pen, corner);
    }
    let distance = r * (1. + ax * bx + ay * by) / cross.abs();
    let p = (x + ax * distance, y + ay * distance);
    let q = (x + bx * distance, y + by * distance);
    let center = Point::from_xy(p.0 - ay * cross.signum() * r, p.1 + ax * cross.signum() * r);
    let angle = |point: (f32, f32)| (point.1 - center.y).atan2(point.0 - center.x);
    ellipse(pen, ts, center, Point::from_xy(r, r), 0., (angle(p), angle(q)), cross > 0.);
}

fn rounded(pen: &mut PathBuilder, ts: Transform, args: &[Value]) {
    let (x, y, w, h) = (n(args, 0), n(args, 1), n(args, 2), n(args, 3));
    let ts = ts.pre_translate(x, y).pre_scale(w.signum(), h.signum());
    let (w, h) = (w.abs(), h.abs());
    let values = args.get(4).and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
    let mut corners: [Point; 4] = std::array::from_fn(|i| {
        let index = match values.len() {
            1 => 0,
            2 => i % 2,
            3 if i == 3 => 1,
            _ => i,
        };
        let axis = |name: &str| values.get(index).and_then(|v| v[name].as_f64()).unwrap_or(0.).clamp(0., 1e6) as f32;
        Point::from_xy(axis("x"), axis("y"))
    });
    // 任一边的两角放不下时，所有半径按同一比例缩小
    let [a, b, c, d] = corners;
    let mut scale = 1_f32;
    for (length, sum) in [(w, a.x + b.x), (w, c.x + d.x), (h, a.y + d.y), (h, b.y + c.y)] {
        if sum > length {
            scale = scale.min(length / sum);
        }
    }
    for radius in &mut corners {
        radius.x *= scale;
        radius.y *= scale;
    }
    let start = mapped(ts, corners[0].x, 0.);
    pen.move_to(start.x, start.y);
    for (i, angle) in [(1, -1.), (2, 0.), (3, 1.), (0, 2.)] {
        let r = corners[i];
        let center = Point::from_xy(if i == 1 || i == 2 { w - r.x } else { r.x }, if i < 2 { r.y } else { h - r.y });
        ellipse(pen, ts, center, r, 0., (angle * FRAC_PI_2, (angle + 1.) * FRAC_PI_2), false);
    }
    pen.close();
    let origin = mapped(ts, 0., 0.);
    pen.move_to(origin.x, origin.y);
}

pub(super) fn matrix(args: &[Value]) -> Transform {
    Transform::from_row(n(args, 0), n(args, 1), n(args, 2), n(args, 3), n(args, 4), n(args, 5))
}

pub(super) fn check(ts: Transform) -> Result<()> {
    ensure!([ts.sx, ts.sy, ts.kx, ts.ky, ts.tx, ts.ty].iter().all(|v| v.is_finite() && v.abs() <= 1e6), "invalid transform");
    Ok(())
}

pub(super) fn add(pen: &mut PathBuilder, ts: Transform, op: &str, args: &[Value]) {
    let point = |i| mapped(ts, n(args, i), n(args, i + 1));
    let at = |i| args.get(i).and_then(Value::as_bool).unwrap_or(false);
    match op {
        "beginPath" => *pen = PathBuilder::new(),
        "closePath" => pen.close(),
        "moveTo" => {
            let p = point(0);
            pen.move_to(p.x, p.y);
        }
        "lineTo" => connect(pen, point(0)),
        "quadraticCurveTo" => {
            let (a, b) = (point(0), point(2));
            if pen.is_empty() {
                pen.move_to(a.x, a.y)
            }
            pen.quad_to(a.x, a.y, b.x, b.y);
        }
        "bezierCurveTo" => {
            let (a, b, c) = (point(0), point(2), point(4));
            if pen.is_empty() {
                pen.move_to(a.x, a.y)
            }
            pen.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y);
        }
        "rect" => {
            // 有向矩形允许在非零环绕填充中反向挖孔
            let (x, y, w, h) = (n(args, 0), n(args, 1), n(args, 2), n(args, 3));
            let start = point(0);
            pen.move_to(start.x, start.y);
            for (x, y) in [(x + w, y), (x + w, y + h), (x, y + h)] {
                let p = mapped(ts, x, y);
                pen.line_to(p.x, p.y);
            }
            pen.close();
            pen.move_to(start.x, start.y);
        }
        "roundRect" => rounded(pen, ts, args),
        "arcTo" => arc_to(pen, ts, args),
        "arc" => {
            let r = n(args, 2).abs();
            ellipse(pen, ts, Point::from_xy(n(args, 0), n(args, 1)), Point::from_xy(r, r), 0., (n(args, 3), n(args, 4)), at(5));
        }
        "ellipse" => ellipse(
            pen,
            ts,
            Point::from_xy(n(args, 0), n(args, 1)),
            Point::from_xy(n(args, 2).abs(), n(args, 3).abs()),
            n(args, 4),
            (n(args, 5), n(args, 6)),
            at(7),
        ),
        _ => {}
    }
}

// 每个子路径有自己的起点。`addPath` 的局部矩阵先于绘制时的上下文矩阵生效
pub(super) fn path2d(steps: &[Value], mut ts: Transform, budget: &mut usize) -> Result<Option<Path>> {
    *budget = budget.checked_sub(steps.len()).context("too many drawing commands")?;
    let mut pen = PathBuilder::new();
    let mut stack = Vec::new();
    for step in steps {
        let (op, args) = step.as_array().and_then(|s| s.split_first()).context("invalid path")?;
        match op.as_str().context("invalid path")? {
            "svg" => svg::append(&mut pen, ts, args.first().and_then(Value::as_str).context("invalid path")?, budget)?,
            "push" => {
                ensure!(stack.len() < 64, "too many nested paths");
                stack.push((std::mem::take(&mut pen), ts));
                ts = ts.pre_concat(matrix(args));
                check(ts)?;
            }
            "pop" => {
                let (mut parent, previous) = stack.pop().context("invalid path")?;
                let last = pen.last_point();
                if let Some(path) = pen.finish() {
                    for segment in path.segments() {
                        match segment {
                            PathSegment::MoveTo(p) => parent.move_to(p.x, p.y),
                            PathSegment::LineTo(p) => parent.line_to(p.x, p.y),
                            PathSegment::QuadTo(a, b) => parent.quad_to(a.x, a.y, b.x, b.y),
                            PathSegment::CubicTo(a, b, c) => parent.cubic_to(a.x, a.y, b.x, b.y, c.x, c.y),
                            PathSegment::Close => parent.close(),
                        }
                    }
                } else if let Some(p) = last {
                    parent.move_to(p.x, p.y);
                }
                pen = parent;
                ts = previous;
            }
            op => add(&mut pen, ts, op, args),
        }
    }
    ensure!(stack.is_empty(), "invalid path");
    Ok(pen.finish())
}
