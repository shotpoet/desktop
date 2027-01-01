//! 输入框里的参考文件：最近三个文件的缩略图叠放成扇形，悬停时展开；旋转在读入时完成

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui_kit::*;
use image::{Rgba as Pixel, RgbaImage, imageops};

use crate::store::start::file_kind;
use crate::theme::ThemeExt;
use crate::ui::icon;
use crate::ui::motion::{cubic_out, element_tween};

/// 三张图的倾角（度，顺时针为正）与横向位置
const SLOTS: [(f32, f32); 3] = [(-10., 0.), (10., 6.), (-5., 12.)];
/// 图片与画面的边长，以及图片圆角与描边
const SIDE: f32 = 52.;
const FRAME: f32 = 64.;
const RADIUS: f32 = 10.;
const BORDER: f32 = 1.;
const SCALE: f32 = 2.;

/// 缩略图缓存：键为文件与所在的位置，读不出图片的文件用纸色底
#[derive(Default)]
pub struct Fan {
    cards: HashMap<(PathBuf, usize), Option<Arc<RenderImage>>>,
}

/// 显示的文件：序号与位置，最新的在最上层
fn slots(files: &[PathBuf]) -> impl Iterator<Item = (usize, &PathBuf)> {
    let skip = files.len().saturating_sub(SLOTS.len());

    files.iter().skip(skip).enumerate().map(move |(at, file)| (at + SLOTS.len().saturating_sub(files.len()), file))
}

impl Fan {
    /// 尚未读取的缩略图
    pub fn missing(&mut self, files: &[PathBuf]) -> Vec<(PathBuf, usize)> {
        let missing: Vec<_> = slots(files).map(|(slot, file)| (file.clone(), slot)).filter(|key| !self.cards.contains_key(key)).collect();
        for key in &missing {
            self.cards.insert(key.clone(), None);
        }

        missing
    }

    pub fn finish(&mut self, key: (PathBuf, usize), card: Arc<RenderImage>) {
        self.cards.insert(key, Some(card));
    }

    pub fn show(&self, files: &[PathBuf], over: bool, window: &mut Window, cx: &mut App) -> Div {
        let p = cx.theme();
        let spread = element_tween(window, cx, "reference-fan", if over { 1. } else { 0. }, 320, cubic_out);

        div().relative().w(px(76.)).h(px(FRAME)).children(slots(files).map(|(slot, file)| {
            let (angle, left) = SLOTS[slot];
            let card = self.cards.get(&(file.clone(), slot)).cloned().flatten();
            let glyph = match file_kind(file).map(|(kind, _, _)| kind) {
                Some("image") => None,
                Some("video") => Some("type-video"),
                Some("audio") => Some("music"),
                _ => Some("file-text"),
            };

            div()
                .absolute()
                .left(px(left + (slot as f32 - 1.) * 5. * spread))
                .top(px(-4. * spread))
                .size(px(FRAME))
                .flex()
                .items_center()
                .justify_center()
                .children(card.map(|card| img(ImageSource::Render(card)).absolute().size(px(FRAME))))
                .children(
                    glyph
                        .map(|glyph| icon(glyph, 22, p.secondary).with_transformation(Transformation::rotate(radians(angle.to_radians())))),
                )
        }))
    }
}

/// 读出文件并画成带圆角、描边与倾角的缩略图
pub fn render(path: &Path, slot: usize) -> Arc<RenderImage> {
    let side = (SIDE * SCALE) as u32;
    let paper = Pixel([0xEA, 0xE5, 0xDC, 0xFF]);
    let picture = matches!(file_kind(path), Some(("image", _, _)))
        .then(|| image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok())
        .flatten()
        .map(|picture| picture.resize_to_fill(side, side, imageops::FilterType::Triangle).to_rgba8())
        .unwrap_or_else(|| RgbaImage::from_pixel(side, side, paper));
    let (sin, cos) = SLOTS[slot].0.to_radians().sin_cos();
    let frame = (FRAME * SCALE) as u32;
    let (middle, half) = (frame as f32 / 2., side as f32 / 2.);
    let (radius, border) = (RADIUS * SCALE, BORDER * SCALE);

    let card = RgbaImage::from_fn(frame, frame, |x, y| {
        let (dx, dy) = (x as f32 + 0.5 - middle, y as f32 + 0.5 - middle);
        let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
        // 到圆角矩形边缘的距离，内部为负
        let (qx, qy) = (u.abs() - half + radius, v.abs() - half + radius);
        let distance = qx.max(0.).hypot(qy.max(0.)) + qx.max(qy).min(0.) - radius;
        let inside = (0.5 - distance).clamp(0., 1.);
        let outer = (0.5 - (distance - border)).clamp(0., 1.);
        let edge = (side - 1) as f32;
        let color =
            imageops::interpolate_bilinear(&picture, (u + half - 0.5).clamp(0., edge), (v + half - 0.5).clamp(0., edge)).unwrap_or(paper);
        let mix = |value: u8, line: f32| (value as f32 * inside + line * (1. - inside)) as u8;

        Pixel([mix(color[2], 243.), mix(color[1], 248.), mix(color[0], 250.), (outer * 255.) as u8])
    });

    Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(card)]))
}
