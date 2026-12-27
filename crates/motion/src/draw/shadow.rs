//! 在阴影覆盖区域内对透明度做三次可分离的方框模糊

use super::*;

fn spread<const N: usize>(src: &[u8], dest: &mut [u8], width: usize, height: usize, r: usize) {
    let span = (r * 2 + 1) as u32;
    for (y, row) in src.chunks_exact(width * N).enumerate() {
        let mut sum = [0u32; N];
        for pixel in row.as_chunks::<N>().0.iter().take(r) {
            for k in 0..N {
                sum[k] += u32::from(pixel[k]);
            }
        }
        for x in 0..width {
            for k in 0..N {
                if x + r < width {
                    sum[k] += u32::from(row[(x + r) * N + k]);
                }
                if x > r {
                    sum[k] -= u32::from(row[(x - r - 1) * N + k]);
                }
                dest[(x * height + y) * N + k] = ((sum[k] + span / 2) / span) as u8;
            }
        }
    }
}

fn smooth<const N: usize>(data: &mut [u8], w: usize, h: usize, radius: usize) {
    if radius == 0 {
        return;
    }
    let mut scratch = vec![0; data.len()];
    for _ in 0..3 {
        spread::<N>(data, &mut scratch, w, h, radius);
        spread::<N>(&scratch, data, h, w, radius);
    }
}

pub(super) fn blur(layer: &mut Pixmap, radius: usize) {
    let (w, h) = (layer.width() as usize, layer.height() as usize);
    smooth::<4>(layer.data_mut(), w, h, radius);
}

pub(super) fn tint(layer: &mut Pixmap, radius: usize, color: Color) {
    let mut mask: Vec<_> = layer.pixels().iter().map(|pixel| pixel.alpha()).collect();
    smooth::<1>(&mut mask, layer.width() as usize, layer.height() as usize, radius);
    let tint = color.premultiply().to_color_u8();
    let rgba = [tint.red(), tint.green(), tint.blue(), tint.alpha()];
    for (pixel, opacity) in layer.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(mask) {
        *pixel = rgba.map(|channel| ((u16::from(channel) * u16::from(opacity) + 127) / 255) as u8);
    }
}

impl State {
    pub(super) fn has_shadow(&self) -> bool {
        self.shadow.alpha() > 0. && (self.blur > 0. || self.offset != (0., 0.))
    }

    pub(super) fn draw_shadow(&self, target: &mut Pixmap, bounds: Rect, stroke: f32, draw: impl FnOnce(&mut Pixmap, Transform)) {
        let radius = (self.blur * 0.5).round() as usize;
        let reach = (3 * radius + 1) as f32;
        let margin = reach + stroke;
        let (dx, dy) = self.offset;
        let left = (bounds.left() + dx - margin).floor().max(-reach);
        let top = (bounds.top() + dy - margin).floor().max(-reach);
        let right = (bounds.right() + dx + margin).ceil().min(target.width() as f32 + reach);
        let bottom = (bounds.bottom() + dy + margin).ceil().min(target.height() as f32 + reach);
        if left >= right || top >= bottom {
            return;
        }
        let (w, h) = ((right - left) as usize, (bottom - top) as usize);
        let Some(mut tmp) = Pixmap::new(w as u32, h as u32) else { return };
        draw(&mut tmp, Transform::from_translate(dx - left, dy - top));
        tint(&mut tmp, radius, self.shadow);
        let paint = PixmapPaint { blend_mode: self.blend, ..Default::default() };
        target.draw_pixmap(left as i32, top as i32, tmp.as_ref(), &paint, Transform::identity(), self.mask.as_deref());
    }
}
