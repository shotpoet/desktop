//! 预览的叠加效果：播放器只做画面的位置、缩放、旋转与不透明度，转场、调色与文字在这里补上；
//! 取值与导出（`shotpoet-exporter`）一致，做不到的转场降级为叠化

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use image::RgbaImage;
use shotpoet_editor::{
    ColorAdjust, Item, Keyframe, Layout, SourceInfo, SourceKind, TextAnimation, Timeline, TrackKind, Transition, TransitionKind,
    edge_length, layout_timeline, transform_at,
};
use shotpoet_exporter::text::{FontBook, render};
use shotpoet_player::{Canvas, Overlay};

fn base_of(item: &Item) -> shotpoet_editor::Transform {
    item.transform.unwrap_or(shotpoet_editor::Transform::IDENTITY)
}

/// 给参数加关键帧；片段自己已有这个参数的关键帧时保持不动
fn ramp(item: &mut Item, prop: &str, points: &[(f64, f64)]) {
    let frames = item.keyframes.get_or_insert_with(Default::default);

    if frames.contains_key(prop) {
        return;
    }

    let mut list: Vec<Keyframe> = points.iter().map(|(t, v)| Keyframe { t: *t, v: *v, ease: None }).collect();

    list.sort_by(|a, b| a.t.total_cmp(&b.t));
    frames.insert(prop.to_owned(), list);
}

/// 把转场与缓推缓拉折成关键帧，交给播放器：主轨的叠化与滑动、叠加画面的入场与出场、图片的缓推缓拉
pub fn prepare_timeline(timeline: &Timeline, infos: &HashMap<String, SourceInfo>) -> Timeline {
    let layout = layout_timeline(timeline, |item| infos.get(&item.key));
    let mut out = timeline.clone();

    for track in &mut out.tracks {
        if track.kind == TrackKind::Text {
            continue;
        }

        let main = track.is_main();
        let previous: Vec<Option<Transition>> = track.items.iter().map(|item| item.transition).collect();
        let keys: Vec<String> = track.items.iter().map(|item| item.key.clone()).collect();

        for index in 0..track.items.len() {
            let item = &mut track.items[index];
            let Some(place) = layout.placements.get(&item.key).copied() else { continue };
            let length = place.length;
            let base = base_of(item);
            let opacity = item.opacity.unwrap_or(1.0);
            let image = infos.get(&item.key).is_some_and(|info| info.kind == SourceKind::Image);

            let (from, to) = item.zoom_range();
            if image && (from != 1.0 || to != 1.0) {
                ramp(item, "scale", &[(0.0, base.scale * from), (length, base.scale * to)]);
            }

            if main {
                let incoming = index.checked_sub(1).and_then(|before| {
                    previous[before].map(|transition| (transition, layout.placements.get(&keys[before]).map_or(0.0, |place| place.overlap)))
                });

                if let Some((transition, overlap)) = incoming.filter(|(_, overlap)| *overlap > 0.0) {
                    match transition.kind {
                        TransitionKind::SlideLeft => ramp(item, "x", &[(0.0, base.x + 1.0), (overlap, base.x)]),
                        TransitionKind::SlideRight => ramp(item, "x", &[(0.0, base.x - 1.0), (overlap, base.x)]),
                        TransitionKind::SlideUp => ramp(item, "y", &[(0.0, base.y + 1.0), (overlap, base.y)]),
                        TransitionKind::SlideDown => ramp(item, "y", &[(0.0, base.y - 1.0), (overlap, base.y)]),
                        TransitionKind::Black | TransitionKind::White => {
                            ramp(item, "opacity", &[(0.0, 0.0), (overlap / 2.0, 0.0), (overlap / 2.0 + 1e-3, opacity)])
                        }
                        _ => ramp(item, "opacity", &[(0.0, 0.0), (overlap, opacity)]),
                    }
                }

                if let Some(transition) = previous[index].filter(|_| place.overlap > 0.0) {
                    let overlap = place.overlap;
                    let from = length - overlap;

                    match transition.kind {
                        TransitionKind::SlideLeft => merge(item, "x", &[(from, base.x), (length, base.x - 1.0)], base.x),
                        TransitionKind::SlideRight => merge(item, "x", &[(from, base.x), (length, base.x + 1.0)], base.x),
                        TransitionKind::SlideUp => merge(item, "y", &[(from, base.y), (length, base.y - 1.0)], base.y),
                        TransitionKind::SlideDown => merge(item, "y", &[(from, base.y), (length, base.y + 1.0)], base.y),
                        _ => {}
                    }
                }
            } else if track.kind == TrackKind::Video {
                let enter = edge_length(item.enter, length);
                let exit = edge_length(item.exit, length);
                let mut points = Vec::new();

                if enter > 0.0 {
                    points.extend([(0.0, 0.0), (enter, opacity)]);
                }

                if exit > 0.0 {
                    points.extend([(length - exit, opacity), (length, 0.0)]);
                }

                if !points.is_empty() {
                    ramp(item, "opacity", &points);
                }
            }
        }
    }

    out
}

/// 同一参数已由入场的关键帧占用时，把出场的关键帧接在后面；否则新建
fn merge(item: &mut Item, prop: &str, points: &[(f64, f64)], base: f64) {
    let frames = item.keyframes.get_or_insert_with(Default::default);
    let entry = frames.entry(prop.to_owned()).or_default();

    if entry.is_empty() {
        entry.push(Keyframe { t: 0.0, v: base, ease: None });
    }

    entry.extend(points.iter().map(|(t, v)| Keyframe { t: *t, v: *v, ease: None }));
    entry.sort_by(|a, b| a.t.total_cmp(&b.t));
}

// ---------- 叠加层 ----------

/// 一段时间内整幅画面叠一层纯色：`alpha` 为这段时间里 0 到 1 的进度到不透明度的映射
struct Dip {
    start: f64,
    end: f64,
    color: [u8; 3],
    shape: Shape,
}

#[derive(Clone, Copy)]
enum Shape {
    /// 从纯色进入画面：不透明度 1 到 0
    In,
    /// 画面渐入纯色：0 到 1
    Out,
    /// 先入纯色再回到画面：0 到 1 到 0
    Both,
}

impl Overlay for Dip {
    fn draw(&mut self, time: f64, canvas: &mut Canvas) {
        if time < self.start || time > self.end || self.end <= self.start {
            return;
        }

        let progress = ((time - self.start) / (self.end - self.start)).clamp(0.0, 1.0);
        let alpha = match self.shape {
            Shape::In => 1.0 - progress,
            Shape::Out => progress,
            Shape::Both => 1.0 - (2.0 * progress - 1.0).abs(),
        };
        let value = (alpha * 255.0).round() as u8;

        if value > 0 {
            canvas.fill_rect(0, 0, canvas.width, canvas.height, [self.color[0], self.color[1], self.color[2], value]);
        }
    }
}

/// 主轨片段的调色：片段出现的时间内对整幅画面生效
struct Grade {
    windows: Vec<(f64, f64, ColorAdjust)>,
}

impl Overlay for Grade {
    fn draw(&mut self, time: f64, canvas: &mut Canvas) {
        let Some((_, _, color)) = self.windows.iter().rev().find(|(start, end, _)| time >= *start && time < *end) else { return };

        grade(canvas, color);
    }
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}

fn luma(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

/// 滤镜预设：输入输出均为 0 到 1 的 RGB
fn preset(name: &str, [r, g, b]: [f64; 3]) -> Option<[f64; 3]> {
    let clip = |value: f64| value.clamp(0.0, 1.0);

    Some(match name {
        "vivid" => {
            let l = luma([r, g, b]);
            let (r, g, b) = (l + (r - l) * 1.35, l + (g - l) * 1.35, l + (b - l) * 1.35);

            [clip((r - 0.5) * 1.12 + 0.5), clip((g - 0.5) * 1.12 + 0.5), clip((b - 0.5) * 1.12 + 0.5)]
        }
        "warm" => [clip(r * 1.08 + 0.03), clip(g + 0.01), clip(b * 0.88)],
        "cool" => [clip(r * 0.9), clip(g + 0.01), clip(b * 1.1 + 0.03)],
        "mono" => {
            let l = luma([r, g, b]);

            [l, l, l]
        }
        "noir" => {
            let l = clip((luma([r, g, b]) - 0.5) * 1.45 + 0.5);

            [l, l, l]
        }
        "vintage" => [
            clip(0.32226 * r + 0.63058 * g + 0.15498 * b + 0.08),
            clip(0.28618 * r + 0.56252 * g + 0.13776 * b + 0.08),
            clip(0.22304 * r + 0.43788 * g + 0.10742 * b + 0.08),
        ],
        "film" => {
            let l = luma([r, g, b]);
            let (r, g, b) =
                (clip(r - 0.06 * (1.0 - l) + 0.1 * l), clip(g + 0.02 * (1.0 - l) + 0.03 * l), clip(b + 0.08 * (1.0 - l) - 0.08 * l));
            let l = luma([r, g, b]);

            [clip(l + (r - l) * 1.05), clip(l + (g - l) * 1.05), clip(l + (b - l) * 1.05)]
        }
        "fade" => {
            let l = luma([r, g, b]);
            let (r, g, b) = (l + (r - l) * 0.7, l + (g - l) * 0.7, l + (b - l) * 0.7);

            [clip(r * 0.86 + 0.12), clip(g * 0.86 + 0.12), clip(b * 0.86 + 0.12)]
        }
        _ => return None,
    })
}

fn grade(canvas: &mut Canvas, color: &ColorAdjust) {
    let value = |option: Option<f64>| option.filter(|value| value.abs() > 1e-9).unwrap_or(0.0);
    let (brightness, contrast, saturation) = (value(color.brightness), value(color.contrast), value(color.saturation));
    let (temperature, tint, highlights, shadows) =
        (value(color.temperature), value(color.tint), value(color.highlights), value(color.shadows));
    let filter = color.filter.as_deref().filter(|name| !name.is_empty() && preset(name, [0.0; 3]).is_some());
    let strength = color.strength.unwrap_or(1.0).clamp(0.0, 1.0);
    let basic = brightness != 0.0
        || contrast != 0.0
        || saturation != 0.0
        || temperature != 0.0
        || tint != 0.0
        || highlights != 0.0
        || shadows != 0.0;

    if !basic && (filter.is_none() || strength <= 0.001) {
        return;
    }

    // 基础调色逐通道、逐亮度只依赖输入值，按 256 档查表；饱和度与滤镜按像素算
    let curve: Vec<f64> = (0..256)
        .map(|index| {
            let x = f64::from(index) / 255.0;

            ((x - 0.5) * (1.0 + contrast).max(0.0) + 0.5 + (brightness * 0.3).clamp(-1.0, 1.0)).clamp(0.0, 1.0)
        })
        .collect();
    let tone: Vec<f64> = (0..256)
        .map(|index| {
            let x = f64::from(index) / 255.0;

            (x + highlights * 0.25 * smoothstep(0.5, 1.0, x) + shadows * 0.25 * (1.0 - smoothstep(0.0, 0.5, x))).clamp(0.0, 1.0)
        })
        .collect();
    let at = |table: &[f64], value: f64| table[(value.clamp(0.0, 1.0) * 255.0).round() as usize];

    for pixel in canvas.data.as_chunks_mut::<4>().0 {
        let mut rgb = [f64::from(pixel[0]) / 255.0, f64::from(pixel[1]) / 255.0, f64::from(pixel[2]) / 255.0];

        if basic {
            for channel in &mut rgb {
                *channel = at(&curve, *channel);
            }

            if saturation != 0.0 {
                let l = luma(rgb);
                let factor = (1.0 + saturation).clamp(0.0, 3.0);

                for channel in &mut rgb {
                    *channel = (l + (*channel - l) * factor).clamp(0.0, 1.0);
                }
            }

            rgb[0] = (rgb[0] + temperature * 0.08).clamp(0.0, 1.0);
            rgb[1] = (rgb[1] + tint * 0.06).clamp(0.0, 1.0);
            rgb[2] = (rgb[2] - temperature * 0.08).clamp(0.0, 1.0);

            if highlights != 0.0 || shadows != 0.0 {
                for channel in &mut rgb {
                    *channel = at(&tone, *channel);
                }
            }
        }

        if let Some(name) = filter
            && let Some(graded) = preset(name, rgb)
        {
            for (channel, target) in rgb.iter_mut().zip(graded) {
                *channel += (target - *channel) * strength;
            }
        }

        for (slot, channel) in pixel.iter_mut().zip(rgb) {
            *slot = (channel * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

// ---------- 文字 ----------

struct TextEntry {
    start: f64,
    length: f64,
    item: Item,
    image: RgbaImage,
    track: usize,
}

/// 暂停时选中的文字片段：不播放入场与出场动画，完整显示
pub type Still = Arc<Mutex<Option<String>>>;

/// 文字片段与字幕：按画布尺寸渲染成透明图片，随时间叠加入场与出场动画
pub struct Text {
    entries: Vec<TextEntry>,
    still: Still,
}

/// 入场与出场动画在这一刻的不透明度、纵向位移（画面高度的比例）与缩放，与旧版 `textMotion` 一致；`typewriter` 降级为淡入淡出
fn motion(animation: &TextAnimation, local: f64, length: f64) -> (f64, f64, f64) {
    let duration = (if animation.duration > 0.0 { animation.duration } else { 0.4 }).min(length / 2.0).max(0.05);
    let ease = |value: f64| 1.0 - (1.0 - value).powi(3);
    let (mut opacity, mut dy, mut scale) = (1.0, 0.0, 1.0);

    for (kind, progress, entering) in
        [(animation.enter.as_str(), local / duration, true), (animation.out.as_str(), (length - local) / duration, false)]
    {
        let p = progress.clamp(0.0, 1.0);

        if p >= 1.0 {
            continue;
        }

        match kind {
            "fade" | "typewriter" => opacity *= p,
            "rise" => {
                opacity *= p;
                dy += if entering { 1.0 } else { -1.0 } * (1.0 - ease(p)) * 0.04;
            }
            "zoom" => {
                opacity *= p;
                scale *= 0.6 + 0.4 * ease(p);
            }
            "pop" => {
                opacity *= (p * 3.0).min(1.0);
                scale *= if p < 0.7 { 0.5 + 0.62 * p / 0.7 } else { 1.12 - 0.12 * (p - 0.7) / 0.3 };
            }
            _ => {}
        }
    }

    (opacity, dy, scale)
}

/// 空文字显示的占位，渲染前换成语言包里的「输入文字」
pub const EMPTY_OPACITY: f64 = 0.5;

impl Text {
    /// 按画布尺寸渲染时间线里所有文字片段；`placeholder` 为空文字的占位
    pub fn new(timeline: &Timeline, layout: &Layout, canvas: (u32, u32), placeholder: &str, still: Still) -> Text {
        let mut fonts = FontBook::load();
        let mut entries = Vec::new();

        for (track_index, track) in timeline.tracks.iter().enumerate() {
            if track.kind != TrackKind::Text || track.hidden == Some(true) {
                continue;
            }

            for item in &track.items {
                let Some(place) = layout.placements.get(&item.key) else { continue };
                let style = item.style.clone().unwrap_or_else(shotpoet_exporter::graph::default_text_style);
                let mut shown = item.clone();
                let mut text = item.text.clone().unwrap_or_default();

                if text.trim().is_empty() {
                    text = placeholder.to_owned();
                    shown.opacity = Some(item.opacity.unwrap_or(1.0) * EMPTY_OPACITY);
                }

                if let Ok(Some(image)) = render(&mut fonts, &text, &style, canvas.0, canvas.1) {
                    entries.push(TextEntry { start: place.start, length: place.length, item: shown, image, track: track_index });
                }
            }
        }

        // 轨道在前的盖住在后的：先画后面的轨道
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.track));

        Text { entries, still }
    }
}

impl Overlay for Text {
    fn draw(&mut self, time: f64, canvas: &mut Canvas) {
        let still = self.still.lock().unwrap().clone();

        for entry in &self.entries {
            if time < entry.start || time >= entry.start + entry.length {
                continue;
            }

            let local = time - entry.start;
            let (transform, opacity) = transform_at(&entry.item, local);
            let animation = entry.item.animation.as_ref().filter(|_| still.as_ref() != Some(&entry.item.key));
            let (fade, dy, grow) = animation.map_or((1.0, 0.0, 1.0), |animation| motion(animation, local, entry.length));
            let scale = transform.scale * grow;
            let (width, height) = (f64::from(canvas.width), f64::from(canvas.height));

            draw_image(
                canvas,
                &entry.image,
                Pose {
                    cx: width / 2.0 + transform.x * width,
                    cy: height / 2.0 + (transform.y + dy) * height,
                    scale,
                    rotation: transform.rotation,
                    flip_x: transform.flip_x == Some(true),
                    flip_y: transform.flip_y == Some(true),
                    opacity: (opacity * fade).clamp(0.0, 1.0),
                },
            );
        }
    }
}

struct Pose {
    cx: f64,
    cy: f64,
    scale: f64,
    rotation: f64,
    flip_x: bool,
    flip_y: bool,
    opacity: f64,
}

/// 把带透明度的图片按中心、缩放与旋转画到画布上（双线性取样）
fn draw_image(canvas: &mut Canvas, image: &RgbaImage, pose: Pose) {
    let (iw, ih) = (f64::from(image.width()), f64::from(image.height()));
    let (width, height) = (iw * pose.scale, ih * pose.scale);

    if pose.opacity <= 0.0 || width < 0.5 || height < 0.5 {
        return;
    }

    let (sin, cos) = pose.rotation.to_radians().sin_cos();
    let half_x = (width * cos.abs() + height * sin.abs()) / 2.0;
    let half_y = (width * sin.abs() + height * cos.abs()) / 2.0;
    let (x0, x1) = ((pose.cx - half_x).floor().max(0.0) as i32, (pose.cx + half_x).ceil().min(f64::from(canvas.width)) as i32);
    let (y0, y1) = ((pose.cy - half_y).floor().max(0.0) as i32, (pose.cy + half_y).ceil().min(f64::from(canvas.height)) as i32);
    let pixels = image.as_raw();
    let stride = image.width() as usize;
    let at = |x: usize, y: usize| -> [f32; 4] {
        let offset = (y * stride + x) * 4;

        [f32::from(pixels[offset]), f32::from(pixels[offset + 1]), f32::from(pixels[offset + 2]), f32::from(pixels[offset + 3])]
    };

    for y in y0..y1 {
        for x in x0..x1 {
            let (dx, dy) = (f64::from(x) + 0.5 - pose.cx, f64::from(y) + 0.5 - pose.cy);
            let (mut u, mut v) = (dx * cos + dy * sin, -dx * sin + dy * cos);

            if u.abs() > width / 2.0 || v.abs() > height / 2.0 {
                continue;
            }

            if pose.flip_x {
                u = -u;
            }

            if pose.flip_y {
                v = -v;
            }

            let sx = ((u + width / 2.0) / width * iw - 0.5).clamp(0.0, iw - 1.0);
            let sy = ((v + height / 2.0) / height * ih - 0.5).clamp(0.0, ih - 1.0);
            let (ix, iy) = (sx.floor() as usize, sy.floor() as usize);
            let (fx, fy) = ((sx - ix as f64) as f32, (sy - iy as f64) as f32);
            let (jx, jy) = ((ix + 1).min(stride - 1), (iy + 1).min(image.height() as usize - 1));
            let (a, b, c, d) = (at(ix, iy), at(jx, iy), at(ix, jy), at(jx, jy));
            let mut color = [0u8; 4];

            for channel in 0..4 {
                let top = a[channel] + (b[channel] - a[channel]) * fx;
                let bottom = c[channel] + (d[channel] - c[channel]) * fx;

                color[channel] = (top + (bottom - top) * fy).round().clamp(0.0, 255.0) as u8;
            }

            color[3] = (f64::from(color[3]) * pose.opacity).round() as u8;

            if color[3] > 0 {
                canvas.blend_pixel(x, y, color);
            }
        }
    }
}

// ---------- 组装 ----------

/// 叠加层列表与各片段的画面尺寸
pub type OverlaySet = (Vec<Box<dyn Overlay>>, HashMap<String, (u32, u32)>);

/// 预览用的全部叠加层，按绘制顺序：调色、转场黑白场与片头片尾、文字
pub fn overlays(timeline: &Timeline, layout: &Layout, canvas: (u32, u32), placeholder: &str, still: Still) -> OverlaySet {
    let mut list: Vec<Box<dyn Overlay>> = Vec::new();

    if let Some(track) = timeline.main_track().filter(|track| track.hidden != Some(true)) {
        let windows: Vec<(f64, f64, ColorAdjust)> = track
            .items
            .iter()
            .filter_map(|item| {
                let place = layout.placements.get(&item.key)?;

                Some((place.start, place.start + place.length, item.color.clone()?))
            })
            .collect();

        if !windows.is_empty() {
            list.push(Box::new(Grade { windows }));
        }

        for (index, item) in track.items.iter().enumerate() {
            let Some(place) = layout.placements.get(&item.key) else { continue };

            if let Some(transition) = item
                .transition
                .filter(|transition| matches!(transition.kind, TransitionKind::Black | TransitionKind::White))
                .filter(|_| place.overlap > 0.0 && index + 1 < track.items.len())
            {
                let start = place.start + place.length - place.overlap;

                list.push(Box::new(Dip {
                    start,
                    end: start + place.overlap,
                    color: if transition.kind == TransitionKind::White { [255; 3] } else { [0; 3] },
                    shape: Shape::Both,
                }));
            }
        }

        let edge = |transition: Option<Transition>, item: &Item| {
            let place = layout.placements.get(&item.key)?;
            let transition = transition?;
            let span = edge_length(Some(transition), place.length);

            (span > 0.0).then_some((
                place.start,
                place.length,
                span,
                if transition.kind == TransitionKind::White { [255u8; 3] } else { [0; 3] },
            ))
        };

        if let Some((start, _, span, color)) = track.items.first().and_then(|item| edge(track.intro, item)) {
            list.push(Box::new(Dip { start, end: start + span, color, shape: Shape::In }));
        }

        if let Some((start, length, span, color)) = track.items.last().and_then(|item| edge(track.outro, item)) {
            list.push(Box::new(Dip { start: start + length - span, end: start + length, color, shape: Shape::Out }));
        }
    }

    let text = Text::new(timeline, layout, canvas, placeholder, still);
    let sizes = text.entries.iter().map(|entry| (entry.item.key.clone(), (entry.image.width(), entry.image.height()))).collect();

    if !text.entries.is_empty() {
        list.push(Box::new(text));
    }

    (list, sizes)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use shotpoet_editor::{
        ColorAdjust, Item, Keyframe, Keyframes, SourceInfo, SourceKind, TextAnimation, Timeline, Track, TrackKind, Transition,
        TransitionKind,
    };
    use shotpoet_player::Canvas;

    use super::{Dip, Shape, grade, motion, prepare_timeline};
    use shotpoet_player::Overlay as _;

    fn clip(key: &str, transition: Option<Transition>) -> Item {
        Item { key: key.into(), upload: Some(format!("{key}.mp4")), transition, ..Default::default() }
    }

    fn info(duration: f64) -> SourceInfo {
        SourceInfo { kind: SourceKind::Video, src: String::new(), duration, width: 640, height: 360 }
    }

    fn main(items: Vec<Item>) -> Timeline {
        Timeline {
            ratio: None,
            tracks: vec![Track {
                key: "main".into(),
                kind: TrackKind::Video,
                main: Some(true),
                muted: None,
                hidden: None,
                locked: None,
                subtitles: None,
                intro: None,
                outro: None,
                items,
            }],
        }
    }

    #[test]
    fn slide_and_fade_become_keyframes() {
        let timeline = main(vec![
            clip("a", Some(Transition { kind: TransitionKind::SlideLeft, duration: 1.0 })),
            clip("b", Some(Transition { kind: TransitionKind::Fade, duration: 1.0 })),
            clip("c", None),
        ]);
        let infos: HashMap<String, SourceInfo> = ["a", "b", "c"].into_iter().map(|key| (key.to_owned(), info(4.0))).collect();
        let out = prepare_timeline(&timeline, &infos);
        let items = &out.tracks[0].items;
        let x = |item: &Item, name: &str| item.keyframes.as_ref().and_then(|map| map.get(name)).cloned();

        // a 向左滑出：结尾 1 秒 x 从 0 到 -1
        let a = x(&items[0], "x").unwrap();
        assert_eq!((a[0].t, a[0].v), (0.0, 0.0));
        assert_eq!((a[1].t, a[1].v, a[2].t, a[2].v), (3.0, 0.0, 4.0, -1.0));
        // b 从右侧滑入，又以叠化接 c
        let b = x(&items[1], "x").unwrap();
        assert_eq!((b[0].t, b[0].v, b[1].t, b[1].v), (0.0, 1.0, 1.0, 0.0));
        assert!(x(&items[1], "opacity").is_none());
        let c = x(&items[2], "opacity").unwrap();
        assert_eq!((c[0].v, c[1].v), (0.0, 1.0));
    }

    #[test]
    fn user_keyframes_are_kept() {
        let mut item = clip("b", None);

        item.keyframes = Some(Keyframes::from([("x".to_owned(), vec![Keyframe { t: 0.0, v: 0.3, ease: None }])]));

        let timeline = main(vec![clip("a", Some(Transition { kind: TransitionKind::SlideLeft, duration: 1.0 })), item]);
        let infos: HashMap<String, SourceInfo> = ["a", "b"].into_iter().map(|key| (key.to_owned(), info(4.0))).collect();
        let out = prepare_timeline(&timeline, &infos);

        assert_eq!(out.tracks[0].items[1].keyframes.as_ref().unwrap()["x"].len(), 1);
    }

    #[test]
    fn dip_and_motion() {
        let mut canvas = Canvas::new(4, 4, [200, 200, 200, 255]);
        let mut dip = Dip { start: 0.0, end: 1.0, color: [0, 0, 0], shape: Shape::In };

        dip.draw(0.0, &mut canvas);
        assert_eq!(canvas.data[0], 0);

        let mut canvas = Canvas::new(4, 4, [200, 200, 200, 255]);

        dip.draw(1.0, &mut canvas);
        assert_eq!(canvas.data[0], 200);

        let animation = TextAnimation { enter: "pop".into(), out: "fade".into(), duration: 0.4 };

        assert!(motion(&animation, 0.0, 2.0).0 < 0.01);
        assert_eq!(motion(&animation, 1.0, 2.0), (1.0, 0.0, 1.0));
    }

    #[test]
    fn grade_mono() {
        let mut canvas = Canvas::new(2, 2, [255, 0, 0, 255]);

        grade(&mut canvas, &ColorAdjust { filter: Some("mono".into()), ..Default::default() });
        assert_eq!(canvas.data[0], canvas.data[1]);
        assert_eq!(canvas.data[1], canvas.data[2]);
    }
}
