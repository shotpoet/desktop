//! 投影后按逆深度逐像素遮挡，三角形跨越近平面时先裁剪

use super::mesh::{Mesh, Vertex};
use super::shadow::Shadow;
use super::*;
use tiny_skia::{FillRule, Paint, PathBuilder, PremultipliedColorU8 as Pixel, Transform};

#[derive(Copy, Clone)]
struct Point {
    x: f32,
    y: f32,
    inverse: f32,
    ambient: f32,
    sun: f32,
    // 深度图里的位置，已乘以逆深度
    shade: V,
}

fn pixel([r, g, b]: V) -> Pixel {
    Pixel::from_rgba(r as u8, g as u8, b as u8, 255).unwrap()
}

struct Target<'a> {
    image: &'a mut Pixmap,
    depth: Vec<f32>,
    range: Option<(f32, f32)>,
    shadow: &'a Shadow,
}

fn gray((near, far): (f32, f32), depth: f32) -> Pixel {
    let value = 255. * (far - depth) / (far - near);
    pixel([value; 3])
}

fn ground(view: &View, y: f32) -> f32 {
    let down = view.axes[2][1] + view.axes[1][1] * (view.height * 0.5 - y) / view.focal;
    if view.eye[1] > 0. && down < 0. { -view.eye[1] / down } else { f32::INFINITY }
}

impl Target<'_> {
    fn floor(&mut self, view: &View) {
        let width = self.image.width() as usize;
        for (i, row) in self.image.pixels_mut().chunks_exact_mut(width).enumerate() {
            let depth = ground(view, i as f32 + 0.5);
            let rgba = if let Some(range) = self.range {
                gray(range, depth)
            } else {
                let factor = ((depth - 18.) / 42.).clamp(0., 1.);
                pixel([214. + 16. * factor, 209. + 17. * factor, 198. + 19. * factor])
            };
            row.fill(rgba);
            self.depth[i * width..(i + 1) * width].fill(if depth > NEAR { 1. / depth } else { 0. });
        }
    }

    fn triangle(&mut self, vertices: [Point; 3], color: V) {
        let [a, b, c] = vertices;
        let width = self.image.width() as usize;
        let height = self.image.height() as usize;
        let x0 = (a.x.min(b.x).min(c.x) + 0.5) as usize;
        let x1 = ((a.x.max(b.x).max(c.x) + 0.5) as usize).min(width);
        let y0 = (a.y.min(b.y).min(c.y) + 0.5) as usize;
        let y1 = ((a.y.max(b.y).max(c.y) + 0.5) as usize).min(height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let u = b.x - a.x;
        let v = b.y - a.y;
        let r = c.x - a.x;
        let s = c.y - a.y;
        let area = u * s - v * r;
        if area.abs() < 1e-7 {
            return;
        }
        let dx = x0 as f32 + 0.5 - a.x;
        let (du, dv) = (s / area, -v / area);
        let pixels = self.image.pixels_mut();
        for y in y0..y1 {
            let dy = y as f32 + 0.5 - a.y;
            let mut q = (dx * s - dy * r) / area;
            let mut w = (dy * u - dx * v) / area;
            for index in (y * width + x0)..(y * width + x1) {
                if q >= -0.0001 && w >= -0.0001 && q + w <= 1.0001 {
                    let inv = a.inverse + q * (b.inverse - a.inverse) + w * (c.inverse - a.inverse);
                    if inv > self.depth[index] {
                        self.depth[index] = inv;
                        pixels[index] = if let Some(range) = self.range {
                            gray(range, 1. / inv)
                        } else {
                            let blend = |a: f32, b: f32, c: f32| a + q * (b - a) + w * (c - a);
                            let mut light = blend(a.ambient, b.ambient, c.ambient);
                            let sun = blend(a.sun, b.sun, c.sun);
                            if sun > 0. {
                                let at = std::array::from_fn(|i| blend(a.shade[i], b.shade[i], c.shade[i]) / inv);
                                light += sun * self.shadow.light(at);
                            }
                            pixel(mul(color, light))
                        };
                    }
                }
                q += du;
                w += dv;
            }
        }
    }

    fn object(&mut self, mesh: &Mesh, view: &View, white: bool) {
        let point = |v: V, vertex: &Vertex| {
            let (x, y) = view.screen(v);
            let inverse = 1. / v[2];
            Point { x, y, inverse, ambient: vertex.ambient, sun: vertex.sun, shade: mul(self.shadow.locate(vertex), inverse) }
        };
        let vertices: Vec<_> = mesh
            .vertices
            .iter()
            .map(|p| {
                let v = view.local(p.position);
                (v, point(v, p))
            })
            .collect();
        let between = |a: usize, b: usize, k: f32| {
            let [a, b] = [a, b].map(|i| &mesh.vertices[i]);
            let mix = |a: f32, b: f32| a + k * (b - a);
            let blend = |a: V, b: V| add(a, mul(sub(b, a), k));
            Vertex {
                position: blend(a.position, b.position),
                normal: blend(a.normal, b.normal),
                ambient: mix(a.ambient, b.ambient),
                sun: mix(a.sun, b.sun),
            }
        };
        let color = if white { [242.; 3] } else { mesh.color };
        for face in &mesh.faces {
            let [(a, pa), (b, pb), (c, pc)] = face.map(|i| vertices[i]);
            if a[2] > NEAR && b[2] > NEAR && c[2] > NEAR {
                self.triangle([pa, pb, pc], color);
                continue;
            }
            if a[2] <= NEAR && b[2] <= NEAR && c[2] <= NEAR {
                continue;
            }
            let mut clipped = [pa; 4];
            let mut len = 0;
            for (from, to) in [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])] {
                let ((p, start), (q, _)) = (vertices[from], vertices[to]);
                if p[2] > NEAR {
                    clipped[len] = start;
                    len += 1
                }
                if (p[2] > NEAR) != (q[2] > NEAR) {
                    clipped[len] = point(clip(p, q), &between(from, to, (NEAR - p[2]) / (q[2] - p[2])));
                    len += 1;
                }
            }
            for i in 2..len {
                self.triangle([clipped[0], clipped[i - 1], clipped[i]], color);
            }
        }
    }
}

// 平行光照向地板，凸几何体的阴影取顶点投影的凸包
fn shadows(image: &mut Pixmap, view: &View, meshes: &[Mesh]) {
    if view.eye[1] <= 0. {
        return;
    }
    let mut path = PathBuilder::new();
    type XY = (f32, f32);
    let ccw = |a: XY, b: XY, c: XY| (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
    for mesh in meshes {
        let mut points: Vec<_> = mesh
            .vertices
            .iter()
            .filter_map(|v| {
                let [x, y, z] = v.position;
                let local = view.local([x - y * 4. / 9., 0., z - y * 6. / 9.]);
                (local[2] > NEAR).then(|| view.screen(local))
            })
            .collect();
        points.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let mut hull = Vec::new();
        for _ in 0..2 {
            let first = hull.len();
            for &point in &points {
                while hull.len() >= first + 2 && ccw(hull[hull.len() - 2], hull[hull.len() - 1], point) <= 0. {
                    hull.pop();
                }
                hull.push(point);
            }
            hull.pop();
            points.reverse();
        }
        if hull.len() < 3 {
            continue;
        }
        path.move_to(hull[0].0, hull[0].1);
        for (x, y) in hull.into_iter().skip(1) {
            path.line_to(x, y);
        }
        path.close();
    }
    if let Some(shadow) = path.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(50, 44, 40, 54);
        image.fill_path(&shadow, &paint, FillRule::Winding, Transform::identity(), None);
    }
}

fn grid(image: &mut Pixmap, view: &View) {
    let mut grid = PathBuilder::new();
    for i in -20..=20 {
        for x in [true, false] {
            let mut ends = [-20., 20.].map(|t| view.local(if x { [t, 0.002, i as f32] } else { [i as f32, 0.002, t] }));
            if ends[0][2] <= NEAR && ends[1][2] <= NEAR {
                continue;
            }
            for n in 0..2 {
                if ends[n][2] <= NEAR {
                    ends[n] = clip(ends[n], ends[1 - n]);
                }
            }
            let [(x, y), (u, v)] = ends.map(|point| view.screen(point));
            grid.move_to(x, y);
            grid.line_to(u, v);
        }
    }
    if let Some(path) = grid.finish() {
        let mut paint = Paint::default();
        paint.set_color_rgba8(194, 188, 174, 215);
        image.stroke_path(&path, &paint, &tiny_skia::Stroke::default(), Transform::identity(), None);
    }
}

pub(super) fn paint(image: &mut Pixmap, view: &View, meshes: &[Mesh], shadow: &Shadow, kind: &str) {
    let range = if kind == "depth" {
        let mut near = ground(view, view.height);
        let mut far = 0f32;
        for item in meshes.iter().flat_map(|m| m.vertices.iter()) {
            let depth = view.local(item.position)[2];
            if depth > NEAR {
                near = near.min(depth);
                far = far.max(depth);
            }
        }
        if !near.is_finite() {
            near = 0.5
        }
        Some((near, near + 1.6 * (far - near).max(0.) + 1.5))
    } else {
        None
    };
    let depth = vec![0.; image.pixels().len()];
    let mut target = Target { image, depth, range, shadow };
    target.floor(view);
    if kind == "free" {
        grid(target.image, view);
    }
    if range.is_none() {
        shadows(target.image, view, meshes)
    }
    for mesh in meshes {
        target.object(mesh, view, kind == "white");
    }
}
