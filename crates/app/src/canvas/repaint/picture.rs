//! 图片裁剪、转向和宫格切分。分割线和裁剪框使用转正后的原图坐标

use super::{Frame, raster};
use anyhow::{Result, ensure};
use image::{DynamicImage, ImageDecoder as _, ImageReader, Limits, imageops::FilterType, metadata::Orientation};
use shotpoet_core::api::library::UploadFile;
use std::{io::Cursor, sync::Arc};

#[derive(Clone)]
pub(in crate::canvas) enum Picture {
    Crop(Frame),
    /// 列数与要输出的格子，列数为 0 时结果不归入分镜组
    Split(usize, Vec<(usize, Frame)>),
    Left,
    Right,
    Horizontal,
    Vertical,
    /// 叠加标注，内容为按原图尺寸绘制的 SVG
    Annotate(String),
}

pub(in crate::canvas) struct Info {
    pub(super) size: (u32, u32),
    pub(super) grid: Option<Grid>,
}

pub(in crate::canvas) fn upright(bytes: &[u8], mut limits: Limits) -> Result<(DynamicImage, bool)> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder()?;
    limits.reserve(decoder.total_bytes())?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok((image, orientation != Orientation::NoTransforms))
}

pub(in crate::canvas) fn inspect(source: Arc<gpui_kit::Image>, split: bool) -> Result<(Arc<gpui_kit::Image>, Info)> {
    let (image, rotated) = upright(&source.bytes, Limits::default())?;
    let info = Info { size: (image.width(), image.height()), grid: split.then(|| Grid::detect(&image)) };
    if !rotated {
        return Ok((source, info));
    }
    let data = raster::png(&image.into_rgba8())?;
    Ok((Arc::new(gpui_kit::Image::from_bytes(gpui_kit::ImageFormat::Png, data)), info))
}

fn crop(image: &DynamicImage, frame: Frame) -> DynamicImage {
    let axis = |start: f32, span: f32, size: u32| {
        let first = ((start * size as f32).round() as u32).min(size - 1);
        let last = (((start + span) * size as f32).round() as u32).clamp(first + 1, size);
        (first, last - first)
    };
    let (x, w) = axis(frame.x, frame.w, image.width());
    let (y, h) = axis(frame.y, frame.h, image.height());
    image.crop_imm(x, y, w, h)
}

pub(in crate::canvas) fn image_file(image: image::RgbaImage, label: &str) -> Result<UploadFile> {
    let mut file = raster::picture(image, false)?;
    let extension = if file.mime.as_deref() == Some("image/jpeg") { "jpg" } else { "png" };
    file.name = format!("{label}.{extension}");
    Ok(file)
}

impl Picture {
    pub(in crate::canvas) fn files(self, data: &[u8], name: &str) -> Result<Vec<(usize, UploadFile)>> {
        let (image, _) = upright(data, Limits::default())?;
        ensure!(image.width() > 0 && image.height() > 0);
        let encode = |part: DynamicImage, suffix: String| image_file(part.into_rgba8(), &format!("{name} {suffix}"));
        let (result, suffix) = match self {
            Self::Crop(frame) => (crop(&image, frame), "cropped"),
            Self::Split(_, frames) => {
                return frames
                    .into_iter()
                    .map(|(i, frame)| encode(crop(&image, frame), (i + 1).to_string()).map(|file| (i, file)))
                    .collect();
            }
            Self::Left => (image.rotate270(), "rotated"),
            Self::Right => (image.rotate90(), "rotated"),
            Self::Horizontal => (image.fliph(), "flipped"),
            Self::Vertical => (image.flipv(), "flipped"),
            Self::Annotate(drawing) => {
                let result = raster::overlay(image, &drawing)?;
                return Ok(vec![(0, encode(result, super::t("desktop.canvas.photo.annotated"))?)]);
            }
        };
        Ok(vec![(0, encode(result, super::t(&format!("canvas.picture.{suffix}")))?)])
    }
}

pub(super) struct Grid {
    pub columns: Vec<f32>,
    pub rows: Vec<f32>,
    pub skipped: u32,
    pub edited: bool,
}

impl Grid {
    pub fn even(columns: usize, rows: usize) -> Self {
        let lines = |n: usize| (1..n).map(|i| i as f32 / n as f32).collect();
        Self { columns: lines(columns), rows: lines(rows), skipped: 0, edited: false }
    }

    pub fn total(&self) -> usize {
        (self.columns.len() + 1) * (self.rows.len() + 1)
    }

    pub fn cell(&self, i: usize) -> Frame {
        let cols = self.columns.len() + 1;
        let axis = |lines: &[f32], at: usize| {
            let from = if at == 0 { 0. } else { lines[at - 1] };
            (from, lines.get(at).copied().unwrap_or(1.) - from)
        };
        let (x, w) = axis(&self.columns, i % cols);
        let (y, h) = axis(&self.rows, i / cols);
        Frame { x, y, w, h }
    }

    pub fn chosen(&self) -> Vec<(usize, Frame)> {
        (0..self.total()).filter(|i| self.skipped & (1 << i) == 0).map(|i| (i, self.cell(i))).collect()
    }

    pub fn set_line(&mut self, vertical: bool, i: usize, at: f32) {
        let lines = if vertical { &mut self.columns } else { &mut self.rows };
        let before = if i == 0 { 0. } else { lines[i - 1] };
        let after = lines.get(i + 1).copied().unwrap_or(1.);
        lines[i] = at.max(before + 0.03).min(after - 0.03);
        self.edited = true;
    }

    fn detect(image: &DynamicImage) -> Self {
        let small = image.resize_exact(PROBE as u32, PROBE as u32, FilterType::Triangle).into_rgb8();
        let light = |x, y| {
            let [r, g, b] = small.get_pixel(x as u32, y as u32).0;
            f32::from(r) * 0.299 + f32::from(g) * 0.587 + f32::from(b) * 0.114
        };
        let mut columns = Profile::new();
        let mut rows = Profile::new();
        for i in 1..PROBE {
            for j in 0..PROBE {
                let across = (light(i, j) - light(i - 1, j)).abs();
                let down = (light(j, i) - light(j, i - 1)).abs();
                columns.changes[i] += across;
                rows.texture[j] += across;
                rows.changes[i] += down;
                columns.texture[j] += down;
            }
        }
        let mut best = Self::even(2, 2);
        let mut score = 0.;
        for n in [3, 2] {
            let mut grid = Self::even(n, n);
            let strength = columns.find(&mut grid.columns).min(rows.find(&mut grid.rows));
            if strength >= 2.5 && strength > score {
                score = strength;
                best = grid;
            }
        }
        best
    }
}

const PROBE: usize = 240;

struct Profile {
    changes: [f32; PROBE],
    texture: [f32; PROBE],
}

impl Profile {
    fn new() -> Self {
        Self { changes: [0.; PROBE], texture: [0.; PROBE] }
    }

    // 等分位置附近取亮度突变最大处。两条边界之间纹理平坦时，分割线落在间隔中央
    fn find(&self, lines: &mut [f32]) -> f32 {
        let median = |mut samples: [f32; PROBE]| *samples.select_nth_unstable_by(PROBE / 2, f32::total_cmp).1;
        let baseline = median(self.changes).max(1.);
        let quiet = median(self.texture) * 0.25;
        let mut score = f32::INFINITY;
        for line in lines {
            let center = (*line * PROBE as f32).round() as usize;
            let mut at = center;
            for i in center - 7..=center + 7 {
                if self.changes[i] > self.changes[at] {
                    at = i;
                }
            }
            score = score.min(self.changes[at] / baseline);
            let mut other = at;
            for i in at - 14..=at + 14 {
                if self.changes[i] >= self.changes[at] * 0.5
                    && i.abs_diff(at) > other.abs_diff(at)
                    && ((at.min(i) + 1)..(at.max(i) - 1)).all(|j| self.texture[j] <= quiet)
                {
                    other = i;
                }
            }
            *line = (at + other) as f32 / (2 * PROBE) as f32;
        }
        score
    }
}
