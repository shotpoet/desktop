//! 从人形所在的方形区域提取关键点，屏幕坐标还原到原片，世界坐标以米为单位

use super::detector::Detector;
use super::rig::{Body, Landmark};
use std::sync::Arc;
use tract_tflite::prelude::*;

const SIDE: usize = 256;
const CHANNELS: usize = 39;
const HEAT: i32 = 64;

#[derive(Clone, Copy, Debug)]
pub(super) struct Region {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Region {
    pub(super) const FULL: Self = Self { x: 0., y: 0., w: 1., h: 1. };
    fn around(body: &Body) -> Self {
        let extent = |axis: usize| {
            let mut lo = 1f32;
            let mut hi = 0f32;
            for point in body {
                lo = lo.min(point.image[axis]);
                hi = hi.max(point.image[axis]);
            }
            let pad = (hi - lo) * 0.35;
            let start = (lo - pad).clamp(0., 1.);
            (start, (hi + pad).clamp(start, 1.) - start)
        };
        let (x, w) = extent(0);
        let (y, h) = extent(1);
        Self { x, y, w, h }
    }

    pub(super) fn square(self, w: f32, h: f32, padding: f32) -> Self {
        let side = (self.w * w).max(self.h * h) * padding;
        let (width, height) = (side / w, side / h);
        Self { x: self.x + (self.w - width) * 0.5, y: self.y + (self.h - height) * 0.5, w: width, h: height }
    }

    pub(super) fn sample<const SIZE: usize>(self, mask: Region, w: usize, h: usize, rgba: &[u8], low: f32) -> TractResult<Tensor> {
        let mut rgb = vec![low; SIZE * SIZE * 3];
        for y in 0..SIZE {
            let v = self.y + (y as f32 + 0.5) * self.h / SIZE as f32;
            if v < mask.y || v >= mask.y + mask.h {
                continue;
            }
            let b = (v * h as f32 - 0.5).clamp(0., (h - 1) as f32);
            let sy = b.fract();
            let iy = b as usize * w;
            let jy = (b as usize + 1).min(h - 1) * w;
            for x in 0..SIZE {
                let u = self.x + (x as f32 + 0.5) * self.w / SIZE as f32;
                if u < mask.x || u >= mask.x + mask.w {
                    continue;
                }
                let a = (u * w as f32 - 0.5).clamp(0., (w - 1) as f32);
                let sx = a.fract();
                let ix = a as usize;
                let jx = (ix + 1).min(w - 1);
                for k in 0..3 {
                    let sample = |row: usize| {
                        let l = rgba[4 * (row + ix) + k] as f32;
                        let r = rgba[4 * (row + jx) + k] as f32;
                        l + sx * (r - l)
                    };
                    let (lo, hi) = (sample(iy), sample(jy));
                    rgb[3 * (y * SIZE + x) + k] = low + (1. - low) * (lo + sy * (hi - lo)) / 255.;
                }
            }
        }
        Tensor::from_shape(&[1, SIZE, SIZE, 3], &rgb)
    }
}

fn sigmoid(v: f32) -> f32 {
    1. / (1. + (-v).exp())
}

// 以预测点为中心，在热力图的 7×7 邻域内按置信度重算坐标
fn refine(index: usize, xy: [f32; 2], heatmap: &[f32]) -> [f32; 2] {
    let [x, y] = xy.map(|v| (v * HEAT as f32) as i32);
    if !(0..HEAT).contains(&x) || !(0..HEAT).contains(&y) {
        return xy;
    }
    let (mut sx, mut sy, mut total, mut best) = (0., 0., 0., 0f32);
    for row in (y - 3).max(0)..=(y + 3).min(HEAT - 1) {
        for col in (x - 3).max(0)..=(x + 3).min(HEAT - 1) {
            let weight = sigmoid(heatmap[(row * HEAT + col) as usize * CHANNELS + index]);
            best = best.max(weight);
            sx += col as f32 * weight;
            sy += row as f32 * weight;
            total += weight;
        }
    }
    if best >= 0.5 && total > 0. { [sx / HEAT as f32 / total, sy / HEAT as f32 / total] } else { xy }
}

// MediaPipe Pose 的 One Euro 滤波只作用在关键点上，速度越快，保留的当帧位移越多
#[derive(Clone, Copy, Default)]
struct Filter {
    raw: [f32; 5],
    value: [f32; 5],
    velocity: [f32; 5],
    visibility: f32,
}

impl Filter {
    fn update(&mut self, raw: [f32; 5], visibility: f32, dt: f32, scale: [f32; 2], first: bool) -> Landmark {
        if first {
            *self = Self { raw, value: raw, visibility, ..Self::default() };
        } else {
            let alpha = |cutoff| 1. / (1. + 1. / (dt * std::f32::consts::TAU * cutoff));
            for (i, &sample) in raw.iter().enumerate() {
                // 屏幕坐标的速度按人物大小归一化，世界坐标直接使用米每秒
                let (min, beta, unit) = if i < 2 { (0.05, 80., scale[i]) } else { (0.1, 40., 1.) };
                let speed = (sample - self.raw[i]) * unit / dt;
                self.velocity[i] += alpha(1.) * (speed - self.velocity[i]);
                self.value[i] += alpha(min + beta * self.velocity[i].abs()) * (sample - self.value[i]);
            }
            self.visibility += 0.1 * (visibility - self.visibility);
            self.raw = raw;
        }
        let [u, v, x, y, z] = self.value;
        Landmark { image: [u, v], world: [x, y, z], visible: self.visibility >= 0.5 }
    }
}

pub(super) struct Tracker {
    plan: Arc<TypedRunnableModel>,
    region: Option<Region>,
    detector: Option<Detector>,
    dt: f32,
    filters: Option<[Filter; 33]>,
}

impl Tracker {
    pub(super) fn new(mut bytes: &[u8], region: Option<Region>, detector: Option<Detector>, dt: f32) -> TractResult<Self> {
        let mut network = tract_tflite::tflite().model_for_read(&mut bytes)?;
        let outputs = network.output_outlets()?.to_vec();
        network.select_output_outlets(&[outputs[0], outputs[1], outputs[3], outputs[4]])?;
        let plan = network.into_optimized()?.into_runnable()?;
        Ok(Self { plan, region, detector, dt: dt.max(0.001), filters: None })
    }

    fn lost(&mut self) {
        self.filters = None;
        // 框选模式保留最后一次定位，自动模式下一帧重新查找主体
        if self.detector.is_some() {
            self.region = None;
        }
    }

    pub(super) fn read(&mut self, width: u32, height: u32, rgba: &[u8]) -> TractResult<Option<Body>> {
        let initial = self.filters.is_none();
        let (mask, crop) = if let Some(mask) = self.region {
            (mask, mask.square(width as f32, height as f32, if initial { 1.2 } else { 1. }))
        } else if let Some(detector) = &self.detector {
            let Some(crop) = detector.region(width as usize, height as usize, rgba)? else { return Ok(None) };
            (Region::FULL, crop)
        } else {
            return Ok(None);
        };
        let input = crop.sample::<SIDE>(mask, width as usize, height as usize, rgba, 0.)?;
        let values = self.plan.run(tvec!(input.into()))?;
        let score = values[1].try_as_plain_ram()?.as_slice::<f32>()?[0];
        if !score.is_finite() || score < 0.5 {
            self.lost();
            return Ok(None);
        }
        let image = values[0].try_as_plain_ram()?.as_slice::<f32>()?;
        let heatmap = values[2].try_as_plain_ram()?.as_slice::<f32>()?;
        let world = values[3].try_as_plain_ram()?.as_slice::<f32>()?;
        if !image.iter().chain(world).all(|v| v.is_finite()) {
            self.lost();
            return Ok(None);
        }
        let filters = self.filters.get_or_insert([Filter::default(); 33]);
        let body = std::array::from_fn(|i| {
            let [x, y] = refine(i, [image[5 * i] / SIDE as f32, image[5 * i + 1] / SIDE as f32], heatmap);
            let raw = [crop.x + x * crop.w, crop.y + y * crop.h, world[3 * i], world[3 * i + 1], world[3 * i + 2]];
            filters[i].update(raw, sigmoid(image[5 * i + 3]), self.dt, [1. / crop.w, 1. / crop.h], initial)
        });
        let next = Region::around(&body);
        if next.w * (width as f32) < 4. || next.h * (height as f32) < 4. {
            self.lost();
            return Ok(None);
        }
        self.region = Some(next);
        Ok(Some(body))
    }
}
