//! 把随时间变化的取值换成直线相连的关键帧

/// 相邻关键帧的最小间隔（秒）
const STEP: f64 = 1.0 / 240.0;

/// 片段里的一段时间：`from` 为起点相对片段起点的时间，`marks` 为取值方式变化的时刻（相对片段起点）
pub(crate) struct Span {
    pub from: f64,
    pub length: f64,
    pub marks: Vec<f64>,
}

impl Span {
    /// `value` 按相对片段起点的时间取值，结果为（0 到 1 的位置，取值），与原值相差不超过 `tolerance`；不变时只有一个
    pub fn sample(&self, tolerance: f64, value: impl Fn(f64) -> f64) -> Vec<(f64, f64)> {
        let end = self.from + self.length;
        let mut times: Vec<f64> =
            [self.from, end].into_iter().chain(self.marks.iter().copied().filter(|mark| *mark > self.from && *mark < end)).collect();

        times.sort_by(f64::total_cmp);
        times.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

        let mut points = vec![(times[0], value(times[0]))];

        for pair in times.windows(2) {
            divide(pair[0], pair[1], tolerance, &value, &mut points);
        }

        let first = points[0].1;

        if points.iter().all(|(_, found)| (found - first).abs() < 1e-6) {
            points.truncate(1);
        }

        points.into_iter().map(|(time, found)| (((time - self.from) / self.length.max(1e-9)).clamp(0.0, 1.0), found)).collect()
    }
}

/// 直线与原值相差过大时从中间分开
fn divide(a: f64, b: f64, tolerance: f64, value: &impl Fn(f64) -> f64, points: &mut Vec<(f64, f64)>) {
    let (first, last) = (value(a), value(b));
    let straight = [0.25, 0.5, 0.75].iter().all(|share| (value(a + (b - a) * share) - (first + (last - first) * share)).abs() <= tolerance);

    if straight || b - a <= STEP {
        points.push((b, last));
        return;
    }

    let middle = (a + b) / 2.0;

    divide(a, middle, tolerance, value, points);
    divide(middle, b, tolerance, value, points);
}
