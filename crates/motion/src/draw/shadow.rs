//! 在阴影覆盖区域内对透明度做三次可分离的方框模糊

use super::*;

fn spread(src: &[u8], dest: &mut [u8], width: usize, height: usize, r: usize) {
    let span = (r * 2 + 1) as u32;
    for (y, row) in src.chunks_exact(width).enumerate() {
        let mut sum: u32 = row[..r.min(width)].iter().map(|&a| u32::from(a)).sum();
        for x in 0..width {
            if x + r < width {
                sum += u32::from(row[x + r]);
            }
            if x > r {
                sum -= u32::from(row[x - r - 1]);
            }
            dest[x * height + y] = ((sum + span / 2) / span) as u8;
        }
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
        let mut mask: Vec<_> = tmp.pixels().iter().map(|pixel| pixel.alpha()).collect();
        if radius > 0 {
            let mut scratch = vec![0; w * h];
            for _ in 0..3 {
                spread(&mask, &mut scratch, w, h, radius);
                spread(&scratch, &mut mask, h, w, radius);
            }
        }
        let tint = self.shadow.premultiply().to_color_u8();
        let rgba = [tint.red(), tint.green(), tint.blue(), tint.alpha()];
        for (pixel, opacity) in tmp.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(mask) {
            *pixel = rgba.map(|channel| ((u16::from(channel) * u16::from(opacity) + 127) / 255) as u8);
        }
        let paint = PixmapPaint { blend_mode: self.blend, ..Default::default() };
        target.draw_pixmap(left as i32, top as i32, tmp.as_ref(), &paint, Transform::identity(), self.mask.as_deref());
    }
}
