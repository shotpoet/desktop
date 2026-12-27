//! 画笔属性、渐变、合成和变换矩阵

use super::*;

fn color(value: &Value) -> Option<Color> {
    let text = value.as_str()?.trim();
    if text.eq_ignore_ascii_case("transparent") {
        return Some(Color::TRANSPARENT);
    }
    let c: svgtypes::Color = text.parse().ok()?;
    Some(Color::from_rgba8(c.red, c.green, c.blue, c.alpha))
}

fn brush(value: &Value) -> Option<Shader<'static>> {
    if let Some(c) = color(value) {
        return Some(Shader::SolidColor(c));
    }
    let args = value["args"].as_array()?;
    let point = |i| Point::from_xy(n(args, i), n(args, i + 1));
    let mut stops =
        value["stops"].as_array()?.iter().take(128).filter_map(|s| Some((s[0].as_f64()? as f32, color(&s[1])?))).collect::<Vec<_>>();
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
            "font" => self.font = text.chars().take(256).collect(),
            "letterSpacing" => self.spacing = text.chars().take(32).collect(),
            "textAlign" => self.align = text.to_owned(),
            "textBaseline" => self.baseline = text.to_owned(),
            "imageSmoothingEnabled" => self.smooth = value != false,
            "shadowColor" => self.shadow = color(value).unwrap_or(Color::TRANSPARENT),
            "shadowOffsetX" => self.offset.0 = num,
            "shadowOffsetY" => self.offset.1 = num,
            "shadowBlur" => self.blur = num.clamp(0., 128.),
            "translate" => self.ts = self.ts.pre_translate(num, n(args, 1)),
            "rotate" => self.ts = self.ts.pre_rotate(num.to_degrees()),
            "scale" => self.ts = self.ts.pre_scale(num, n(args, 1)),
            "resetTransform" => self.ts = Transform::identity(),
            "transform" | "setTransform" => {
                let row = |k: &str, i, fallback| {
                    value
                        .get(k)
                        .and_then(Value::as_f64)
                        .map(|v| (v as f32).clamp(-1e6, 1e6))
                        .unwrap_or_else(|| if i < args.len() && !value.is_object() { n(args, i) } else { fallback })
                };
                let tr = Transform::from_row(
                    row("a", 0, 1.),
                    row("b", 1, 0.),
                    row("c", 2, 0.),
                    row("d", 3, 1.),
                    row("e", 4, 0.),
                    row("f", 5, 0.),
                );
                self.ts = if op == "setTransform" { tr } else { self.ts.pre_concat(tr) };
            }
            _ => return false,
        }
        true
    }
}
