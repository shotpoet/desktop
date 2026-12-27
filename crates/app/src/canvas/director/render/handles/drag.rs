//! 约束拖动从按下时的相机射线和变换起算

use super::*;

// 在等价的欧拉角中取靠近起点的一组，动作插值沿连续的角度变化
fn euler(m: M, initial: V) -> [f64; 3] {
    let y = m[0][2].clamp(-1., 1.).asin();
    let (x, z) = if m[0][2].abs() < 0.999999 {
        ((-m[1][2]).atan2(m[2][2]), (-m[0][1]).atan2(m[0][0]))
    } else {
        let z = initial[2].to_radians();
        (m[2][1].atan2(m[1][1]) - y.signum() * z, z)
    };
    let [x, y, z] = [x, y, z].map(f32::to_degrees);
    let delta = |angles: V| -> V { std::array::from_fn(|i| (angles[i] - initial[i] + 180.).rem_euclid(360.) - 180.) };
    let a = delta([x, y, z]);
    let b = delta([x + 180., 180. - y, z + 180.]);
    let result = add(initial, if dot(a, a) <= dot(b, b) { a } else { b });
    result.map(|value| {
        let angle = if value.abs() > 1000. { (value + 180.).rem_euclid(360.) - 180. } else { value };
        f64::from((angle * 10.).round() as i32) / 10.
    })
}

fn turn(axis: V, angle: f32) -> M {
    let (s, c) = angle.sin_cos();
    let [x, y, z] = axis;
    let skew = [[0., -z, y], [z, 0., -x], [-y, x, 0.]];
    std::array::from_fn(|i| std::array::from_fn(|j| BASIS[i][j] * c + skew[i][j] * s + axis[i] * axis[j] * (1. - c)))
}

impl Gizmo {
    fn plane(&self, normal: V, cursor: XY) -> Option<V> {
        let ray = self.ray(cursor);
        let cosine = dot(normal, ray);
        if cosine.abs() < 0.04 {
            return None;
        }
        let distance = dot(normal, sub(self.pivot, self.view.eye)) / cosine;
        (distance > NEAR).then(|| sub(add(self.view.eye, mul(ray, distance)), self.pivot))
    }

    fn along(&self, axis: V, cursor: XY) -> Option<f32> {
        let ray = self.ray(cursor);
        let cosine = dot(axis, ray);
        let denom = 1. - cosine * cosine;
        let delta = sub(self.view.eye, self.pivot);
        (denom > 0.01).then(|| (dot(axis, delta) - dot(ray, delta) * cosine) / denom)
    }

    fn screen_delta(&self, from: XY, to: XY, point: V) -> V {
        let [right, up, _] = self.view.axes;
        let scale = self.view.local(point)[2].max(NEAR) / self.view.focal;
        mul(add(mul(right, to[0] - from[0]), mul(up, from[1] - to[1])), scale)
    }

    pub fn pan(&self, from: XY, to: XY, target: V) -> V {
        self.screen_delta(to, from, target)
    }

    pub fn offset(&self, hit: Hit, from: XY, to: XY) -> V {
        let screen = self.screen_delta(from, to, self.pivot);
        match hit {
            Hit::Axis(i) => {
                let axis = self.axes[i];
                let amount = match (self.along(axis, from), self.along(axis, to)) {
                    (Some(a), Some(b)) => b - a,
                    _ => dot(screen, self.view.axes[1]),
                };
                mul(axis, amount)
            }
            Hit::Plane(i) => {
                let axis = self.axes[i];
                let delta = match (self.plane(axis, from), self.plane(axis, to)) {
                    (Some(a), Some(b)) => sub(b, a),
                    _ => screen,
                };
                sub(delta, mul(axis, dot(delta, axis)))
            }
            _ => screen,
        }
    }

    pub fn scale(&self, hit: Hit, from: XY, to: XY, initial: V, uniform: bool) -> V {
        let delta = self.offset(hit, from, to);
        let ratio = |i| 1. + dot(delta, self.axes[i]) / self.span;
        let amount = match hit {
            Hit::Axis(i) => ratio(i),
            Hit::Plane(i) => (ratio((i + 1) % 3) + ratio((i + 2) % 3)) * 0.5,
            _ => ((to[0] - from[0] + from[1] - to[1]) * 0.009).exp(),
        };
        if uniform {
            let height = ((initial[1] * amount).clamp(0.3, 4.) * 100.).round() / 100.;
            return [height; 3];
        }
        std::array::from_fn(|i| {
            let factor = match hit {
                Hit::Axis(k) if k != i => return initial[i],
                Hit::Plane(k) if k == i => return initial[i],
                Hit::Plane(_) => ratio(i),
                _ => amount,
            };
            ((initial[i] * factor).abs().clamp(0.02, 100.) * 100.).round() / 100.
        })
    }

    pub fn rotated(&self, hit: Hit, from: XY, to: XY, initial: V) -> [f64; 3] {
        let facing = unit(sub(self.view.eye, self.pivot));
        let axis = match hit {
            Hit::Axis(i) => self.axes[i],
            _ => facing,
        };
        let angle = match (self.plane(axis, from), self.plane(axis, to)) {
            (Some(a), Some(b)) if dot(a, a) > 1e-6 && dot(b, b) > 1e-6 && dot(axis, facing).abs() > 0.1 => {
                dot(axis, cross(a, b)).atan2(dot(a, b))
            }
            _ => {
                let delta = self.screen_delta(from, to, self.pivot);
                let tangent = cross(axis, facing);
                let tangent = if dot(tangent, tangent) < 1e-6 { self.view.axes[0] } else { unit(tangent) };
                dot(tangent, delta) / self.span
            }
        };
        let before = rotation(initial);
        if self.mode == Mode::Joint {
            euler(body::compose(before, turn(transform(self.axes, axis), angle)), initial)
        } else {
            euler(body::compose(turn(axis, angle), before), initial)
        }
    }
}
