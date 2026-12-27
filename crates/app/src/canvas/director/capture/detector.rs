//! 定位首帧或重新寻找跟丢的人物，按重叠率合并同一人的候选框

mod graph;

use super::tracker::Region;
use std::sync::Arc;
use tract_tflite::prelude::*;

pub(super) struct Detector(Arc<TypedRunnableModel>);

const SIDE: usize = 224;

// 检测网格依次为 28×28、14×14 和 7×7，每个格点有 2、2、6 个候选框
fn anchor(i: usize) -> [f32; 2] {
    let (n, stride) = match i {
        0..1568 => (i / 2, 8),
        1568..1960 => ((i - 1568) / 2, 16),
        _ => ((i - 1960) / 6, 32),
    };
    let count = SIDE / stride;
    [n % count, n / count].map(|v| (v as f32 + 0.5) * stride as f32)
}

fn bounding(k: &[f32; 12]) -> [f32; 4] {
    [k[0] - k[2] / 2., k[1] - k[3] / 2., k[0] + k[2] / 2., k[1] + k[3] / 2.]
}

fn overlap(a: &[f32; 12], b: &[f32; 12]) -> f32 {
    let [l, t, r, d] = bounding(a);
    let [x, y, z, w] = bounding(b);
    let area = (r.min(z) - l.max(x)).max(0.) * (d.min(w) - t.max(y)).max(0.);
    area / (a[2] * a[3] + b[2] * b[3] - area)
}

impl Detector {
    pub(super) fn new(bytes: &[u8]) -> TractResult<Self> {
        let dense = graph::dense(bytes).ok_or_else(|| anyhow::anyhow!("pose detector"))?;
        let network = tract_tflite::tflite().model_for_read(&mut dense.finished_data())?;
        Ok(Self(network.into_optimized()?.into_runnable()?))
    }

    pub(super) fn region(&self, w: usize, h: usize, rgba: &[u8]) -> TractResult<Option<Region>> {
        let (width, height) = (w as f32, h as f32);
        let full = Region::FULL.square(width, height, 1.);
        let mut best = self.locate(w, h, rgba, full)?;
        // 全幅找不到人物时，沿长边两端各取一个短边大小的正方形
        if best.is_none() && w.max(h) * 4 > w.min(h) * 5 {
            let length = width.min(height);
            let (nx, ny) = (length / width, length / height);
            for end in [0., 1.] {
                let crop = Region { x: (1. - nx) * end, y: (1. - ny) * end, w: nx, h: ny };
                if let Some(candidate) = self.locate(w, h, rgba, crop)?
                    && best.is_none_or(|old| candidate.0 > old.0)
                {
                    best = Some(candidate);
                }
            }
        }
        Ok(best.map(|(_, region)| region))
    }

    fn locate(&self, w: usize, h: usize, rgba: &[u8], crop: Region) -> TractResult<Option<(f32, Region)>> {
        let input = crop.sample::<SIDE>(Region::FULL, w, h, rgba, -1.)?;
        let factor = crop.w * w as f32 / SIDE as f32;
        let (px, py) = (crop.x * w as f32, crop.y * h as f32);
        let result = self.0.run(tvec!(input.into()))?;
        let logits = result[0].try_as_plain_ram()?.as_slice::<f32>()?;
        let scores = result[1].try_as_plain_ram()?.as_slice::<f32>()?;
        let mut candidates = vec![];
        for (i, &logit) in scores.iter().enumerate() {
            if logit < 0. || !logit.is_finite() {
                continue;
            }
            let center = anchor(i);
            let points = std::array::from_fn(|k| logits[i * 12 + k] + if k == 2 || k == 3 { 0. } else { center[k % 2] });
            candidates.push((1. / (1. + (-logit).exp()), points));
        }
        let Some((best, first)) = candidates.iter().max_by(|a, b| a.0.total_cmp(&b.0)) else { return Ok(None) };
        let mut weight = 0.;
        let mut points = [0.; 4];
        for (score, coords) in &candidates {
            if overlap(first, coords) < 0.3 {
                continue;
            }
            for (n, v) in points.iter_mut().enumerate() {
                *v += coords[n + 4] * score;
            }
            weight += score;
        }
        let [x, y, u, v] = points.map(|v| v / weight * factor);
        let radius = (x - u).hypot(y - v);
        let (x, y) = (x + px, y + py);
        if !(0.0..w as f32).contains(&x) || !(0.0..h as f32).contains(&y) || !radius.is_finite() || radius < 4. {
            return Ok(None);
        }
        // 第一个定位点是两髋中心，到第二个定位点的距离是人物半径
        let half = radius * 1.25;
        Ok(Some((*best, Region { x: (x - half) / w as f32, y: (y - half) / h as f32, w: 2. * half / w as f32, h: 2. * half / h as f32 })))
    }
}
