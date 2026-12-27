//! 3D 导演台的透视投影、骨架和实体渲染

use super::motion::Frame;
use serde_json::Value;
use tiny_skia::Pixmap;

mod body;
mod mesh;
mod raster;
pub(super) mod video;

type V = [f32; 3];
type M = [V; 3];

fn vec(v: &Value) -> V {
    std::array::from_fn(|i| v[i].as_f64().unwrap_or_default() as f32)
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, k: f32) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V) -> V {
    mul(a, 1. / dot(a, a).sqrt().max(1e-8))
}
fn transform(m: M, v: V) -> V {
    m.map(|row| dot(row, v))
}

fn rotation([x, y, z]: V) -> M {
    let (b, a) = x.to_radians().sin_cos();
    let (d, c) = y.to_radians().sin_cos();
    let (f, e) = z.to_radians().sin_cos();
    [[c * e, -c * f, d], [a * f + b * e * d, a * e - b * f * d, -b * c], [b * f - a * e * d, b * e + a * f * d, a * c]]
}

fn clip(a: V, b: V) -> V {
    let mut p = add(a, mul(sub(b, a), (NEAR - a[2]) / (b[2] - a[2])));
    p[2] = NEAR;
    p
}

const NEAR: f32 = 0.05;
struct View {
    eye: V,
    axes: M,
    focal: f32,
    width: f32,
    height: f32,
}
impl View {
    fn new(scene: &Value, key: &Value, width: f32, height: f32) -> Self {
        let eye = vec(&key["position"]);
        let forward = unit(sub(vec(&key["target"]), eye));
        let side = cross(forward, [0., 1., 0.]);
        let right = if dot(side, side) < 1e-12 { [1., 0., 0.] } else { unit(side) };
        let axes = [right, cross(right, forward), forward];
        let fov = key["fov"].as_f64().or_else(|| super::active(scene)["fov"].as_f64()).unwrap_or(35.) as f32;
        let focal = (height * 0.5) / (fov.clamp(1., 179.) * 0.5).to_radians().tan();
        Self { eye, axes, focal, width, height }
    }
    fn local(&self, pos: V) -> V {
        transform(self.axes, sub(pos, self.eye))
    }
    fn screen(&self, [x, y, z]: V) -> (f32, f32) {
        (self.width * 0.5 + x * self.focal / z, self.height * 0.5 - y * self.focal / z)
    }
}
pub(super) fn project(scene: &Value, camera_key: &Value, point: V, width: f32, height: f32) -> Option<(f32, f32)> {
    let camera = View::new(scene, camera_key, width, height);
    let local = camera.local(point);
    (local[2] > NEAR).then(|| camera.screen(local))
}

pub(super) fn trails(image: &mut Pixmap, scene: &Value, key: &Value) {
    use super::{active, array, motion};
    use tiny_skia::{LineCap, Paint, PathBuilder, Stroke, Transform};
    let view = View::new(scene, key, image.width() as f32, image.height() as f32);
    let mut line = |color: u32, sample: &dyn Fn(f32) -> V| {
        let mut path = PathBuilder::new();
        let mut visible = false;
        for i in 0..=64 {
            let local = view.local(sample(i as f32 / 64.));
            if local[2] <= NEAR {
                visible = false;
                continue;
            }
            let (x, y) = view.screen(local);
            if visible {
                path.line_to(x, y)
            } else {
                path.move_to(x, y)
            }
            visible = true;
        }
        if let Some(path) = path.finish() {
            let [_, r, g, b] = color.to_be_bytes();
            let mut paint = Paint::default();
            paint.set_color_rgba8(r, g, b, 200);
            let stroke = Stroke { width: 2., line_cap: LineCap::Round, ..Default::default() };
            image.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
        }
    };
    let camera = active(scene);
    if array(&camera["keys"]).len() > 1 {
        line(0xc8553d, &|t| vec(&motion::camera_at(camera, t)["position"]));
    }
    for item in array(&scene["items"]) {
        if array(&item["steps"]).is_empty() {
            continue;
        }
        let color = u32::from_str_radix(item["color"].as_str().unwrap_or_default().trim_start_matches('#'), 16).unwrap_or(0xb9b4aa);
        line(color, &|t| {
            let [x, _, z] = motion::position_at(item, t);
            [x, 0.02, z]
        });
    }
}

pub(super) struct World {
    meshes: Vec<mesh::Mesh>,
    marks: Vec<[V; 18]>,
}

impl World {
    pub fn new(scene: &Value, frame: Frame) -> Self {
        let mut meshes = vec![];
        let mut marks = vec![];
        for (i, item) in scene["items"].as_array().into_iter().flatten().take(60).enumerate() {
            let item = frame.item(i, item);
            let text = item["color"].as_str().unwrap_or("#b9b4aa");
            let [_, r, g, b] = u32::from_str_radix(text.trim_start_matches('#'), 16).unwrap_or(0xb9b4aa).to_be_bytes();
            let color = [r as f32, g as f32, b as f32];
            if item["kind"] == "figure" {
                let figure = body::figure(&item);
                meshes.extend(figure.bones.iter().map(|bone| mesh::Mesh::capsule(bone, color)));
                marks.push(figure.marks);
            } else {
                meshes.push(mesh::Mesh::block(&item, color));
            }
        }
        Self { meshes, marks }
    }

    pub fn draw(&mut self, scene: &Value, key: &Value, kind: &str, width: u32, height: u32) -> Pixmap {
        let mut image = Pixmap::new(width.max(1), height.max(1)).unwrap();
        let camera = View::new(scene, key, width as f32, height as f32);
        if kind == "skeleton" {
            body::skeleton(&mut image, &camera, &mut self.marks);
        } else {
            raster::paint(&mut image, &camera, &self.meshes, kind);
        }
        image
    }
}
