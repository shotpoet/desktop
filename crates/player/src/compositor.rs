//! 多层合成：逐层取帧、`contain` / `cover` 适配、位置、缩放、旋转、翻转与不透明度，输出一帧 RGBA 画面；
//! 参考旧客户端的 `compositor.ts` 与 `scene.ts`，只做剪辑预览需要的部分，转场、调色、裁剪与文字不做，由上层通过 `Overlay` 叠加

use std::{collections::HashMap, sync::Arc};

use shotpoet_editor::{Item, Timeline, key_value};

use crate::{
    error::Result,
    frame::{Frame, Size},
    sequence::{Clip, Entry, Fit, Sequence},
    source::Source,
    task::{self, Pending},
    video::Decoder,
};

/// 同时保持打开的解码器个数上限
const MAX_DECODERS: usize = 6;
/// 提前打开多少秒内要出现的片段
const PREFETCH_SECONDS: f64 = 1.0;

/// 合成画布：RGBA，直通 alpha
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Canvas {
    pub fn new(width: u32, height: u32, color: [u8; 4]) -> Canvas {
        Canvas { width, height, data: color.repeat(width as usize * height as usize) }
    }

    /// 把 `color`（直通 alpha）叠到某像素上，超出画布时忽略
    pub fn blend_pixel(&mut self, x: i32, y: i32, color: [u8; 4]) {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return;
        }

        let offset = (y as usize * self.width as usize + x as usize) * 4;

        over(&mut self.data[offset..offset + 4], color, 1.0);
    }

    /// 用 `color` 填充矩形（与画布相交的部分），按 alpha 叠加
    pub fn fill_rect(&mut self, x: i32, y: i32, width: u32, height: u32, color: [u8; 4]) {
        for row in y.max(0)..(y + height as i32).min(self.height as i32) {
            for column in x.max(0)..(x + width as i32).min(self.width as i32) {
                self.blend_pixel(column, row, color);
            }
        }
    }

    /// 把一帧按原尺寸画在 `(x, y)`（左上角），`opacity` 为 0 到 1
    pub fn draw_frame(&mut self, frame: &Frame, x: i32, y: i32, opacity: f32) {
        blit(self, frame, x, y, opacity);
    }
}

/// 上层叠加的内容（文字、字幕、水印等）：合成器在所有层画完后按添加顺序调用，`time` 为时间线时间
pub trait Overlay: Send {
    fn draw(&mut self, time: f64, canvas: &mut Canvas);
}

/// 一层在画布上的位置：中心、尺寸（像素）、旋转（度，顺时针）与翻转
#[derive(Clone, Copy, Debug, PartialEq)]
struct Placement {
    cx: f64,
    cy: f64,
    width: f64,
    height: f64,
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
    opacity: f64,
}

struct Layer {
    entry: usize,
    placement: Placement,
}

/// 上一次合成的输入：各层的画面（按数据地址）与位置，完全相同则不必重画
#[derive(PartialEq)]
struct Signature(Vec<(usize, usize, [u64; 6], u8)>);

struct Pooled {
    decoder: Decoder,
    used: u64,
}

pub struct Compositor {
    sequence: Arc<Sequence>,
    width: u32,
    height: u32,
    background: [u8; 4],
    overlays: Vec<Box<dyn Overlay>>,
    decoders: HashMap<String, Pooled>,
    opening: HashMap<String, Pending<Decoder>>,
    tick: u64,
    last: Option<(Signature, Frame)>,
}

impl Compositor {
    /// 画布 `width` x `height`；背景默认不透明黑色
    pub fn new(sequence: impl Into<Arc<Sequence>>, width: u32, height: u32) -> Compositor {
        Compositor {
            sequence: sequence.into(),
            width: width.max(1),
            height: height.max(1),
            background: [0, 0, 0, 255],
            overlays: Vec::new(),
            decoders: HashMap::new(),
            opening: HashMap::new(),
            tick: 0,
            last: None,
        }
    }

    pub fn from_clips(clips: Vec<Clip>, width: u32, height: u32) -> Result<Compositor> {
        Ok(Compositor::new(Sequence::new(clips)?, width, height))
    }

    /// 直接接收编辑器的时间线；`resolve` 把片段解析成素材来源（本机路径或带请求头的 URL）
    pub fn from_timeline(timeline: &Timeline, resolve: impl Fn(&Item) -> Option<Source>, width: u32, height: u32) -> Result<Compositor> {
        Ok(Compositor::new(Sequence::from_timeline(timeline, resolve)?, width, height))
    }

    pub fn set_background(&mut self, color: [u8; 4]) {
        self.background = color;
        self.last = None;
    }

    pub fn add_overlay(&mut self, overlay: Box<dyn Overlay>) {
        self.overlays.push(overlay);
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn duration(&self) -> f64 {
        self.sequence.duration()
    }

    pub fn sequence(&self) -> &Arc<Sequence> {
        &self.sequence
    }

    /// 合成时间线上 `time` 时刻的画面；解码在各素材自己的线程里并行，这里阻塞到各层都取到
    pub fn render(&mut self, time: f64) -> Result<Frame> {
        Ok(self.render_changed(time)?.0)
    }

    /// 同 `render`，另返回画面相对上一次合成是否有变化（各层的画面与位置都没变时为 `false`，直接复用上一次的像素）
    pub fn render_changed(&mut self, time: f64) -> Result<(Frame, bool)> {
        let sequence = self.sequence.clone();
        // 恰好在末尾时取最后一刻
        let time = time.clamp(0.0, (sequence.duration() - 1e-6).max(0.0));
        let mut layers: Vec<Layer> = sequence
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| entry.visual && entry.active_at(time))
            .filter_map(|(index, entry)| Some(Layer { entry: index, placement: self.placement(entry, time - entry.start)? }))
            .collect();

        layers.sort_by_key(|layer| (sequence.entries[layer.entry].clip.layer, layer.entry));
        self.prefetch(time);
        self.tick += 1;

        // 先给各层发出请求，再依次收取，各素材的解码线程并行工作
        let mut jobs = Vec::with_capacity(layers.len());

        for layer in &layers {
            let entry = &sequence.entries[layer.entry];
            let decoder = self.decoder(entry)?;
            let (width, height) = request_size(&layer.placement, self.width, self.height);

            jobs.push((decoder.request(entry.source_time(time), Size::Exact(width, height)), width, height));
        }

        self.evict(&layers.iter().map(|layer| sequence.entries[layer.entry].clip.source.key()).collect::<Vec<_>>());

        let mut frames = Vec::with_capacity(jobs.len());

        for (job, _, _) in jobs {
            frames.push(job.wait()?);
        }

        let signature = Signature(
            layers
                .iter()
                .zip(&frames)
                .map(|(layer, frame)| {
                    let p = &layer.placement;

                    (
                        layer.entry,
                        Arc::as_ptr(&frame.data) as usize,
                        [p.cx.to_bits(), p.cy.to_bits(), p.width.to_bits(), p.height.to_bits(), p.rotation.to_bits(), p.opacity.to_bits()],
                        u8::from(p.flip_x) | u8::from(p.flip_y) << 1,
                    )
                })
                .collect(),
        );

        if self.overlays.is_empty()
            && let Some((last, frame)) = &self.last
            && *last == signature
        {
            return Ok((Frame { time, ..frame.clone() }, false));
        }

        let composed = self.compose(&layers, &frames, time);

        if self.overlays.is_empty() {
            self.last = Some((signature, composed.clone()));
        }

        Ok((composed, true))
    }

    /// 某一层此刻在画布上的位置；不透明度为 0 或尺寸为 0 时不画
    fn placement(&self, entry: &Entry, local: f64) -> Option<Placement> {
        let clip = &entry.clip;
        let frames = |name: &str| clip.keyframes.get(name).map(Vec::as_slice);
        let transform = clip.transform;
        let (x, y) = (key_value(frames("x"), local, transform.x), key_value(frames("y"), local, transform.y));
        let scale = key_value(frames("scale"), local, transform.scale);
        let rotation = key_value(frames("rotation"), local, transform.rotation);
        let opacity = key_value(frames("opacity"), local, clip.opacity).clamp(0.0, 1.0);
        let (source_width, source_height) = (f64::from(entry.info.width.max(1)), f64::from(entry.info.height.max(1)));
        let (canvas_width, canvas_height) = (f64::from(self.width), f64::from(self.height));
        let fit = match clip.fit {
            Fit::Contain => (canvas_width / source_width).min(canvas_height / source_height),
            Fit::Cover => (canvas_width / source_width).max(canvas_height / source_height),
        };
        let (width, height) = (source_width * fit * scale, source_height * fit * scale);

        (opacity > 0.0 && width >= 0.5 && height >= 0.5).then_some(Placement {
            cx: canvas_width / 2.0 + x * canvas_width,
            cy: canvas_height / 2.0 + y * canvas_height,
            width,
            height,
            rotation,
            flip_x: transform.flip_x == Some(true),
            flip_y: transform.flip_y == Some(true),
            opacity,
        })
    }

    fn compose(&mut self, layers: &[Layer], frames: &[Frame], time: f64) -> Frame {
        // 单层铺满画布、不旋转不透明：直接用解码出的画面，不再拷贝
        if self.overlays.is_empty()
            && let ([layer], [frame]) = (layers, frames)
            && frame.width == self.width
            && frame.height == self.height
            && layer.placement.cx == f64::from(self.width) / 2.0
            && layer.placement.cy == f64::from(self.height) / 2.0
            && axis_aligned(&layer.placement)
            && layer.placement.opacity >= 1.0
            && frame.rgba().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255)
        {
            return Frame { time, ..frame.clone() };
        }

        let mut canvas = Canvas::new(self.width, self.height, self.background);

        for (layer, frame) in layers.iter().zip(frames) {
            let p = &layer.placement;

            if axis_aligned(p) && (frame.width, frame.height) == (p.width.round().max(1.0) as u32, p.height.round().max(1.0) as u32) {
                blit(
                    &mut canvas,
                    frame,
                    (p.cx - f64::from(frame.width) / 2.0).round() as i32,
                    (p.cy - f64::from(frame.height) / 2.0).round() as i32,
                    p.opacity as f32,
                );
            } else {
                draw_transformed(&mut canvas, frame, p);
            }
        }

        for overlay in &mut self.overlays {
            overlay.draw(time, &mut canvas);
        }

        Frame::new(canvas.width, canvas.height, time, canvas.data)
    }

    /// 解码器：池里有就用，正在后台打开就等，否则现在打开
    fn decoder(&mut self, entry: &Entry) -> Result<Decoder> {
        let key = entry.clip.source.key();

        if let Some(pooled) = self.decoders.get_mut(&key) {
            pooled.used = self.tick;

            return Ok(pooled.decoder.clone());
        }

        let decoder = match self.opening.remove(&key) {
            Some(pending) => pending.wait()?,
            None => Decoder::open(entry.clip.source.clone())?,
        };

        self.decoders.insert(key, Pooled { decoder: decoder.clone(), used: self.tick });

        Ok(decoder)
    }

    /// 超过上限时关掉最久没用的解码器（本帧用到的除外）
    fn evict(&mut self, keep: &[String]) {
        while self.decoders.len() > MAX_DECODERS {
            let Some(oldest) = self
                .decoders
                .iter()
                .filter(|(key, _)| !keep.contains(key))
                .min_by_key(|(_, pooled)| pooled.used)
                .map(|(key, _)| key.clone())
            else {
                break;
            };

            self.decoders.remove(&oldest);
        }
    }

    /// 在后台提前打开即将出现的片段的素材，并解出入点处的画面，避免到点时卡一下
    fn prefetch(&mut self, time: f64) {
        for entry in self
            .sequence
            .clone()
            .entries
            .iter()
            .filter(|entry| entry.visual && entry.start > time && entry.start <= time + PREFETCH_SECONDS)
        {
            let key = entry.clip.source.key();

            if self.decoders.contains_key(&key) || self.opening.contains_key(&key) {
                continue;
            }

            let (source, src_in) = (entry.clip.source.clone(), entry.src_in);

            self.opening.insert(
                key,
                task::spawn(move || {
                    let decoder = Decoder::open(source)?;

                    // 让解码线程先定位到入点
                    let _ = decoder.frame_sized(src_in, Size::Exact(2, 2));

                    Ok(decoder)
                }),
            );
        }

        // 已经错过的预取（片段已经开始或结束）不再保留
        let sequence = self.sequence.clone();

        self.opening.retain(|key, _| sequence.entries.iter().any(|entry| entry.clip.source.key() == *key && entry.end() > time));
    }
}

fn axis_aligned(p: &Placement) -> bool {
    p.rotation.rem_euclid(360.0).abs() < 1e-9 && !p.flip_x && !p.flip_y
}

/// 向解码器请求的画面尺寸：正好是铺在画布上的尺寸；放大到很大时（缩放倍数大）限制在画布面积的 4 倍内
fn request_size(p: &Placement, canvas_width: u32, canvas_height: u32) -> (u32, u32) {
    let limit = 4.0 * f64::from(canvas_width) * f64::from(canvas_height);
    let shrink = (limit / (p.width * p.height)).sqrt().min(1.0);

    (((p.width * shrink).round() as u32).max(1), ((p.height * shrink).round() as u32).max(1))
}

/// 把 `color`（直通 alpha）按 `opacity` 叠到 `target`（直通 alpha）上
fn over(target: &mut [u8], color: [u8; 4], opacity: f32) {
    let alpha = u32::from(color[3]);

    if opacity >= 1.0 && alpha == 255 {
        target.copy_from_slice(&color);

        return;
    }

    let source_alpha = alpha as f32 / 255.0 * opacity;

    if source_alpha <= 0.0 {
        return;
    }

    let target_alpha = f32::from(target[3]) / 255.0;
    let out_alpha = source_alpha + target_alpha * (1.0 - source_alpha);

    for channel in 0..3 {
        let value =
            (f32::from(color[channel]) * source_alpha + f32::from(target[channel]) * target_alpha * (1.0 - source_alpha)) / out_alpha;

        target[channel] = value.round().clamp(0.0, 255.0) as u8;
    }

    target[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// 把整帧按原尺寸画到 `(x, y)`
fn blit(canvas: &mut Canvas, frame: &Frame, x: i32, y: i32, opacity: f32) {
    let (x0, y0) = (x.max(0), y.max(0));
    let (x1, y1) = ((x + frame.width as i32).min(canvas.width as i32), (y + frame.height as i32).min(canvas.height as i32));

    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let opaque = opacity >= 1.0;

    for row in y0..y1 {
        let from = ((row - y) as usize * frame.width as usize + (x0 - x) as usize) * 4;
        let to = (row as usize * canvas.width as usize + x0 as usize) * 4;
        let length = (x1 - x0) as usize * 4;
        let source = &frame.rgba()[from..from + length];
        let target = &mut canvas.data[to..to + length];

        if opaque && source.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255) {
            target.copy_from_slice(source);
        } else {
            for (target, source) in target.as_chunks_mut::<4>().0.iter_mut().zip(source.as_chunks::<4>().0.iter()) {
                over(target, *source, opacity);
            }
        }
    }
}

/// 带旋转、翻转或尺寸与画面不一致的层：对目标像素反向取样（双线性）
fn draw_transformed(canvas: &mut Canvas, frame: &Frame, p: &Placement) {
    let angle = p.rotation.to_radians();
    let (sin, cos) = angle.sin_cos();
    // 旋转后矩形的外接框
    let half_x = (p.width * cos.abs() + p.height * sin.abs()) / 2.0;
    let half_y = (p.width * sin.abs() + p.height * cos.abs()) / 2.0;
    let (x0, x1) = ((p.cx - half_x).floor().max(0.0) as i32, (p.cx + half_x).ceil().min(f64::from(canvas.width)) as i32);
    let (y0, y1) = ((p.cy - half_y).floor().max(0.0) as i32, (p.cy + half_y).ceil().min(f64::from(canvas.height)) as i32);
    let (frame_width, frame_height) = (frame.width as usize, frame.height as usize);
    let pixels = frame.rgba();
    let at = |x: usize, y: usize| -> [f32; 4] {
        let offset = (y * frame_width + x) * 4;

        [f32::from(pixels[offset]), f32::from(pixels[offset + 1]), f32::from(pixels[offset + 2]), f32::from(pixels[offset + 3])]
    };

    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (f64::from(x) + 0.5 - p.cx, f64::from(y) + 0.5 - p.cy);
            // 逆时针转回去（画布 y 轴向下，正角度为顺时针）
            let (mut u, mut v) = (dx * cos + dy * sin, -dx * sin + dy * cos);

            if u.abs() > p.width / 2.0 || v.abs() > p.height / 2.0 {
                continue;
            }

            if p.flip_x {
                u = -u;
            }

            if p.flip_y {
                v = -v;
            }

            let sx = ((u + p.width / 2.0) / p.width * frame_width as f64 - 0.5).clamp(0.0, frame_width as f64 - 1.0);
            let sy = ((v + p.height / 2.0) / p.height * frame_height as f64 - 0.5).clamp(0.0, frame_height as f64 - 1.0);
            let (ix, iy) = (sx.floor() as usize, sy.floor() as usize);
            let (fx, fy) = ((sx - ix as f64) as f32, (sy - iy as f64) as f32);
            let (jx, jy) = ((ix + 1).min(frame_width - 1), (iy + 1).min(frame_height - 1));
            let (a, b, c, d) = (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy));
            let mut color = [0u8; 4];

            for channel in 0..4 {
                let top = a[channel] + (b[channel] - a[channel]) * fx;
                let bottom = c[channel] + (d[channel] - c[channel]) * fx;

                color[channel] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
            }

            let offset = (y as usize * canvas.width as usize + x as usize) * 4;

            over(&mut canvas.data[offset..offset + 4], color, p.opacity as f32);
        }
    }
}
