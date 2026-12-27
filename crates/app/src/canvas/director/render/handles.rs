//! 三维操作手柄。绘制与指针命中使用相同的透视投影

use super::super::{Mode, Studio, array, aspect, camera_index, scene};
use super::*;
use std::f32::consts::TAU;

mod drag;
mod pick;

const BASIS: M = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
pub type XY = [f32; 2];

#[derive(Clone, Copy, PartialEq)]
pub enum Hit {
    Axis(usize),
    Plane(usize),
    Center,
    Camera(usize, usize, bool),
}

pub struct Line {
    pub points: Vec<XY>,
    pub hit: Hit,
    pub width: f32,
    pub filled: bool,
}

impl Line {
    fn path(hit: Hit, points: impl Into<Vec<XY>>, width: f32) -> Self {
        Self { hit, points: points.into(), width, filled: false }
    }

    fn polygon(hit: Hit, points: impl Into<Vec<XY>>) -> Self {
        Self { hit, points: points.into(), width: 1., filled: true }
    }

    fn square(hit: Hit, [x, y]: XY, r: f32) -> Self {
        Self::polygon(hit, [[x - r, y - r], [x + r, y - r], [x + r, y + r], [x - r, y + r]])
    }
}

#[derive(Clone, Copy)]
pub struct Gizmo {
    view: View,
    pivot: V,
    axes: M,
    span: f32,
    mode: Mode,
}

impl Gizmo {
    pub fn new(d: &Studio, width: f32, height: f32) -> Self {
        let mut key = d.view_key().clone();
        if d.free {
            key["fov"] = 45.into();
        }
        let view = View::new(&d.scene, &key, width, height);
        let mut pivot = vec(&key["target"]);
        let mut axes = BASIS;
        if let Some(i) = d.item {
            let item = d.still().item(i, &d.scene["items"][i]);
            pivot = vec(&item["position"]);
            if d.mode == Mode::Joint {
                let joint = scene::JOINTS.iter().position(|&j| j == d.joint).unwrap_or_default();
                let (point, frame) = body::figure(&item).joints[joint];
                pivot = point;
                axes = BASIS.map(|axis| transform(frame, axis));
            } else if d.mode == Mode::Scale {
                let rotation = rotation(vec(&item["rotation"]));
                axes = BASIS.map(|axis| transform(rotation, axis));
            }
        } else if d.mode == Mode::Camera && d.free {
            pivot = vec(&d.current()[d.camera_field()]);
        }
        let span = (height * 0.19).clamp(36., 78.) * view.local(pivot)[2].max(NEAR) / view.focal;
        Self { view, pivot, axes, span, mode: d.mode }
    }

    fn project(&self, point: V) -> Option<XY> {
        let local = self.view.local(point);
        if local[2] <= NEAR {
            return None;
        }
        let (x, y) = self.view.screen(local);
        Some([x, y])
    }

    fn ray(&self, [x, y]: XY) -> V {
        let [right, up, forward] = self.view.axes;
        let dx = (x - self.view.width * 0.5) / self.view.focal;
        let dy = (self.view.height * 0.5 - y) / self.view.focal;
        unit(add(forward, add(mul(right, dx), mul(up, dy))))
    }

    fn camera_marks(&self, d: &Studio, lines: &mut Vec<Line>) {
        let active = camera_index(&d.scene);
        for (i, camera) in array(&d.scene["cameras"]).iter().enumerate() {
            for (n, key) in array(&camera["keys"]).iter().enumerate() {
                if i != active && n > 0 {
                    break;
                }
                let position = vec(&key["position"]);
                let offset = sub(position, self.view.eye);
                let Some([x, y]) = self.project(position).filter(|_| dot(offset, offset) > 0.36) else { continue };
                let hit = Hit::Camera(i, n, false);
                if n == 0 {
                    lines.push(Line::polygon(hit, [[x - 9., y - 5.], [x + 3., y - 5.], [x + 3., y + 5.], [x - 9., y + 5.]]));
                    lines.push(Line::polygon(hit, [[x + 4., y - 2.], [x + 9., y - 5.], [x + 9., y + 5.], [x + 4., y + 2.]]));
                } else {
                    lines.push(Line::square(hit, [x, y], 4.));
                }
                if i != active || n != d.shot {
                    continue;
                }
                let lens = View::new(&d.scene, key, aspect(&d.scene), 1.);
                let [right, up, forward] = lens.axes;
                let corners = [[-1., 1.], [1., 1.], [1., -1.], [-1., -1.]].map(|[sx, sy]| {
                    let side = add(mul(right, sx * lens.width), mul(up, sy));
                    self.project(add(position, mul(unit(add(forward, mul(side, 0.5 / lens.focal))), 0.9)))
                });
                for j in 0..4 {
                    if let (Some(a), Some(b)) = (corners[j], corners[(j + 1) % 4]) {
                        lines.push(Line::path(hit, [[x, y], a, b], 1.));
                    }
                }
            }
        }
        if let Some([x, y]) = self.project(vec(&d.current()["target"])) {
            let target = Hit::Camera(active, d.shot, true);
            lines.push(Line::polygon(target, [[x, y - 6.], [x + 6., y], [x, y + 6.], [x - 6., y]]));
        }
    }

    pub fn lines(&self, d: &Studio, editable: bool) -> Vec<Line> {
        let mut lines = Vec::new();
        if d.free {
            self.camera_marks(d, &mut lines);
        }
        if !editable || d.playing.is_some() || (d.item.is_none() && !(d.mode == Mode::Camera && d.free)) {
            return lines;
        }
        let Some(center) = self.project(self.pivot) else { return lines };
        let rotating = matches!(self.mode, Mode::Joint | Mode::Rotate);
        for i in 0..3 {
            let axis = self.axes[i];
            let u = self.axes[(i + 1) % 3];
            let v = self.axes[(i + 2) % 3];
            let plane = |x, y| self.project(add(self.pivot, mul(add(mul(u, x), mul(v, y)), self.span)));
            if rotating {
                let ring = (0..=72)
                    .filter_map(|n| {
                        let (sin, cos) = (TAU * n as f32 / 72.).sin_cos();
                        plane(cos * 0.82, sin * 0.82)
                    })
                    .collect::<Vec<_>>();
                if ring.len() == 73 {
                    lines.push(Line::path(Hit::Axis(i), ring, 2.3));
                }
                continue;
            }
            if dot(axis, unit(sub(self.view.eye, self.pivot))).abs() > 0.18 {
                let corners = [[0.23, 0.23], [0.44, 0.23], [0.44, 0.44], [0.23, 0.44]].map(|[a, b]| plane(a, b));
                if let [Some(a), Some(b), Some(c), Some(e)] = corners {
                    lines.push(Line::polygon(Hit::Plane(i), [a, b, c, e]));
                }
            }
            let Some(end) = self.project(add(self.pivot, mul(axis, self.span))) else { continue };
            let [x, y] = [end[0] - center[0], end[1] - center[1]];
            let length = x.hypot(y);
            if length < 12. {
                continue;
            }
            let hit = Hit::Axis(i);
            lines.push(Line::path(hit, [center, end], 2.5));
            if self.mode == Mode::Scale {
                lines.push(Line::square(hit, end, 4.8));
            } else {
                let wing = |k| [end[0] - (x * 11. + y * k) / length, end[1] - (y * 11. - x * k) / length];
                lines.push(Line::polygon(hit, [end, wing(5.), wing(-5.)]));
            }
        }
        if rotating {
            let radius = self.span * self.view.focal / self.view.local(self.pivot)[2];
            let ring = (0..=72)
                .map(|n| {
                    let (sin, cos) = (TAU * n as f32 / 72.).sin_cos();
                    [center[0] + cos * radius, center[1] + sin * radius]
                })
                .collect::<Vec<_>>();
            lines.push(Line::path(Hit::Center, ring, 1.5));
        }
        lines.push(Line::square(Hit::Center, center, 4.8));
        lines
    }
}
