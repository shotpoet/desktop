//! 手柄按屏幕轮廓选择，场景物体按射线与表面交点的深度选择

use super::*;

impl Line {
    fn distance(&self, [x, y]: XY) -> f32 {
        let mut side = 0;
        let mut distance = f32::INFINITY;
        let edges = self.points.len() - usize::from(!self.filled);
        for i in 0..edges {
            let [a, b] = self.points[i];
            let [c, d] = self.points[(i + 1) % self.points.len()];
            let (dx, dy) = (c - a, d - b);
            let u = (((x - a) * dx + (y - b) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0., 1.);
            distance = distance.min((x - a - dx * u).hypot(y - b - dy * u));
            side |= if (x - a) * dy > (y - b) * dx { 1 } else { 2 };
        }
        if self.filled && side != 3 { 0. } else { distance }
    }

    pub fn pick(lines: &[Self], cursor: XY) -> Option<Hit> {
        lines
            .iter()
            .rev()
            .filter_map(|line| {
                let dist = line.distance(cursor);
                let mark = matches!(line.hit, Hit::Camera(..));
                let tolerance = if mark && !line.filled { 2.5 } else { 5. };
                (dist <= tolerance).then_some((line.hit, dist + if mark { 10. } else { 0. }))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(hit, _)| hit)
    }
}

fn triangle(eye: V, ray: V, [a, b, c]: [V; 3]) -> Option<f32> {
    let u = sub(b, a);
    let v = sub(c, a);
    let side = cross(ray, v);
    let det = dot(u, side);
    if det.abs() < 1e-9 {
        return None;
    }
    let delta = sub(eye, a);
    let x = dot(delta, side) / det;
    let normal = cross(delta, u);
    let y = dot(ray, normal) / det;
    let depth = dot(v, normal) / det;
    (x >= 0. && y >= 0. && x + y <= 1. && depth > NEAR).then_some(depth)
}

fn capsule(eye: V, ray: V, bone: &body::Bone) -> Option<f32> {
    let axis = sub(bone.to, bone.from);
    let delta = sub(eye, bone.from);
    let along = dot(ray, axis);
    let factor = ((dot(axis, delta) - dot(ray, delta) * along) / (dot(axis, axis) - along * along).max(1e-8)).clamp(0., 1.);
    let center = sub(mul(axis, factor), delta);
    let depth = dot(center, ray);
    let offset = sub(center, mul(ray, depth));
    let chord = bone.radius * bone.radius - dot(offset, offset);
    (depth > NEAR && chord >= 0.).then(|| depth - chord.sqrt())
}

impl Gizmo {
    pub fn pick_object(&self, d: &Studio, cursor: XY) -> Option<(usize, Option<&'static str>)> {
        let ray = self.ray(cursor);
        let eye = self.view.eye;
        let mut nearest = f32::INFINITY;
        let mut hit = None;
        for (i, item) in array(&d.scene["items"]).iter().enumerate() {
            let item = d.still().item(i, item);
            if item["kind"] == "figure" {
                for bone in body::figure(&item).bones {
                    if let Some(depth) = capsule(eye, ray, &bone)
                        && depth < nearest
                    {
                        nearest = depth;
                        hit = Some((i, Some(bone.joint)));
                    }
                }
            } else {
                let mesh = mesh::Mesh::block(&item, [0.; 3]);
                for face in mesh.faces {
                    if let Some(depth) = triangle(eye, ray, face.map(|index| mesh.vertices[index].position))
                        && depth < nearest
                    {
                        nearest = depth;
                        hit = Some((i, None));
                    }
                }
            }
        }
        hit
    }
}
