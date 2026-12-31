//! 画笔属性、渐变、合成和变换矩阵

use super::*;

fn color(value: &Value) -> Option<Color> {
    let text = value.as_str()?.trim();
    if text.eq_ignore_ascii_case("transparent") {
        return Some(Color::TRANSPARENT);
    }
    if let Some(c) = oklab(text) {
        return Some(c);
    }
    let c: svgtypes::Color = text.parse().ok()?;
    Some(Color::from_rgba8(c.red, c.green, c.blue, c.alpha))
}

/// 解析 `oklab()` 与 `oklch()`，超出 sRGB 的分量直接截断
fn oklab(text: &str) -> Option<Color> {
    let (name, args) = text.strip_suffix(')')?.split_once('(')?;
    let polar = name.eq_ignore_ascii_case("oklch");
    if !polar && !name.eq_ignore_ascii_case("oklab") {
        return None;
    }
    let args = args.split(|c: char| c.is_whitespace() || c == '/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
    if !matches!(args.len(), 3 | 4) {
        return None;
    }
    let number = |i: usize, full: f32| match args.get(i) {
        None => Some(1.),
        Some(&"none") => Some(0.),
        Some(s) => match s.strip_suffix('%') {
            Some(percent) => percent.parse::<f32>().ok().map(|v| v / 100. * full),
            None => s.strip_suffix("deg").unwrap_or(s).parse().ok(),
        },
    };
    let (light, mut a, mut b) = (number(0, 1.)?.clamp(0., 1.), number(1, 0.4)?, number(2, 0.4)?);
    if polar {
        let (sin, cos) = b.to_radians().sin_cos();
        (a, b) = (a.max(0.) * cos, a.max(0.) * sin);
    }
    let l = (light + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m = (light - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s = (light - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let encode = |v: f32| if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1. / 2.4) - 0.055 }.clamp(0., 1.);
    Color::from_rgba(
        encode(4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s),
        encode(-1.268_438 * l + 2.609_757_4 * m - 0.341_319_4 * s),
        encode(-0.004_196_086_3 * l - 0.703_418_6 * m + 1.707_614_7 * s),
        number(3, 1.)?.clamp(0., 1.),
    )
}

#[derive(Clone)]
pub(super) enum Brush {
    Color(Shader<'static>),
    Tile { index: usize, ts: Transform, x: bool, y: bool },
}

impl Brush {
    pub(super) fn resolve<'a>(&self, images: &'a [Cow<'_, Pixmap>], state: &State, bounds: Rect) -> Option<(Shader<'a>, Option<Path>)> {
        let (index, ts, x, y) = match self {
            Self::Color(shader) => return Some((shader.clone(), None)),
            &Self::Tile { index, ts, x, y } => (index, ts, x, y),
        };
        let image: &Pixmap = images.get(index)?;
        let transform = ts.post_concat(state.ts);
        let inverse = transform.invert()?;
        let quality = if state.smooth { FilterQuality::Bilinear } else { FilterQuality::Nearest };
        let shader = Pattern::new(image.as_ref(), SpreadMode::Repeat, quality, 1., ts);
        if x && y {
            return Some((shader, None));
        }
        // 在图案坐标系内裁掉不平铺的方向，再随图案一起旋转或缩放
        let extent = bounds.outset(1., 1.)?.transform(inverse)?;
        let (left, right) = if x { (extent.left(), extent.right()) } else { (0., image.width() as f32) };
        let (top, bottom) = if y { (extent.top(), extent.bottom()) } else { (0., image.height() as f32) };
        let region = PathBuilder::from_rect(Rect::from_ltrb(left, top, right, bottom)?).transform(transform)?;
        Some((shader, Some(region)))
    }
}

fn brush(value: &Value) -> Option<Brush> {
    if let Some(c) = color(value) {
        return Some(Brush::Color(Shader::SolidColor(c)));
    }
    let args = value["args"].as_array()?;
    if value["kind"] == "pattern" {
        let index = usize::try_from(value["index"].as_u64()?).ok()?;
        let repeat = value["repetition"].as_str()?;
        return Some(Brush::Tile {
            index,
            ts: geometry::matrix(args),
            x: matches!(repeat, "repeat" | "repeat-x"),
            y: matches!(repeat, "repeat" | "repeat-y"),
        });
    }
    let point = |i| Point::from_xy(n(args, i), n(args, i + 1));
    let mut stops =
        value["stops"].as_array()?.iter().take(128).filter_map(|s| Some((s[0].as_f64()? as f32, color(&s[1])?))).collect::<Vec<_>>();
    if stops.is_empty() {
        return Some(Brush::Color(Shader::SolidColor(Color::TRANSPARENT)));
    }
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
    let stops = stops.into_iter().map(|(at, c)| GradientStop::new(at.clamp(0., 1.), c)).collect();
    let mode = SpreadMode::Pad;
    let identity = Transform::identity();
    match value["kind"].as_str()? {
        "linear" => LinearGradient::new(point(0), point(2), stops, mode, identity),
        "radial" => RadialGradient::new(point(0), n(args, 2), point(3), n(args, 5), stops, mode, identity),
        "conic" => {
            let p = point(1);
            SweepGradient::new(p, 0., 360., stops, mode, Transform::from_rotate_at(n(args, 0).to_degrees(), p.x, p.y))
        }
        _ => None,
    }
    .map(Brush::Color)
}

fn composite(mode: &str) -> BlendMode {
    use BlendMode::*;
    match mode {
        "copy" => Source,
        "source-in" => SourceIn,
        "source-out" => SourceOut,
        "source-atop" => SourceAtop,
        "destination-in" => DestinationIn,
        "destination-out" => DestinationOut,
        "destination-atop" => DestinationAtop,
        "destination-over" => DestinationOver,
        "lighter" => Plus,
        "xor" => Xor,
        "screen" => Screen,
        "multiply" => Multiply,
        "overlay" => Overlay,
        "darken" => Darken,
        "lighten" => Lighten,
        "color-dodge" => ColorDodge,
        "color-burn" => ColorBurn,
        "hard-light" => HardLight,
        "soft-light" => SoftLight,
        "difference" => Difference,
        "exclusion" => Exclusion,
        "hue" => Hue,
        "saturation" => Saturation,
        "color" => Color,
        "luminosity" => Luminosity,
        _ => SourceOver,
    }
}

impl State {
    pub(super) fn property(&mut self, op: &str, value: &Value, args: &[Value]) -> bool {
        let text = value.as_str().unwrap_or("");
        let num = n(args, 0);
        match op {
            "fillStyle" | "strokeStyle" => {
                if let Some(next) = brush(value) {
                    if op == "fillStyle" {
                        self.fill = next;
                    } else {
                        self.ink = next;
                    }
                }
            }
            "lineCap" => {
                self.stroke.line_cap = match text {
                    "round" => LineCap::Round,
                    "square" => LineCap::Square,
                    _ => LineCap::Butt,
                }
            }
            "lineJoin" => {
                self.stroke.line_join = match text {
                    "round" => LineJoin::Round,
                    "bevel" => LineJoin::Bevel,
                    _ => LineJoin::Miter,
                }
            }
            "miterLimit" => self.stroke.miter_limit = num.clamp(1., 100.),
            "lineWidth" => {
                if num > 0. {
                    self.stroke.width = num.min(8192.);
                }
            }
            "lineDashOffset" => self.dash_offset = num,
            "dash" => {
                self.dash = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(128)
                    .filter_map(Value::as_f64)
                    .map(|v| (v as f32).clamp(0., 32768.))
                    .collect();
                if self.dash.len() % 2 == 1 {
                    self.dash.extend_from_within(..);
                }
            }
            "globalAlpha" => self.alpha = num.clamp(0., 1.),
            "globalCompositeOperation" => self.blend = composite(text),
            "filter" => {
                if let Some(filters) = filter::parse(text) {
                    self.filters = filters;
                }
            }
            "font" => self.font = text.chars().take(256).collect(),
            "letterSpacing" => self.spacing = text.chars().take(32).collect(),
            "textAlign" => self.align = text.to_owned(),
            "textBaseline" => self.baseline = text.to_owned(),
            "imageSmoothingEnabled" => self.smooth = value != false,
            "shadowColor" => self.shadow = color(value).unwrap_or(Color::TRANSPARENT),
            "shadowOffsetX" => self.offset.0 = num,
            "shadowOffsetY" => self.offset.1 = num,
            "shadowBlur" => self.blur = num.clamp(0., 128.),
            "setTransform" => self.ts = geometry::matrix(args),
            _ => return false,
        }
        true
    }
}
