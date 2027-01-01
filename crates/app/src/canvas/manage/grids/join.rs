//! 把分镜组的画面按宫格拼成一张图片，放到画框右侧

use image::{DynamicImage, Limits, Rgba as Pixel, RgbaImage, imageops};
use shotpoet_core::api::library::UploadFile;

use super::*;
use crate::canvas::media::Original;
use crate::canvas::repaint::{image_file, overlay, upright};

/// 格子之间的白线占长边的比例
const LINE: f32 = 0.004;
const PAPER: Pixel<u8> = Pixel([255, 255, 255, 255]);
const BLANK: Pixel<u8> = Pixel([234, 229, 220, 255]);

/// 各格在图片里的位置
struct Sheet {
    size: (u32, u32),
    cells: Vec<(u32, u32, u32, u32)>,
}

impl Sheet {
    fn new(grid: &Grid, count: usize) -> Self {
        let (w, h) = grid.cell();
        let (columns, rows) = (grid.columns as f32, grid.rows_for(count) as f32);
        let long = grid.size as f32 * 1024.;
        let line = (long * LINE).round().max(2.);
        let scale = ((long - line * (columns - 1.)) / (columns * w)).min((long - line * (rows - 1.)) / (rows * h));
        let (w, h) = ((w * scale).floor().max(1.), (h * scale).floor().max(1.));
        let size = ((columns * w + line * (columns - 1.)) as u32, (rows * h + line * (rows - 1.)) as u32);
        let cells = (0..grid.columns * grid.rows_for(count))
            .map(|index| {
                let (column, row) = ((index % grid.columns) as f32, (index / grid.columns) as f32);
                ((column * (w + line)) as u32, (row * (h + line)) as u32, w as u32, h as u32)
            })
            .collect();
        Self { size, cells }
    }

    fn numbers(&self, filled: usize) -> String {
        let (width, height) = self.size;
        let marks: String = self.cells[..filled.min(self.cells.len())]
            .iter()
            .enumerate()
            .map(|(index, &(x, y, w, h))| {
                let side = w.min(h) as f32 * 0.115;
                let (x, y, w) = (x as f32 + side * 0.5, y as f32 + side * 0.5, side * 1.1);
                format!(
                    "<rect x='{x}' y='{y}' width='{w}' height='{side}' rx='{}' fill='#000' fill-opacity='.62'/>\
                     <text x='{}' y='{}' font-family='Helvetica Neue, Arial, sans-serif' font-size='{}' font-weight='500' \
                     text-anchor='middle' fill='#fff'>{:02}</text>",
                    side * 0.25,
                    x + w / 2.,
                    y + side * 0.69,
                    side * 0.54,
                    index + 1,
                )
            })
            .collect();
        format!("<svg xmlns='http://www.w3.org/2000/svg' width='{width}' height='{height}'>{marks}</svg>")
    }

    fn draw(&self, pictures: Vec<Option<Vec<u8>>>, numbers: bool, name: &str) -> anyhow::Result<UploadFile> {
        let mut sheet = RgbaImage::from_pixel(self.size.0, self.size.1, PAPER);
        let count = pictures.len();
        let mut pictures = pictures.into_iter();
        for &(x, y, w, h) in &self.cells {
            let image = match pictures.next().flatten() {
                Some(data) => upright(&data, Limits::default())?.0.resize_to_fill(w, h, imageops::FilterType::Lanczos3).into_rgba8(),
                None => RgbaImage::from_pixel(w, h, BLANK),
            };
            imageops::overlay(&mut sheet, &image, i64::from(x), i64::from(y));
        }
        let mut sheet = DynamicImage::ImageRgba8(sheet);
        if numbers {
            sheet = overlay(sheet, &self.numbers(count))?;
        }
        image_file(sheet.into_rgba8(), name)
    }
}

impl Canvas {
    pub(in crate::canvas) fn can_join(&self, frame: &str) -> bool {
        self.owner()
            && self.manage.joining.is_none()
            && self.grid_members(frame).iter().filter_map(|id| self.node(id)).any(|node| Original::still(node).is_some())
    }

    pub(in crate::canvas) fn join_grid(&mut self, frame: &str, cx: &mut Context<Self>) {
        if !self.can_join(frame) || self.closing {
            return;
        }
        let (Some(grid), Some(area)) = (self.grid(frame).cloned(), self.frame_boxes.get(frame).copied()) else { return };
        let title = self.frames.iter().find(|item| key(item) == frame).and_then(|item| item["title"].as_str()).unwrap_or_default();
        let name = if title.is_empty() { t("canvas.frames.untitled") } else { title.replace(['/', '\\', ':'], " ") };
        let stills: Vec<_> = self.grid_members(frame).iter().filter_map(|id| self.node(id)).map(Original::still).collect();
        let sheet = Sheet::new(&grid, stills.len());
        let (w, h) = layout::fit(f64::from(sheet.size.0) / f64::from(sheet.size.1));
        let workspace = self.store.read(cx).local.as_ref().map(|local| local.workspace.clone());
        let client = self.client(cx);
        let epoch = self.access_epoch;
        self.manage.joining = Some(frame.to_owned());
        toast::show(cx, t("desktop.canvas.group.joining"), true);
        cx.notify();
        let work = shotpoet_core::spawn(async move {
            use futures::{StreamExt, stream};
            let wanted = stills.iter().flatten().count();
            let pictures: Vec<_> = stream::iter(stills)
                .map(|still| {
                    let (client, workspace) = (client.clone(), workspace.clone());
                    async move { still?.load(&client, workspace).await.map(|image| image.bytes.clone()) }
                })
                .buffered(4)
                .collect()
                .await;
            if pictures.iter().flatten().count() < wanted {
                return None;
            }
            let draw = move || sheet.draw(pictures, grid.numbers, &name);
            tokio::task::spawn_blocking(draw).await.ok()?.ok()
        });
        cx.spawn(async move |this, cx| {
            let file = work.await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                this.manage.joining = None;
                cx.notify();
                if epoch != this.access_epoch {
                    return;
                }
                match file {
                    Some(file) => {
                        let at = this.screen(area.x + area.w + 160. + w / 2., area.y + h / 2.);
                        this.upload_files(vec![file], at, cx);
                    }
                    None => toast::error(cx, t("desktop.canvas.group.joinFailed")),
                }
            });
        })
        .detach();
    }
}
