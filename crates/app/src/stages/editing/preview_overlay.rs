//! 预览的文字层：播放器合成画面，文字片段与字幕在这里按动画叠加，取值与导出（`shotpoet-exporter`）一致

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use image::RgbaImage;
use shotpoet_editor::{Item, Layout, TextMotion, TextStyle, Timeline, TrackKind, text_motion, transform_at};
use shotpoet_exporter::text::{FontBook, render, render_shown};
use shotpoet_player::{Canvas, Overlay};

struct TextEntry {
    start: f64,
    length: f64,
    item: Item,
    /// 要显示的文字（内容为空时为占位）、样式与字数
    text: String,
    style: TextStyle,
    total: usize,
    /// 只显示前 `shown` 个字的图片
    image: RgbaImage,
    shown: usize,
    track: usize,
}

/// 暂停时选中的文字片段：不播放入场与出场动画，完整显示
pub type Still = Arc<Mutex<Option<String>>>;

/// 文字片段与字幕：按画布尺寸渲染成透明图片，随时间叠加入场与出场动画
pub struct Text {
    fonts: FontBook,
    entries: Vec<TextEntry>,
    still: Still,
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
                    let total = text.chars().count();

                    entries.push(TextEntry {
                        start: place.start,
                        length: place.length,
                        item: shown,
                        text,
                        style,
                        total,
                        image,
                        shown: total,
                        track: track_index,
                    });
                }
            }
        }

        // 轨道在前的盖住在后的：先画后面的轨道
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.track));

        Text { fonts, entries, still }
    }
}

impl Overlay for Text {
    fn draw(&mut self, time: f64, canvas: &mut Canvas) {
        let still = self.still.lock().unwrap().clone();

        for entry in &mut self.entries {
            if time < entry.start || time >= entry.start + entry.length {
                continue;
            }

            let local = time - entry.start;
            let (transform, opacity) = transform_at(&entry.item, local);
            // 完整显示时按动画播放完的一刻取值
            let whole = still.as_ref() == Some(&entry.item.key);
            let motion = if whole { TextMotion::DONE } else { text_motion(&entry.item, local, entry.length) };
            let (width, height) = (f64::from(canvas.width), f64::from(canvas.height));
            let shown = if motion.reveal >= 1.0 { entry.total } else { (entry.total as f64 * motion.reveal) as usize };

            // 打字机入场：显示的字数变化时重画
            if shown != entry.shown
                && let Ok(Some(image)) = render_shown(&mut self.fonts, &entry.text, &entry.style, canvas.width, canvas.height, shown)
            {
                entry.image = image;
                entry.shown = shown;
            }

            draw_image(
                canvas,
                &entry.image,
                Pose {
                    cx: width / 2.0 + transform.x * width,
                    cy: height / 2.0 + (transform.y + motion.dy) * height,
                    scale: transform.scale * motion.scale,
                    rotation: transform.rotation,
                    flip_x: transform.flip_x == Some(true),
                    flip_y: transform.flip_y == Some(true),
                    opacity: (opacity * motion.opacity).clamp(0.0, 1.0),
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

/// 叠加层列表与各文字片段的图片尺寸
pub type OverlaySet = (Vec<Box<dyn Overlay>>, HashMap<String, (u32, u32)>);

/// 预览用的全部叠加层
pub fn overlays(timeline: &Timeline, layout: &Layout, canvas: (u32, u32), placeholder: &str, still: Still) -> OverlaySet {
    let text = Text::new(timeline, layout, canvas, placeholder, still);
    let sizes = text.entries.iter().map(|entry| (entry.item.key.clone(), (entry.image.width(), entry.image.height()))).collect();
    let mut list: Vec<Box<dyn Overlay>> = Vec::new();

    if !text.entries.is_empty() {
        list.push(Box::new(text));
    }

    (list, sizes)
}

#[cfg(test)]
mod tests {
    use shotpoet_editor::{SourceInfo, layout_timeline};

    use super::*;

    /// 打字机入场按进度逐字显示，暂停时选中的文字完整显示
    #[test]
    fn typewriter_reveals_characters() {
        let timeline: Timeline = serde_json::from_str(
            r#"{"tracks":[{"key":"t","kind":"text","items":[{"key":"x","start":0,"duration":4,"text":"MMMMMMMM","animation":{"in":"typewriter","out":"none","duration":2}}]}]}"#,
        )
        .unwrap();
        let layout = layout_timeline(&timeline, |_| None::<&SourceInfo>);
        let still = Still::default();
        let (mut list, _) = overlays(&timeline, &layout, (640, 360), "", still.clone());
        let mut painted = |time: f64| {
            let mut canvas = Canvas::new(640, 360, [0, 0, 0, 255]);

            list[0].draw(time, &mut canvas);

            canvas.data.as_chunks::<4>().0.iter().filter(|pixel| pixel[0] > 128).count() as f64
        };
        let whole = painted(3.0);

        assert!(whole > 0.0);
        assert_eq!(painted(0.1), 0.0);
        assert!((painted(1.0) / whole - 0.5).abs() < 0.1);

        *still.lock().unwrap() = Some("x".into());

        assert_eq!(painted(1.0), whole);
    }
}
