//! 点阵底纹：若干格预先画成一张图，平铺在区域内

use std::{cell::RefCell, sync::Arc};

use gpui_kit::*;

/// 一张图的边长上限，单位为设备像素
const SIDE: u32 = 512;

/// 点阵的样式
pub struct Dots {
    /// 相邻两点的距离
    pub step: f32,
    /// 点的直径或边长
    pub size: f32,
    pub round: bool,
    pub color: Rgba,
}

/// 决定一张图内容的全部参数，长度单位为设备像素
#[derive(Clone, Copy, PartialEq)]
struct Key {
    cell: u32,
    dot: u32,
    round: bool,
    color: [u8; 4],
}

thread_local! {
    static TILE: RefCell<Option<(Key, Arc<RenderImage>)>> = const { RefCell::new(None) };
}

impl Key {
    fn cells(self) -> u32 {
        (SIDE / self.cell).max(1)
    }

    /// 点在格子内的起始位置
    fn inset(self) -> u32 {
        (self.cell - self.dot) / 2
    }

    /// 格子内一个像素的颜色，按 GPUI 图片的 BGRA 排列
    fn pixel(self, x: u32, y: u32) -> [u8; 4] {
        let [red, green, blue, alpha] = self.color;
        let (x, y) = (x.wrapping_sub(self.inset()), y.wrapping_sub(self.inset()));
        let radius = self.dot as f32 / 2.;
        let cover = if x >= self.dot || y >= self.dot {
            0.
        } else if self.round {
            (radius + 0.5 - (x as f32 + 0.5 - radius).hypot(y as f32 + 0.5 - radius)).clamp(0., 1.)
        } else {
            1.
        };

        [blue, green, red, (f32::from(alpha) * cover).round() as u8]
    }

    /// 只逐像素计算一格，其余整块复制
    fn draw(self) -> Arc<RenderImage> {
        let (cells, side) = (self.cells(), self.cell * self.cells());
        let mut band = Vec::with_capacity((self.cell * side * 4) as usize);

        for y in 0..self.cell {
            let line: Vec<u8> = (0..self.cell).flat_map(|x| self.pixel(x, y)).collect();
            band.extend(line.repeat(cells as usize));
        }

        let pixels = image::RgbaImage::from_raw(side, side, band.repeat(cells as usize)).expect("tile size matches");

        Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(pixels)]))
    }

    /// 取这张图，参数不变时沿用上一帧的
    fn tile(self) -> Arc<RenderImage> {
        TILE.with_borrow_mut(|tile| match tile {
            Some((key, image)) if *key == self => image.clone(),
            _ => tile.insert((self, self.draw())).1.clone(),
        })
    }
}

impl Dots {
    /// 在 `bounds` 内铺满点阵，`center` 为其中一点的中心，相对 `bounds` 的左上角
    pub fn paint(&self, bounds: Bounds<Pixels>, center: (f32, f32), window: &mut Window) {
        let factor = window.scale_factor();
        let dot = (self.size * factor).round().max(1.) as u32;
        let Rgba { r, g, b, a } = self.color;
        let key = Key {
            cell: ((self.step * factor).round() as u32).max(dot),
            dot,
            round: self.round,
            color: [r, g, b, a].map(|channel| (channel * 255.).round() as u8),
        };
        let image = key.tile();
        let side = self.step * key.cells() as f32;
        let middle = (key.inset() as f32 + dot as f32 / 2.) * self.step / key.cell as f32;
        let start = |center: f32| (center - middle).rem_euclid(side) - side;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let mut y = start(center.1);

            while y < height {
                let mut x = start(center.0);

                while x < width {
                    let area = Bounds::new(bounds.origin + point(px(x), px(y)), size(px(side), px(side)));
                    let _ = window.paint_image(area, area, Corners::default(), image.clone(), 0, false);
                    x += side;
                }
                y += side;
            }
        });
    }
}
