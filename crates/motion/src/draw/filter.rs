//! 滤镜只处理当前一次绘制的预乘像素。裁剪与背景合成在滤镜之后进行

use super::*;
use svgtypes::{FilterValue, FilterValueListParser, Length, LengthUnit};

type Matrix = [[f32; 4]; 3];

pub(super) enum Effect {
    Color(Matrix),
    Opacity(u16),
    Blur(usize),
    Shadow(f32, f32, usize, Color),
}

fn pixels(value: Length) -> Option<f32> {
    matches!(value.unit, LengthUnit::Px | LengthUnit::None).then_some(value.number.clamp(-1e6, 1e6) as f32)
}

fn gain(scale: f32, bias: f32) -> Matrix {
    [[scale, 0., 0., bias], [0., scale, 0., bias], [0., 0., scale, bias]]
}

fn saturation(amount: f32) -> Matrix {
    let mut m = gain(amount, 0.);
    for row in &mut m {
        for (v, weight) in row.iter_mut().zip([0.213, 0.715, 0.072]) {
            *v += (1. - amount) * weight;
        }
    }
    m
}

pub(super) fn parse(text: &str) -> Option<Rc<[Effect]>> {
    use FilterValue::*;
    if text.len() > 512 || text.trim().is_empty() {
        return None;
    }
    let mut result = Vec::new();
    for function in FilterValueListParser::from(text) {
        if result.len() == 8 {
            return None;
        }
        let next = match function.ok()? {
            Url(_) => return None,
            Blur(r) => Effect::Blur(pixels(r)?.round().min(64.) as usize),
            DropShadow { color, dx, dy, std_dev } => {
                let color = color.map_or(Color::BLACK, |c| Color::from_rgba8(c.red, c.green, c.blue, c.alpha));
                Effect::Shadow(pixels(dx)?, pixels(dy)?, pixels(std_dev)?.round().min(64.) as usize, color)
            }
            Opacity(v) => Effect::Opacity((v.min(1.) * 255.).round() as u16),
            Brightness(v) => Effect::Color(gain(v.min(1e6) as f32, 0.)),
            Contrast(v) => {
                let v = v.min(1e6) as f32;
                Effect::Color(gain(v, (1. - v) * 0.5))
            }
            Invert(v) => {
                let v = v.min(1.) as f32;
                Effect::Color(gain(1. - 2. * v, v))
            }
            Saturate(v) => Effect::Color(saturation(v.min(1e6) as f32)),
            Grayscale(v) => Effect::Color(saturation(1. - v.min(1.) as f32)),
            Sepia(v) => {
                let v = v.min(1.) as f32;
                let mut m = gain(1. - v, 0.);
                for (row, weights) in m.iter_mut().zip([[0.393, 0.769, 0.189], [0.349, 0.686, 0.168], [0.272, 0.534, 0.131]]) {
                    for (x, weight) in row.iter_mut().zip(weights) {
                        *x += v * weight;
                    }
                }
                Effect::Color(m)
            }
            HueRotate(angle) => {
                let (s, c) = (angle.to_degrees().rem_euclid(360.) as f32).to_radians().sin_cos();
                let mut m = saturation(c);
                for (row, weights) in m.iter_mut().zip([[-0.213, -0.715, 0.928], [0.143, 0.140, -0.283], [-0.787, 0.715, 0.072]]) {
                    for (x, weight) in row.iter_mut().zip(weights) {
                        *x += s * weight;
                    }
                }
                Effect::Color(m)
            }
        };
        result.push(next);
    }
    Some(result.into())
}

impl Effect {
    fn margin(&self) -> f32 {
        match self {
            Self::Blur(r) => (3 * r) as f32,
            Self::Shadow(x, y, r, _) => (3 * r) as f32 + x.abs().max(y.abs()),
            _ => 0.,
        }
    }

    fn apply(&self, layer: &mut Pixmap) {
        match *self {
            Self::Color(matrix) => {
                for pixel in layer.data_mut().as_chunks_mut::<4>().0 {
                    if pixel[3] == 0 {
                        continue;
                    }
                    let [r, g, b, a] = pixel.map(f32::from);
                    for (v, [x, y, z, offset]) in pixel.iter_mut().zip(matrix) {
                        *v = (x * r + y * g + z * b + offset * a).clamp(0., a).round() as u8;
                    }
                }
            }
            Self::Opacity(alpha) => {
                for v in layer.data_mut() {
                    *v = ((u16::from(*v) * alpha + 127) / 255) as u8;
                }
            }
            Self::Blur(r) => shadow::blur(layer, r),
            Self::Shadow(x, y, r, color) => {
                let mut shade = layer.clone();
                shadow::tint(&mut shade, r, color);
                let paint = PixmapPaint { blend_mode: BlendMode::DestinationOver, quality: FilterQuality::Bilinear, ..Default::default() };
                layer.draw_pixmap(0, 0, shade.as_ref(), &paint, Transform::from_translate(x, y), None);
            }
        }
    }
}

impl State {
    pub(super) fn compose(&self, target: &mut Pixmap, bounds: Rect, draw: impl FnOnce(&Self, &mut Pixmap, Transform)) {
        // 这些合成模式下，源图形以外的透明像素也会清除目标
        use BlendMode::*;
        let full = matches!(self.blend, Source | SourceIn | SourceOut | DestinationIn | DestinationAtop);
        if !full && self.filters.is_empty() {
            return draw(self, target, Transform::identity());
        }
        let Some(screen) = IntRect::from_xywh(0, 0, target.width(), target.height()) else { return };
        let area = if full || self.has_shadow() {
            screen
        } else {
            let margin = 1. + self.filters.iter().map(Effect::margin).sum::<f32>();
            let Some(r) = bounds.outset(margin, margin).and_then(|r| r.intersect(&screen.to_rect())).and_then(|r| r.round_out()) else {
                return;
            };
            r
        };
        let Some(mut layer) = Pixmap::new(area.width(), area.height()) else { return };
        let mut state = self.clone();
        state.blend = SourceOver;
        state.mask = None;
        draw(&state, &mut layer, Transform::from_translate(-area.x() as f32, -area.y() as f32));
        for effect in self.filters.iter() {
            effect.apply(&mut layer);
        }
        let paint = PixmapPaint { blend_mode: self.blend, ..Default::default() };
        target.draw_pixmap(area.x(), area.y(), layer.as_ref(), &paint, Transform::identity(), self.mask.as_deref());
    }
}
