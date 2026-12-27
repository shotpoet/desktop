//! 路径各段使用追加时的坐标变换，圆弧按不超过四分之一圈的三次曲线连接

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
    let Some(rect) = rectangle(args) else { return };
    let (l, t, r, b) = (rect.left(), rect.top(), rect.right(), rect.bottom());
    let values = args.get(4).and_then(Value::as_array);
    let radius = |index: usize| {
        let v = if let Some(values) = values {
            let idx = match values.len() {
                1 => 0,
                2 => index % 2,
                3 if index == 3 => 1,
                _ => index,
            };
            n(values, idx)
        } else {
            n(args, 4)
        };
        v.clamp(0., rect.width().min(rect.height()) * 0.5)
    };
    let p = mapped(ts, l + radius(0), t);
    pen.move_to(p.x, p.y);
    for (i, x, y, start) in [(1, r, t, -1.), (2, r, b, 0.), (3, l, b, 1.), (0, l, t, 2.)] {
        let v = radius(i);
        let center = Point::from_xy(if x == r { r - v } else { l + v }, if y == t { t + v } else { b - v });
        ellipse(pen, ts, center, Point::from_xy(v, v), 0., (start * FRAC_PI_2, (start + 1.) * FRAC_PI_2), false);
    }
    pen.close();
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
            if let Some(p) = rectangle(args).and_then(|r| PathBuilder::from_rect(r).transform(ts)) {
                pen.push_path(&p);
            }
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
