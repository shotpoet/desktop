//! 蒙版按原图坐标记录路径，预览和提交时分别按目标像素尺寸绘制

use std::{io::Cursor, sync::Arc};

use anyhow::{Context as _, Result, ensure};
use gpui_kit::{RenderImage, Rgba};
use image::{
    DynamicImage, ImageDecoder as _, ImageEncoder as _, ImageReader, RgbaImage,
    codecs::{jpeg::JpegEncoder, png::PngEncoder},
    imageops,
    metadata::Orientation,
};
use shotpoet_core::api::library::UploadFile;
use tiny_skia::{
    BlendMode, Color, FillRule, FilterQuality, LineCap, LineJoin, Paint, PathBuilder, Pattern, Pixmap, Rect, SpreadMode, Stroke, Transform,
};

use super::Frame;

pub(super) type Dot = (f32, f32);

#[derive(Clone, PartialEq)]
pub(super) enum Step {
    Stroke { add: bool, size: f32, points: Vec<Dot> },
    Fill(Vec<Dot>),
    Invert,
    Clear,
}

impl Step {
    fn paint(&self, pixels: &mut Pixmap, pattern: Option<&Pixmap>) {
        let (w, h) = (pixels.width() as f32, pixels.height() as f32);
        let mut paint = Paint::default();
        let identity = Transform::identity();
        if let Some(tile) = pattern {
            paint.shader = Pattern::new(tile.as_ref(), SpreadMode::Repeat, FilterQuality::Nearest, 1., identity);
        }
        let pts = match self {
            Step::Clear => return pixels.fill(Color::TRANSPARENT),
            Step::Invert => {
                paint.blend_mode = BlendMode::SourceOut;
                pixels.fill_rect(Rect::from_xywh(0., 0., w, h).unwrap(), &paint, identity, None);
                return;
            }
            Step::Stroke { points, .. } | Step::Fill(points) => points,
        };
        let Some(&(x, y)) = pts.first() else {
            return;
        };
        let mut path = PathBuilder::new();
        path.move_to(x * w, y * h);
        for &(u, v) in &pts[1..] {
            path.line_to(u * w, v * h);
        }
        if let Step::Stroke { add, size, .. } = self {
            if !add {
                paint.blend_mode = BlendMode::DestinationOut;
            }
            let diameter = size * w.min(h);
            if pts.len() == 1 {
                if let Some(dot) = PathBuilder::from_circle(x * w, y * h, diameter / 2.) {
                    pixels.fill_path(&dot, &paint, FillRule::Winding, identity, None);
                }
            } else if let Some(line) = path.finish() {
                let stroke = Stroke { width: diameter, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
                pixels.stroke_path(&line, &paint, &stroke, identity, None);
            }
        } else {
            path.close();
            if let Some(polygon) = path.finish() {
                pixels.fill_path(&polygon, &paint, FillRule::Winding, identity, None);
            }
        }
    }
}

fn draw(steps: &[Step], pixels: &mut Pixmap, tile: Option<&Pixmap>) {
    pixels.fill(Color::TRANSPARENT);
    let start = steps.iter().rposition(|s| matches!(s, Step::Clear)).map_or(0, |i| i + 1);
    for step in &steps[start..] {
        step.paint(pixels, tile);
    }
}

/// 已提交的笔画只在历史变化时重绘，拖动期间在副本上预览当前操作
pub(super) struct Preview {
    settled: Pixmap,
    pattern: Pixmap,
    pub selected: bool,
}

impl Preview {
    pub fn new(aspect: f32, accent: Rgba, line: Rgba) -> Self {
        let w = (1024. * aspect.min(1.)).round().max(1.) as u32;
        let h = (1024. / aspect.max(1.)).round().max(1.) as u32;
        let mut pattern = Pixmap::new(20, 20).unwrap();
        for (i, pixel) in pattern.data_mut().as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = if matches!((i / 20 + i % 20) % 20, 0 | 1 | 18 | 19) { line } else { accent };
            *pixel = [(c.b * 255.).round() as u8, (c.g * 255.).round() as u8, (c.r * 255.).round() as u8, 255];
        }
        Self { settled: Pixmap::new(w, h).unwrap(), pattern, selected: false }
    }

    pub fn replay(&mut self, steps: &[Step]) {
        draw(steps, &mut self.settled, Some(&self.pattern));
        let mut sample = Pixmap::new(128, 128).unwrap();
        draw(steps, &mut sample, None);
        self.selected = sample.pixels().iter().any(|pixel| pixel.alpha() > 0);
    }

    pub fn image(&self, step: Option<&Step>) -> Option<Arc<RenderImage>> {
        if step.is_none() && !self.selected {
            return None;
        }
        let mut layer = self.settled.clone();
        if let Some(step) = step {
            step.paint(&mut layer, Some(&self.pattern));
        }
        let buf = RgbaImage::from_raw(layer.width(), layer.height(), layer.take())?;
        Some(Arc::new(RenderImage::new(vec![image::Frame::new(buf)])))
    }
}

const PICTURE_LIMIT: usize = 20 << 20;
const EDGE: f32 = 4096.;

pub(super) fn png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    PngEncoder::new(&mut data).write_image(image, image.width(), image.height(), image::ExtendedColorType::Rgba8)?;
    Ok(data)
}

/// 把 SVG 按图片尺寸绘制后叠加到图片上
pub(in crate::canvas) fn overlay(image: DynamicImage, drawing: &str) -> Result<DynamicImage> {
    let mut options = resvg::usvg::Options::default();
    options.fontdb_mut().load_system_fonts();
    let tree = resvg::usvg::Tree::from_str(drawing, &options)?;
    let mut base = image.into_rgba8();
    let mut pixels = Pixmap::new(base.width(), base.height()).context("empty picture")?;
    let scale = Transform::from_scale(base.width() as f32 / tree.size().width(), base.height() as f32 / tree.size().height());
    resvg::render(&tree, scale, &mut pixels.as_mut());
    let data = pixels.take_demultiplied();
    let layer = RgbaImage::from_raw(base.width(), base.height(), data).context("invalid drawing")?;
    imageops::overlay(&mut base, &layer, 0, 0);
    Ok(DynamicImage::ImageRgba8(base))
}

pub(super) fn picture(mut image: RgbaImage, white_background: bool) -> Result<UploadFile> {
    let data = png(&image)?;
    if data.len() <= PICTURE_LIMIT {
        return Ok(UploadFile::bytes("picture", data).with_mime("image/png"));
    }
    if white_background {
        for pixel in image.pixels_mut() {
            let a = u32::from(pixel[3]);
            for channel in &mut pixel.0[..3] {
                *channel = ((u32::from(*channel) * a + 255 * (255 - a) + 127) / 255) as u8;
            }
        }
    } else {
        ensure!(imageops::resize(&image, 64, 64, imageops::FilterType::Triangle).pixels().all(|p| p[3] >= 250));
    }
    let rgb = DynamicImage::ImageRgba8(image).into_rgb8();
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, 98).encode_image(&rgb)?;
    Ok(UploadFile::bytes("picture", data).with_mime("image/jpeg"))
}

/// 选中处透明，保留处不透明
fn mask(image: &RgbaImage) -> Result<UploadFile> {
    Ok(UploadFile::bytes("mask.png", png(image)?).with_mime("image/png"))
}

#[derive(Clone, PartialEq)]
pub(in crate::canvas) struct Prepare {
    pub(super) size: (u32, u32),
    pub(super) steps: Vec<Step>,
    pub(super) outpaint: Option<(Frame, u32)>,
}

impl Prepare {
    pub(in crate::canvas) fn files(&self, bytes: &[u8]) -> Result<Vec<UploadFile>> {
        let mut decoder = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?.into_decoder()?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let mut image = DynamicImage::from_decoder(decoder)?;
        if let Some((frame, limit)) = self.outpaint {
            image.apply_orientation(orientation);
            return extend(image, frame, limit);
        }
        let (w, h) = (image.width(), image.height());
        let scale = (EDGE / w.max(h) as f32).min(1.);
        let width = dim(w as f32 * scale);
        let height = dim(h as f32 * scale);
        let mut files = vec![];
        if scale < 1. || (w, h) != self.size || orientation != Orientation::NoTransforms {
            if scale < 1. {
                image = image.resize_exact(width, height, imageops::FilterType::Lanczos3);
            }
            image.apply_orientation(orientation);
            files.push(picture(image.into_rgba8(), false)?);
        }
        let mut pixels = Pixmap::new(width, height).context("invalid mask size")?;
        draw(&self.steps, &mut pixels, None);
        let mut changed = false;
        for pixel in pixels.data_mut().as_chunks_mut::<4>().0 {
            let selected = pixel[3] >= 128;
            changed |= selected;
            *pixel = [0, 0, 0, if selected { 0 } else { 255 }];
        }
        ensure!(changed);
        let mut selection = DynamicImage::ImageRgba8(RgbaImage::from_raw(width, height, pixels.take()).context("invalid mask buffer")?);
        selection.apply_orientation(orientation);
        files.push(mask(&selection.into_rgba8())?);
        Ok(files)
    }
}

fn dim(n: f32) -> u32 {
    n.round().max(1.) as u32
}

fn extend(image: DynamicImage, frame: Frame, pixels: u32) -> Result<Vec<UploadFile>> {
    let (w, h) = (image.width() as f32, image.height() as f32);
    let scale = (pixels as f32 / (w * h * frame.w * frame.h)).sqrt().min(1.);
    let (w, h) = (w * scale, h * scale);
    let (fw, fh) = (dim(frame.w * w), dim(frame.h * h));
    let (iw, ih) = (dim(w), dim(h));
    let (x, y) = ((-frame.x * w).round().clamp(0., (fw - iw) as f32) as u32, (-frame.y * h).round().clamp(0., (fh - ih) as f32) as u32);
    let image = if scale < 1. { image.resize_exact(iw, ih, imageops::FilterType::Lanczos3) } else { image };
    let mut result = RgbaImage::new(fw, fh);
    imageops::replace(&mut result, &image, i64::from(x), i64::from(y));
    let picture = picture(result, true)?;

    // 仅在扩展的一侧让蒙版覆盖原图短边的百分之一
    let inset = w.min(h) * 0.01;
    let left = if frame.x < 0. { -frame.x * w + inset } else { 0. };
    let top = if frame.y < 0. { -frame.y * h + inset } else { 0. };
    let right = if frame.x + frame.w > 1. { (1. - frame.x) * w - inset } else { fw as f32 };
    let bottom = if frame.y + frame.h > 1. { (1. - frame.y) * h - inset } else { fh as f32 };
    let mut selection = RgbaImage::new(fw, fh);
    for row in selection.rows_mut().take(bottom.round() as usize).skip(top.round() as usize) {
        for pixel in row.take(right.round() as usize).skip(left.round() as usize) {
            pixel[3] = 255;
        }
    }
    Ok(vec![picture, mask(&selection)?])
}
