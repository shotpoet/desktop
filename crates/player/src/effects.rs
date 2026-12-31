//! 画面效果：转场形状、模糊背景与逐层调色，取值与网站合成器一致，导出（`shotpoet-exporter`）用同样的形状。
//! 转场作用于两幅不透明的整幅画面；叠加画面的入场与出场折算成位移、放大、不透明度与遮罩，直接画在下层上

use shotpoet_editor::{Grade, TransitionKind};

use crate::{compositor::Canvas, frame::Frame};

/// 划像与圆形边缘的过渡带，为画面宽度（划像）或高度（圆形）的比例
const SOFT: f64 = 0.02;
/// 缩放转场结束时放大的比例
const ZOOM: f64 = 0.6;
/// 模糊背景的尺寸为画面的几分之一，与每边最少的像素数
const SHRINK: f64 = 12.0;
const SMALL_EDGE: f64 = 8.0;
/// 模糊的权重：中心与两侧各 4 个像素
const BLUR: [f32; 5] = [0.227, 0.195, 0.122, 0.054, 0.016];
/// 处理的字节数超过这么多时分给几个线程
const PARALLEL_BYTES: usize = 1 << 20;
const MAX_THREADS: usize = 4;

/// 按行处理像素，`work` 收到行号与这一行；画面大时分给几个线程
pub(crate) fn rows(data: &mut [u8], stride: usize, work: impl Fn(usize, &mut [u8]) + Sync) {
    let count = data.len() / stride.max(1);
    let threads = if data.len() < PARALLEL_BYTES {
        1
    } else {
        std::thread::available_parallelism().map_or(1, |cores| cores.get().min(MAX_THREADS)).min(count.max(1))
    };
    let run = |first: usize, band: &mut [u8]| band.chunks_exact_mut(stride).enumerate().for_each(|(index, row)| work(first + index, row));

    if threads <= 1 {
        return run(0, data);
    }

    let height = count.div_ceil(threads);

    std::thread::scope(|scope| {
        for (index, band) in data.chunks_mut(height * stride).enumerate() {
            let run = &run;

            scope.spawn(move || run(index * height, band));
        }
    });
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}

/// 0 到 1 的比例换成 0 到 256 的整数权重
fn weight(value: f64) -> u32 {
    (value.clamp(0.0, 1.0) * 256.0).round() as u32
}

fn blend(a: u8, b: u8, weight: u32) -> u8 {
    ((u32::from(a) * (256 - weight) + u32::from(b) * weight + 128) >> 8) as u8
}

fn mix(out: &mut [u8], a: &[u8], b: &[u8], weight: u32) {
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out = blend(*a, *b, weight);
    }
}

fn line(picture: &[u8], stride: usize, y: usize) -> &[u8] {
    &picture[y * stride..(y + 1) * stride]
}

/// 由 `a` 过渡到 `b`，`progress` 为 0 到 1；两幅画面不透明，尺寸都是 `size`
pub(crate) fn transition(kind: TransitionKind, progress: f64, size: (u32, u32), a: &[u8], b: &[u8]) -> Vec<u8> {
    let p = progress.clamp(0.0, 1.0);
    let (width, height) = (size.0 as usize, size.1 as usize);
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let stride = width * 4;
    let mut data = vec![0; stride * height];

    match kind {
        TransitionKind::Fade => {
            let amount = weight(p);

            rows(&mut data, stride, |y, out| mix(out, line(a, stride, y), line(b, stride, y), amount));
        }
        TransitionKind::Black | TransitionKind::White => {
            let middle = if kind == TransitionKind::White { 255 } else { 0 };
            let (source, amount) = if p < 0.5 { (a, weight(1.0 - p * 2.0)) } else { (b, weight(p * 2.0 - 1.0)) };

            rows(&mut data, stride, |y, out| {
                for (out, source) in out.as_chunks_mut::<4>().0.iter_mut().zip(line(source, stride, y).as_chunks::<4>().0) {
                    *out = [blend(middle, source[0], amount), blend(middle, source[1], amount), blend(middle, source[2], amount), 255];
                }
            });
        }
        TransitionKind::SlideLeft | TransitionKind::SlideRight => {
            // 左侧的画面从 `skip` 列开始，占到 `edge` 列
            let shift = ((p * w).round() as usize).min(width);
            let (left, right, skip) = if kind == TransitionKind::SlideLeft { (a, b, shift) } else { (b, a, width - shift) };
            let edge = (width - skip) * 4;

            rows(&mut data, stride, |y, out| {
                out[..edge].copy_from_slice(&line(left, stride, y)[skip * 4..]);
                out[edge..].copy_from_slice(&line(right, stride, y)[..skip * 4]);
            });
        }
        TransitionKind::SlideUp | TransitionKind::SlideDown => {
            let shift = ((p * h).round() as usize).min(height);
            let (top, bottom, skip) = if kind == TransitionKind::SlideUp { (a, b, shift) } else { (b, a, height - shift) };

            rows(&mut data, stride, |y, out| {
                out.copy_from_slice(if y + skip < height { line(top, stride, y + skip) } else { line(bottom, stride, y + skip - height) });
            });
        }
        TransitionKind::WipeLeft | TransitionKind::WipeRight | TransitionKind::Circle => {
            let mask = Mask::of(kind, p, true, w, h);

            rows(&mut data, stride, |y, out| {
                let (a, b) = (line(a, stride, y).as_chunks::<4>().0, line(b, stride, y).as_chunks::<4>().0);

                for (x, out) in out.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                    *out = match weight(f64::from(mask.at(x, y))) {
                        0 => a[x],
                        256 => b[x],
                        amount => std::array::from_fn(|index| blend(a[x][index], b[x][index], amount)),
                    };
                }
            });
        }
        TransitionKind::Zoom => {
            let (scale, amount) = (1.0 + ZOOM * p, weight(smoothstep(0.0, 1.0, p)));
            // 目标像素在放大前的画面里的位置：相邻两个像素与后一个的权重
            let locate = |index: usize, size: f64| {
                let at = ((0.5 + ((index as f64 + 0.5) / size - 0.5) / scale) * size - 0.5).clamp(0.0, size - 1.0);
                let first = at.floor();

                (first as usize, (first as usize + 1).min(size as usize - 1), weight(at - first))
            };
            let columns: Vec<(usize, usize, u32)> = (0..width).map(|x| locate(x, w)).collect();

            rows(&mut data, stride, |y, out| {
                let (first, second, down) = locate(y, h);
                let (top, bottom) = (line(a, stride, first).as_chunks::<4>().0, line(a, stride, second).as_chunks::<4>().0);

                for ((out, &(left, right, across)), b) in
                    out.as_chunks_mut::<4>().0.iter_mut().zip(&columns).zip(line(b, stride, y).as_chunks::<4>().0)
                {
                    *out = std::array::from_fn(|index| {
                        let above = blend(top[left][index], top[right][index], across);
                        let below = blend(bottom[left][index], bottom[right][index], across);

                        blend(blend(above, below, down), b[index], amount)
                    });
                }
            });
        }
    }

    data
}

/// 按画布位置决定后一幅画面（或正在进出的叠加画面）露出多少
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Mask {
    /// 竖直边界两侧：`center`、`half` 为像素，`right` 为右侧露出
    Side { center: f64, half: f64, right: bool },
    /// 圆形：`x`、`y` 为圆心，`inside` 为圆内露出
    Circle { x: f64, y: f64, radius: f64, half: f64, inside: bool },
}

impl Mask {
    /// `second` 为露出转场的后一幅，否则为前一幅
    fn of(kind: TransitionKind, p: f64, second: bool, width: f64, height: f64) -> Mask {
        match kind {
            TransitionKind::WipeLeft => Mask::Side { center: (1.0 - p) * width, half: SOFT * width, right: second },
            TransitionKind::WipeRight => Mask::Side { center: p * width, half: SOFT * width, right: !second },
            _ => {
                Mask::Circle { x: width / 2.0, y: height / 2.0, radius: p * width.hypot(height) / 2.0, half: SOFT * height, inside: second }
            }
        }
    }

    pub(crate) fn at(&self, x: usize, y: usize) -> f32 {
        let (x, y) = (x as f64 + 0.5, y as f64 + 0.5);
        let (outside, beyond) = match *self {
            Mask::Side { center, half, right } => (smoothstep(center - half, center + half, x), right),
            Mask::Circle { x: cx, y: cy, radius, half, inside } => {
                let square = (x - cx) * (x - cx) + (y - cy) * (y - cy);
                let (near, far) = (radius - half, radius + half);
                // 只在边缘的过渡带里开方
                let outside = if near > 0.0 && square <= near * near {
                    0.0
                } else if square >= far * far {
                    1.0
                } else {
                    smoothstep(near, far, square.sqrt())
                };

                (outside, !inside)
            }
        };

        (if beyond { outside } else { 1.0 - outside }) as f32
    }
}

/// 叠加画面入场或出场中的一刻：相对原位置的位移（像素）、以画布中心为原点的放大、不透明度与遮罩
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Entrance {
    pub dx: f64,
    pub dy: f64,
    pub zoom: f64,
    pub opacity: f64,
    pub mask: Option<Mask>,
}

impl Entrance {
    /// `progress` 为这段转场进行到的比例，另一侧是透明的空白
    pub(crate) fn of(kind: TransitionKind, progress: f64, entering: bool, width: f64, height: f64) -> Entrance {
        // 反向播放时画面与空白互换先后
        let reversed = kind.reversed(entering);
        let second = entering != reversed;
        let p = if reversed { 1.0 - progress } else { progress };
        let mut entrance = Entrance { dx: 0.0, dy: 0.0, zoom: 1.0, opacity: 1.0, mask: None };
        // 滑动时后一幅从一侧进来，前一幅往另一侧离开
        let slide = if second { 1.0 - p } else { -p };

        match kind {
            TransitionKind::Fade | TransitionKind::Black | TransitionKind::White => entrance.opacity = if second { p } else { 1.0 - p },
            TransitionKind::SlideLeft => entrance.dx = slide * width,
            TransitionKind::SlideRight => entrance.dx = -slide * width,
            TransitionKind::SlideUp => entrance.dy = slide * height,
            TransitionKind::SlideDown => entrance.dy = -slide * height,
            TransitionKind::WipeLeft | TransitionKind::WipeRight | TransitionKind::Circle => {
                entrance.mask = Some(Mask::of(kind, p, second, width, height));
            }
            TransitionKind::Zoom => {
                entrance.zoom = 1.0 + ZOOM * p;
                entrance.opacity = 1.0 - smoothstep(0.0, 1.0, p);
            }
        }

        entrance
    }
}

/// 整帧调色，透明度不变
pub(crate) fn graded(frame: &Frame, grade: &Grade) -> Frame {
    let mut data = frame.data.as_ref().clone();

    rows(&mut data, frame.width as usize * 4, |_, row| {
        // 相邻像素颜色相同时沿用上一个结果
        let mut last = ([0u8; 3], grade.apply([0.0; 3]).map(|value| (value * 255.0 + 0.5) as u8));

        for pixel in row.as_chunks_mut::<4>().0 {
            let rgb = [pixel[0], pixel[1], pixel[2]];

            if rgb != last.0 {
                last = (rgb, grade.apply(rgb.map(|value| f32::from(value) / 255.0)).map(|value| (value * 255.0 + 0.5) as u8));
            }

            pixel[..3].copy_from_slice(&last.1);
        }
    });

    Frame::new(frame.width, frame.height, frame.time, data)
}

/// 完整显示时垫在画面下面的背景：画面铺满后缩小并模糊
pub(crate) struct Backdrop {
    width: usize,
    height: usize,
    data: Vec<[f32; 3]>,
}

impl Backdrop {
    /// `region` 为裁剪后的画面在帧里的位置（左、上、宽、高）
    pub(crate) fn new(frame: &Frame, region: (u32, u32, u32, u32), canvas: (u32, u32)) -> Backdrop {
        let small = |edge: u32| (f64::from(edge) / SHRINK).round().max(SMALL_EDGE);
        let (w, h) = (small(canvas.0), small(canvas.1));
        let (left, top, rw, rh) = (f64::from(region.0), f64::from(region.1), f64::from(region.2), f64::from(region.3));
        // 小图的一个像素在帧里的边长
        let step = (rw / w).min(rh / h);
        let (x0, y0) = (left + (rw - w * step) / 2.0, top + (rh - h * step) / 2.0);
        let taps = (step.ceil() as usize).clamp(1, 4);
        let (width, height) = (w as usize, h as usize);
        let mut data = Vec::with_capacity(width * height);

        for y in 0..height {
            for x in 0..width {
                let mut sum = [0.0; 3];

                for tap in 0..taps * taps {
                    let at = |index: usize, tap: usize| (index as f64 + (tap as f64 + 0.5) / taps as f64) * step;
                    let sx = ((x0 + at(x, tap % taps)) as u32).min(frame.width - 1);
                    let sy = ((y0 + at(y, tap / taps)) as u32).min(frame.height - 1);
                    let pixel = frame.pixel(sx, sy);
                    let alpha = f32::from(pixel[3]) / 255.0;

                    for (sum, value) in sum.iter_mut().zip(pixel) {
                        *sum += f32::from(value) * alpha;
                    }
                }

                data.push(sum.map(|value| value / (taps * taps) as f32));
            }
        }

        let mut backdrop = Backdrop { width, height, data };

        backdrop.blur(1, 0);
        backdrop.blur(0, 1);

        backdrop
    }

    /// 沿一个方向模糊，边缘取最外一行或一列
    fn blur(&mut self, dx: isize, dy: isize) {
        let (width, height) = (self.width as isize, self.height as isize);
        let at = |x: isize, y: isize| self.data[(y.clamp(0, height - 1) * width + x.clamp(0, width - 1)) as usize];
        let data = (0..width * height)
            .map(|index| {
                let (x, y) = (index % width, index / width);
                let mut sum = at(x, y).map(|value| value * BLUR[0]);

                for (step, weight) in (1..).zip(&BLUR[1..]) {
                    let (near, far) = (at(x + dx * step, y + dy * step), at(x - dx * step, y - dy * step));

                    for channel in 0..3 {
                        sum[channel] += (near[channel] + far[channel]) * weight;
                    }
                }

                sum
            })
            .collect();

        self.data = data;
    }

    /// 放大铺满画布；`covered` 为会被不透明画面盖住的区域（左、上、右、下），不画
    pub(crate) fn draw(&self, canvas: &mut Canvas, opacity: f32, covered: Option<(usize, usize, usize, usize)>) {
        let (width, height) = (canvas.width as usize, canvas.height as usize);
        // 目标位置对应的相邻两个小图像素与后一个的权重
        let locate = |index: usize, size: usize, small: usize| {
            let at = ((index as f32 + 0.5) / size as f32 * small as f32 - 0.5).clamp(0.0, small as f32 - 1.0);

            (at as usize, (at as usize + 1).min(small - 1), at.fract())
        };
        let columns: Vec<_> = (0..width).map(|x| locate(x, width, self.width)).collect();
        // 先把每一行小图横向放大，再逐行纵向插值
        let wide: Vec<[f32; 3]> = self
            .data
            .chunks_exact(self.width)
            .flat_map(|line| {
                columns.iter().map(|&(left, right, amount)| {
                    std::array::from_fn(|channel| line[left][channel] + (line[right][channel] - line[left][channel]) * amount)
                })
            })
            .collect();

        rows(&mut canvas.data, width * 4, |y, row| {
            let (first, second, amount) = locate(y, height, self.height);
            let (top, bottom) = (&wide[first * width..(first + 1) * width], &wide[second * width..(second + 1) * width]);
            let pixels = row.as_chunks_mut::<4>().0;
            let mut paint = |from: usize, to: usize| {
                for ((pixel, top), bottom) in pixels[from..to].iter_mut().zip(&top[from..to]).zip(&bottom[from..to]) {
                    let color: [f32; 3] = std::array::from_fn(|channel| top[channel] + (bottom[channel] - top[channel]) * amount);

                    if opacity >= 1.0 {
                        *pixel = [(color[0] + 0.5) as u8, (color[1] + 0.5) as u8, (color[2] + 0.5) as u8, 255];
                    } else {
                        for (channel, color) in color.into_iter().enumerate() {
                            let under = f32::from(pixel[channel]);

                            pixel[channel] = (under + (color - under) * opacity + 0.5) as u8;
                        }
                    }
                }
            };

            match covered.filter(|&(_, top, _, bottom)| y >= top && y < bottom) {
                Some((left, _, right, _)) => {
                    paint(0, left);
                    paint(right, width);
                }
                None => paint(0, width),
            }
        });
    }
}
