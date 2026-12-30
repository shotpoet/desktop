//! 人形使用两端为半球的骨段。几何体底面中心为原点，缩放时法线按逆转置矩阵变换

use super::*;
use std::f32::consts::{FRAC_PI_2, TAU};

pub(super) const SUN: V = [0.346, 0.780, 0.520];

pub(super) struct Vertex {
    pub position: V,
    pub normal: V,
    pub ambient: f32,
    pub sun: f32,
}

pub(super) struct Mesh {
    pub vertices: Vec<Vertex>,
    pub faces: Vec<[usize; 3]>,
    pub color: V,
}

fn vertex(position: V, normal: V) -> Vertex {
    Vertex { position, normal, ambient: 0.68 + 0.06 * normal[1], sun: 0.35 * dot(normal, SUN).max(0.) }
}

impl Mesh {
    fn new(color: V) -> Self {
        Self { vertices: vec![], faces: vec![], color }
    }

    fn surface(&mut self, segments: usize, rows: usize, at: impl Fn(usize, f32, f32) -> Vertex) {
        let first = self.vertices.len();
        for i in 0..segments {
            let (z, x) = (TAU * i as f32 / segments as f32).sin_cos();
            for j in 0..rows {
                let a = first + i * rows + j;
                let b = first + ((i + 1) % segments) * rows + j;
                self.vertices.push(at(j, x, z));
                if j > 0 {
                    self.faces.push([a - 1, a, b - 1]);
                    self.faces.push([b - 1, a, b]);
                }
            }
        }
    }

    pub fn capsule(bone: &body::Bone, color: V) -> Self {
        let mut mesh = Self::new(if bone.skin { color.map(|c| 0.78 * c + 0.22 * 255.) } else { color });
        let up = unit(sub(bone.to, bone.from));
        let side = unit(cross(up, if up[2].abs() < 0.95 { [0., 0., 1.] } else { [1., 0., 0.] }));
        let front = cross(side, up);
        const N: usize = 5;
        let caps: [(f32, f32); 2 * (N + 1)] = std::array::from_fn(|i| {
            let theta = if i <= N { i as f32 - N as f32 } else { (i - N - 1) as f32 };
            (FRAC_PI_2 * theta / N as f32).sin_cos()
        });
        mesh.surface(16, caps.len(), |i, x, z| {
            let (y, r) = caps[i];
            let normal = add(mul(up, y), add(mul(side, x * r), mul(front, z * r)));
            vertex(add(if i <= N { bone.from } else { bone.to }, mul(normal, bone.radius)), normal)
        });
        mesh
    }

    pub fn block(item: &Value, color: V) -> Self {
        let mut mesh = Self::new(color);
        let orientation = rotation(vec(&item["rotation"]));
        let scale = vec(&item["scale"]).map(|s| s.max(0.001));
        let origin = vec(&item["position"]);
        let corner = |point: V, normal: V| {
            let pos = std::array::from_fn(|i| point[i] * scale[i]);
            let norm = std::array::from_fn(|i| normal[i] / scale[i]);
            vertex(add(origin, transform(orientation, pos)), unit(transform(orientation, norm)))
        };
        match item["kind"].as_str().unwrap_or_default() {
            "sphere" => {
                let rows: [(f32, f32); 21] = std::array::from_fn(|j| ((j as f32 / 10. - 1.) * FRAC_PI_2).sin_cos());
                mesh.surface(32, rows.len(), |i, x, z| {
                    let (y, r) = rows[i];
                    let n = [x * r, y, z * r];
                    corner(add(mul(n, 0.5), [0., 0.5, 0.]), n)
                });
            }
            kind @ ("cone" | "cylinder") => {
                let cone = kind == "cone";
                mesh.surface(40, if cone { 4 } else { 6 }, |i, x, z| {
                    let side = [x, if cone { 0.5 } else { 0. }, z];
                    let lower = [x * 0.5, 0., z * 0.5];
                    let upper = if cone { [0., 1., 0.] } else { [x * 0.5, 1., z * 0.5] };
                    match i {
                        0 => corner([0.; 3], [0., -1., 0.]),
                        1 => corner(lower, [0., -1., 0.]),
                        2 => corner(lower, side),
                        3 => corner(upper, side),
                        4 => corner(upper, [0., 1., 0.]),
                        _ => corner([0., 1., 0.], [0., 1., 0.]),
                    }
                });
            }
            _ => {
                for axis in 0..3 {
                    for sign in [-1., 1.] {
                        let mut n = [0.; 3];
                        n[axis] = sign;
                        let a = mesh.vertices.len();
                        for (x, y) in [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)] {
                            let mut p = mul(n, 0.5);
                            p[(axis + 1) % 3] = x;
                            p[(axis + 2) % 3] = y * sign;
                            p[1] += 0.5;
                            mesh.vertices.push(corner(p, n));
                        }
                        mesh.faces.extend([[a, a + 1, a + 2], [a, a + 2, a + 3]]);
                    }
                }
            }
        }
        mesh
    }
}
