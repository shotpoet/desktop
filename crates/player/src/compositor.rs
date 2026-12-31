//! 多层合成：逐层取帧、裁剪、调色、`contain` / `cover` 适配、位置、缩放、旋转、翻转与不透明度，输出一帧 RGBA 画面；
//! 主轨完整显示时垫模糊背景，两段重叠时按转场合成，其余层依次叠在上面。文字由上层通过 `Overlay` 叠加

use std::{collections::HashMap, sync::Arc};

use shotpoet_editor::{Item, Timeline, TransitionKind, key_value};

use crate::{
    effects::{self, Backdrop, Entrance, rows},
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
        let placement = Placement {
            cx: f64::from(x) + f64::from(frame.width) / 2.0,
            cy: f64::from(y) + f64::from(frame.height) / 2.0,
            width: f64::from(frame.width),
            height: f64::from(frame.height),
            rotation: 0.0,
            flip_x: false,
            flip_y: false,
            opacity: f64::from(opacity),
        };

        paint(self, frame, (0, 0, frame.width, frame.height), &placement, None);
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

/// 要画的一层
#[derive(Clone, Copy, Debug, PartialEq)]
struct Layer {
    entry: usize,
    placement: Placement,
    /// 向解码器请求的整幅画面尺寸
    request: (u32, u32),
    /// 主轨的层为 0 或 1（转场中的前后两段），其余层为 `None`
    part: Option<usize>,
    entrance: Option<Entrance>,
}

/// 主轨此刻的合成方式
#[derive(Clone, Copy, Debug, PartialEq)]
enum Blend {
    Plain,
    /// 两段之间的转场
    Join(TransitionKind, f64),
    /// 片头（`true`）或片尾，从黑场或白场进出
    Edge(TransitionKind, f64, bool),
}

/// 上一次合成的输入与结果：各层的画面（同一份数据）与位置完全相同时不必重画
struct Last {
    blend: Blend,
    layers: Vec<Layer>,
    frames: Vec<Frame>,
    composed: Frame,
}

/// 一层的画面处理后的结果，画面没换时重复使用
struct Prepared {
    source: Frame,
    /// 调色后的画面
    picture: Frame,
    opaque: bool,
    backdrop: Option<Backdrop>,
    used: u64,
}

/// 主轨的画面：正好铺满画布的一帧直接使用，其余画到画布上
enum Picture {
    Frame(Frame),
    Canvas(Canvas),
}

impl Picture {
    fn pixels(&self) -> &[u8] {
        match self {
            Picture::Frame(frame) => frame.rgba(),
            Picture::Canvas(canvas) => &canvas.data,
        }
    }

    fn into_canvas(self) -> Canvas {
        match self {
            Picture::Frame(frame) => Canvas { width: frame.width, height: frame.height, data: Arc::unwrap_or_clone(frame.data) },
            Picture::Canvas(canvas) => canvas,
        }
    }
}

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
    prepared: HashMap<usize, Prepared>,
    last: Option<Last>,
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
            prepared: HashMap::new(),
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
        let (blend, layers) = self.scene(&sequence, time);

        self.prefetch(time);
        self.tick += 1;

        // 先给各层发出请求，再依次收取，各素材的解码线程并行工作
        let mut jobs = Vec::with_capacity(layers.len());

        for layer in &layers {
            let entry = &sequence.entries[layer.entry];
            let (width, height) = layer.request;

            jobs.push(self.decoder(entry)?.request(entry.source_time(time), Size::Exact(width, height)));
        }

        self.evict(&layers.iter().map(|layer| sequence.entries[layer.entry].clip.source.key()).collect::<Vec<_>>());

        let mut frames = Vec::with_capacity(jobs.len());

        for job in jobs {
            frames.push(job.wait()?);
        }

        if self.overlays.is_empty()
            && let Some(last) = &self.last
            && last.blend == blend
            && last.layers == layers
            && last.frames.iter().zip(&frames).all(|(a, b)| Arc::ptr_eq(&a.data, &b.data))
        {
            return Ok((Frame { time, ..last.composed.clone() }, false));
        }

        let composed = self.compose(&sequence, blend, &layers, &frames, time);

        if self.overlays.is_empty() {
            self.last = Some(Last { blend, layers, frames, composed: composed.clone() });
        }

        Ok((composed, true))
    }

    /// `time` 时刻要画的各层，自下而上，与主轨的合成方式
    fn scene(&self, sequence: &Sequence, time: f64) -> (Blend, Vec<Layer>) {
        let mut active: Vec<(usize, &Entry)> =
            sequence.entries.iter().enumerate().filter(|(_, entry)| entry.visual && entry.active_at(time)).collect();

        active.sort_by_key(|(index, entry)| (entry.clip.layer, *index));

        let main: Vec<(usize, &Entry)> = active.iter().copied().filter(|(_, entry)| entry.clip.main).take(2).collect();
        let blend = match main.as_slice() {
            [(_, first), ..] if first.clip.join.is_some_and(|join| first.end() - time <= join.duration) => {
                let join = first.clip.join.unwrap();

                Blend::Join(join.kind, (1.0 - (first.end() - time) / join.duration).clamp(0.0, 1.0))
            }
            [(_, only)] => match edge_at(only, time) {
                Some((kind, progress, entering)) => Blend::Edge(kind, progress, entering),
                None => Blend::Plain,
            },
            _ => Blend::Plain,
        };
        let layers = active
            .iter()
            .filter_map(|(index, entry)| {
                let part = main.iter().position(|(found, _)| found == index);

                // 主轨同时最多画两段
                if entry.clip.main && part.is_none() {
                    return None;
                }

                let (placement, request) = self.placement(entry, time - entry.start)?;
                let (width, height) = (f64::from(self.width), f64::from(self.height));
                let entrance = edge_at(entry, time)
                    .filter(|_| part.is_none())
                    .map(|(kind, progress, entering)| Entrance::of(kind, progress, entering, width, height));

                Some(Layer { entry: *index, placement, request, part, entrance })
            })
            .collect();

        (blend, layers)
    }

    /// 某一层此刻在画布上的位置与请求解码的尺寸；不透明度为 0 或尺寸为 0 时不画
    fn placement(&self, entry: &Entry, local: f64) -> Option<(Placement, (u32, u32))> {
        let clip = &entry.clip;
        let frames = |name: &str| clip.keyframes.get(name).map(Vec::as_slice);
        let transform = clip.transform;
        let (x, y) = (key_value(frames("x"), local, transform.x), key_value(frames("y"), local, transform.y));
        // 缓推缓拉时按最大的一刻请求画面，过程中不重新解码
        let (zoom, largest) = clip
            .zoom
            .map_or((1.0, 1.0), |(from, to)| (from + (to - from) * (local / entry.length.max(1e-6)).clamp(0.0, 1.0), from.max(to)));
        let scale = key_value(frames("scale"), local, transform.scale) * zoom;
        let rotation = key_value(frames("rotation"), local, transform.rotation);
        let opacity = key_value(frames("opacity"), local, clip.opacity).clamp(0.0, 1.0);
        let (visible_width, visible_height) = visible(entry);
        let source_width = (f64::from(entry.info.width) * visible_width).max(1.0);
        let source_height = (f64::from(entry.info.height) * visible_height).max(1.0);
        let (canvas_width, canvas_height) = (f64::from(self.width), f64::from(self.height));
        let fit = match clip.fit {
            Fit::Contain => (canvas_width / source_width).min(canvas_height / source_height),
            Fit::Cover => (canvas_width / source_width).max(canvas_height / source_height),
        };
        let (width, height) = (source_width * fit * scale, source_height * fit * scale);

        if opacity <= 0.0 || width < 0.5 || height < 0.5 {
            return None;
        }

        let placement = Placement {
            cx: canvas_width / 2.0 + x * canvas_width,
            cy: canvas_height / 2.0 + y * canvas_height,
            width,
            height,
            rotation,
            flip_x: transform.flip_x == Some(true),
            flip_y: transform.flip_y == Some(true),
            opacity,
        };
        let largest = largest / zoom;

        Some((placement, self.request_size(width * largest / visible_width, height * largest / visible_height)))
    }

    /// 向解码器请求的画面尺寸：正好是铺在画布上的尺寸；放大到很大时（缩放倍数大）限制在画布面积的 4 倍内
    fn request_size(&self, width: f64, height: f64) -> (u32, u32) {
        let limit = 4.0 * f64::from(self.width) * f64::from(self.height);
        let shrink = (limit / (width * height)).sqrt().min(1.0);

        (((width * shrink).round() as u32).max(1), ((height * shrink).round() as u32).max(1))
    }

    fn compose(&mut self, sequence: &Sequence, blend: Blend, layers: &[Layer], frames: &[Frame], time: f64) -> Frame {
        for (layer, frame) in layers.iter().zip(frames) {
            self.prepare(&sequence.entries[layer.entry], layer, frame);
        }

        self.prepared.retain(|_, found| found.used == self.tick);

        let (width, height) = (self.width, self.height);
        let mixed = |kind, progress, a: &Picture, b: &Picture| {
            Picture::Canvas(Canvas { width, height, data: effects::transition(kind, progress, (width, height), a.pixels(), b.pixels()) })
        };
        let picture = match blend {
            Blend::Plain => self.main_picture(sequence, layers, None),
            Blend::Join(kind, progress) => {
                mixed(kind, progress, &self.main_picture(sequence, layers, Some(0)), &self.main_picture(sequence, layers, Some(1)))
            }
            Blend::Edge(kind, progress, entering) => {
                let level = if kind == TransitionKind::White { 255 } else { 0 };
                let blank = Picture::Canvas(Canvas::new(width, height, [level, level, level, 255]));
                let picture = self.main_picture(sequence, layers, None);
                let reversed = kind.reversed(entering);
                let progress = if reversed { 1.0 - progress } else { progress };
                let kind = if kind.dissolves() { TransitionKind::Fade } else { kind };

                if entering != reversed { mixed(kind, progress, &blank, &picture) } else { mixed(kind, progress, &picture, &blank) }
            }
        };

        if self.overlays.is_empty() && layers.iter().all(|layer| layer.part.is_some()) {
            return match picture {
                Picture::Frame(frame) => Frame { time, ..frame },
                Picture::Canvas(canvas) => Frame::new(width, height, time, canvas.data),
            };
        }

        let mut canvas = picture.into_canvas();

        for layer in layers.iter().filter(|layer| layer.part.is_none()) {
            let picture = &self.prepared[&layer.entry].picture;

            paint(
                &mut canvas,
                picture,
                region(&sequence.entries[layer.entry], picture, &layer.placement),
                &layer.placement,
                layer.entrance,
            );
        }

        for overlay in &mut self.overlays {
            overlay.draw(time, &mut canvas);
        }

        Frame::new(canvas.width, canvas.height, time, canvas.data)
    }

    /// 调色并准备模糊背景；与上一次是同一帧画面时沿用
    fn prepare(&mut self, entry: &Entry, layer: &Layer, frame: &Frame) {
        let canvas = (self.width, self.height);
        let found = match self.prepared.remove(&layer.entry) {
            Some(found) if Arc::ptr_eq(&found.source.data, &frame.data) => Some(found),
            _ => None,
        };
        let mut prepared = found.unwrap_or_else(|| {
            let picture = entry.clip.grade.as_ref().map_or_else(|| frame.clone(), |grade| effects::graded(frame, grade));
            let opaque = !entry.info.is_image || frame.rgba().as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255);

            Prepared { source: frame.clone(), picture, opaque, backdrop: None, used: 0 }
        });

        prepared.used = self.tick;

        if layer.part.is_some() && entry.clip.fit == Fit::Contain && prepared.backdrop.is_none() {
            let region = region(entry, &prepared.picture, &layer.placement);

            if !(prepared.opaque && covers(canvas, &region, &layer.placement)) {
                prepared.backdrop = Some(Backdrop::new(&prepared.picture, region, canvas));
            }
        }

        self.prepared.insert(layer.entry, prepared);
    }

    /// 主轨的画面，画在背景色上；`part` 为转场中的前一段或后一段，`None` 为全部
    fn main_picture(&self, sequence: &Sequence, layers: &[Layer], part: Option<usize>) -> Picture {
        let layers: Vec<&Layer> = layers.iter().filter(|layer| layer.part.is_some() && (part.is_none() || layer.part == part)).collect();

        // 不透明的一层正好铺满画布：直接用解码出的画面，不再拷贝
        if let [layer] = layers.as_slice() {
            let found = &self.prepared[&layer.entry];
            let region = region(&sequence.entries[layer.entry], &found.picture, &layer.placement);

            if found.opaque
                && covers((self.width, self.height), &region, &layer.placement)
                && (found.picture.width, found.picture.height) == (self.width, self.height)
            {
                return Picture::Frame(found.picture.clone());
            }
        }

        let mut canvas = Canvas::new(self.width, self.height, self.background);

        for layer in layers {
            let found = &self.prepared[&layer.entry];
            let p = &layer.placement;
            let region = region(&sequence.entries[layer.entry], &found.picture, p);

            if let Some(backdrop) = &found.backdrop {
                let covered = (found.opaque && p.opacity >= 1.0 && axis_aligned(p)).then(|| {
                    let side = |at: f64, edge: u32| at.clamp(0.0, f64::from(edge)) as usize;

                    (
                        side((p.cx - p.width / 2.0).ceil() + 1.0, canvas.width),
                        side((p.cy - p.height / 2.0).ceil() + 1.0, canvas.height),
                        side((p.cx + p.width / 2.0).floor() - 1.0, canvas.width),
                        side((p.cy + p.height / 2.0).floor() - 1.0, canvas.height),
                    )
                });

                backdrop.draw(&mut canvas, p.opacity as f32, covered.filter(|(left, top, right, bottom)| left < right && top < bottom));
            }

            paint(&mut canvas, &found.picture, region, p, None);
        }

        Picture::Canvas(canvas)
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

/// 片段此刻在开头或结尾的转场里：转场、进行到的比例与是否为开头，两者重合时取开头
fn edge_at(entry: &Entry, time: f64) -> Option<(TransitionKind, f64, bool)> {
    let local = time - entry.start;
    let clip = &entry.clip;

    if let Some(enter) = clip.enter.filter(|enter| local < enter.duration) {
        return Some((enter.kind, local / enter.duration, true));
    }

    let exit = clip.exit.filter(|exit| local > entry.length - exit.duration)?;

    Some((exit.kind, (local - (entry.length - exit.duration)) / exit.duration, false))
}

/// 裁剪后留下的宽与高的比例
fn visible(entry: &Entry) -> (f64, f64) {
    entry.clip.crop.map_or((1.0, 1.0), |crop| ((1.0 - crop.left - crop.right).max(0.01), (1.0 - crop.top - crop.bottom).max(0.01)))
}

/// 画面里要画的区域：左、上、宽、高
type Region = (u32, u32, u32, u32);

/// 裁剪后的画面在帧里的位置，与铺在画布上的尺寸只差取整时取后者
fn region(entry: &Entry, frame: &Frame, placement: &Placement) -> Region {
    let Some(crop) = entry.clip.crop else { return (0, 0, frame.width, frame.height) };
    let (width, height) = visible(entry);
    let span = |skip: f64, share: f64, edge: u32, target: f64| {
        let first = ((skip * f64::from(edge)).round() as u32).min(edge - 1);
        let size = share * f64::from(edge);
        let size = if (size - target).abs() < 1.5 { target } else { size };

        (first, (size.round() as u32).clamp(1, edge - first))
    };
    let (x, w) = span(crop.left, width, frame.width, placement.width);
    let (y, h) = span(crop.top, height, frame.height, placement.height);

    (x, y, w, h)
}

/// 画面按原尺寸画出、不透明并盖住整个画布
fn covers(canvas: (u32, u32), region: &Region, p: &Placement) -> bool {
    (region.2, region.3) == canvas
        && p.cx == f64::from(canvas.0) / 2.0
        && p.cy == f64::from(canvas.1) / 2.0
        && (p.width.round(), p.height.round()) == (f64::from(canvas.0), f64::from(canvas.1))
        && axis_aligned(p)
        && p.opacity >= 1.0
}

/// 把 `color`（直通 alpha）按 `opacity` 叠到 `target`（直通 alpha）上
fn over(target: &mut [u8], color: [u8; 4], opacity: f32) {
    let alpha = f32::from(color[3]) / 255.0 * opacity;

    if alpha <= 0.0 {
        return;
    }

    // 下面不透明时用整数混合
    if target[3] == 255 {
        let weight = (alpha.min(1.0) * 256.0 + 0.5) as u32;

        for channel in 0..3 {
            target[channel] = ((u32::from(color[channel]) * weight + u32::from(target[channel]) * (256 - weight) + 128) >> 8) as u8;
        }

        return;
    }

    let target_alpha = f32::from(target[3]) / 255.0;
    let out_alpha = alpha + target_alpha * (1.0 - alpha);

    for channel in 0..3 {
        let value = (f32::from(color[channel]) * alpha + f32::from(target[channel]) * target_alpha * (1.0 - alpha)) / out_alpha;

        target[channel] = value.round().clamp(0.0, 255.0) as u8;
    }

    target[3] = (out_alpha * 255.0).round().clamp(0.0, 255.0) as u8;
}

/// 画一层：`region` 为画面里要画的区域，`entrance` 为叠加画面正在进行的入场或出场
fn paint(canvas: &mut Canvas, frame: &Frame, region: Region, placement: &Placement, entrance: Option<Entrance>) {
    let mut p = *placement;
    let (width, height) = (f64::from(canvas.width), f64::from(canvas.height));
    let mut clip = (0, 0, canvas.width as i32, canvas.height as i32);

    if let Some(entrance) = &entrance {
        p.cx = width / 2.0 + (p.cx - width / 2.0) * entrance.zoom + entrance.dx;
        p.cy = height / 2.0 + (p.cy - height / 2.0) * entrance.zoom + entrance.dy;
        p.width *= entrance.zoom;
        p.height *= entrance.zoom;
        p.opacity *= entrance.opacity;

        // 滑动时移动的是整幅画布，原来在画布以外的部分不出现
        let (dx, dy) = (entrance.dx.round() as i32, entrance.dy.round() as i32);

        clip = (clip.0.max(dx), clip.1.max(dy), clip.2.min(clip.2 + dx), clip.3.min(clip.3 + dy));
    }

    if p.opacity <= 0.0 {
        return;
    }

    let mask = entrance.and_then(|entrance| entrance.mask);
    let (left, top, region_width, region_height) = region;

    if axis_aligned(&p) && (f64::from(region_width), f64::from(region_height)) == (p.width.round().max(1.0), p.height.round().max(1.0)) {
        let x = (p.cx - f64::from(region_width) / 2.0).round() as i32;
        let y = (p.cy - f64::from(region_height) / 2.0).round() as i32;
        let (x0, x1) = (x.max(clip.0), (x + region_width as i32).min(clip.2));
        let (y0, y1) = (y.max(clip.1), (y + region_height as i32).min(clip.3));

        return draw_rows(canvas, (x0, y0, x1, y1), |row, target| {
            let from = (((row - y) as usize + top as usize) * frame.width as usize + (x0 - x) as usize + left as usize) * 4;
            let source = &frame.rgba()[from..from + target.len()];

            if mask.is_none() && p.opacity >= 1.0 && source.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255) {
                return target.copy_from_slice(source);
            }

            for ((x, target), source) in (x0 as usize..).zip(target.as_chunks_mut::<4>().0).zip(source.as_chunks::<4>().0) {
                over(target, *source, p.opacity as f32 * mask.map_or(1.0, |mask| mask.at(x, row as usize)));
            }
        });
    }

    // 带旋转、翻转或尺寸与画面不一致：对目标像素反向取样（双线性）
    let (sin, cos) = p.rotation.to_radians().sin_cos();
    // 旋转后矩形的外接框
    let half_x = (p.width * cos.abs() + p.height * sin.abs()) / 2.0;
    let half_y = (p.width * sin.abs() + p.height * cos.abs()) / 2.0;
    let (x0, x1) = (((p.cx - half_x).floor() as i32).max(clip.0), ((p.cx + half_x).ceil() as i32).min(clip.2));
    let (y0, y1) = (((p.cy - half_y).floor() as i32).max(clip.1), ((p.cy + half_y).ceil() as i32).min(clip.3));
    // 画布上移动一个像素时，在画面区域里移动的像素数
    let (across, down) = (f64::from(region_width) / p.width, f64::from(region_height) / p.height);
    let (flip_x, flip_y) = (if p.flip_x { -1.0 } else { 1.0 }, if p.flip_y { -1.0 } else { 1.0 });
    let pixels = frame.rgba().as_chunks::<4>().0;
    let at = |x: usize, y: usize| pixels[(y + top as usize) * frame.width as usize + x + left as usize];

    draw_rows(canvas, (x0, y0, x1, y1), |row, target| {
        let dy = f64::from(row) + 0.5 - p.cy;

        for (x, target) in (x0..).zip(target.as_chunks_mut::<4>().0) {
            let dx = f64::from(x) + 0.5 - p.cx;
            // 逆时针转回去（画布 y 轴向下，正角度为顺时针）
            let (u, v) = (dx * cos + dy * sin, -dx * sin + dy * cos);

            if u.abs() > p.width / 2.0 || v.abs() > p.height / 2.0 {
                continue;
            }

            let sx = ((u * flip_x + p.width / 2.0) * across - 0.5).clamp(0.0, f64::from(region_width) - 1.0);
            let sy = ((v * flip_y + p.height / 2.0) * down - 0.5).clamp(0.0, f64::from(region_height) - 1.0);
            let (ix, iy) = (sx as usize, sy as usize);
            let (fx, fy) = (((sx - ix as f64) * 256.0) as i32, ((sy - iy as f64) * 256.0) as i32);
            let (jx, jy) = ((ix + 1).min(region_width as usize - 1), (iy + 1).min(region_height as usize - 1));
            let (a, b, c, d) = (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy));
            let color = std::array::from_fn(|channel| {
                let value = |pixel: [u8; 4]| i32::from(pixel[channel]);
                let upper = value(a) * (256 - fx) + value(b) * fx;
                let lower = value(c) * (256 - fx) + value(d) * fx;

                ((upper * (256 - fy) + lower * fy + 32768) >> 16) as u8
            });

            over(target, color, p.opacity as f32 * mask.map_or(1.0, |mask| mask.at(x as usize, row as usize)));
        }
    });
}

/// 逐行处理画布上的矩形（左、上、右、下），`work` 收到行号与这一行在矩形里的像素
fn draw_rows(canvas: &mut Canvas, (x0, y0, x1, y1): (i32, i32, i32, i32), work: impl Fn(i32, &mut [u8]) + Sync) {
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let stride = canvas.width as usize * 4;

    rows(&mut canvas.data[y0 as usize * stride..y1 as usize * stride], stride, |index, row| {
        work(y0 + index as i32, &mut row[x0 as usize * 4..x1 as usize * 4]);
    });
}
