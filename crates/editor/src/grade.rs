//! 调色：亮度、对比度、饱和度、色温、色调、高光、阴影与滤镜预设，预览与导出共用，取值与网站合成器的着色器一致

use crate::model::ColorAdjust;

/// 滤镜预设，顺序即界面里的顺序
pub const FILTER_PRESETS: [&str; 8] = ["vivid", "warm", "cool", "mono", "noir", "vintage", "film", "fade"];

/// 一段画面的调色参数
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Grade {
    brightness: f32,
    contrast: f32,
    saturation: f32,
    temperature: f32,
    tint: f32,
    highlights: f32,
    shadows: f32,
    filter: Option<usize>,
    strength: f32,
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}

fn luma([r, g, b]: [f32; 3]) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

/// 离灰度的距离乘以 `amount`
fn saturate(rgb: [f32; 3], amount: f32) -> [f32; 3] {
    let l = luma(rgb);

    rgb.map(|value| l + (value - l) * amount)
}

fn filtered(preset: usize, rgb: [f32; 3]) -> [f32; 3] {
    let [r, g, b] = rgb;
    let l = luma(rgb);

    match FILTER_PRESETS[preset] {
        "vivid" => saturate(rgb, 1.35).map(|value| ((value - 0.5) * 1.12 + 0.5).clamp(0.0, 1.0)),
        "warm" => [r * 1.08 + 0.03, g + 0.01, b * 0.88],
        "cool" => [r * 0.9, g + 0.01, b * 1.1 + 0.03],
        "mono" => [l; 3],
        "noir" => [((l - 0.5) * 1.45 + 0.5).clamp(0.0, 1.0); 3],
        "vintage" => [0.393 * r + 0.769 * g + 0.189 * b, 0.349 * r + 0.686 * g + 0.168 * b, 0.272 * r + 0.534 * g + 0.131 * b]
            .map(|value| value * 0.82 + 0.08),
        "film" => {
            let warm = smoothstep(0.1, 0.9, l);
            let split = [warm, 0.42 + (0.62 - 0.42) * warm, 0.48 + (0.32 - 0.48) * warm].map(|value| value * l * 1.8);

            std::array::from_fn(|index| rgb[index] + (split[index] - rgb[index]) * 0.35)
        }
        _ => saturate(rgb, 0.7).map(|value| value * 0.86 + 0.12),
    }
}

impl Grade {
    /// 各项都不改变画面时为 `None`
    pub fn of(color: &ColorAdjust) -> Option<Grade> {
        let value = |option: Option<f64>| option.unwrap_or(0.0) as f32;
        let strength = color.strength.unwrap_or(1.0) as f32;
        let grade = Grade {
            brightness: value(color.brightness),
            contrast: value(color.contrast),
            saturation: value(color.saturation),
            temperature: value(color.temperature),
            tint: value(color.tint),
            highlights: value(color.highlights),
            shadows: value(color.shadows),
            filter: color
                .filter
                .as_deref()
                .and_then(|name| FILTER_PRESETS.iter().position(|preset| *preset == name))
                .filter(|_| strength > 0.0),
            strength,
        };
        let basic = [grade.brightness, grade.contrast, grade.saturation, grade.temperature, grade.tint, grade.highlights, grade.shadows];

        (grade.filter.is_some() || basic.iter().any(|value| value.abs() > 1e-6)).then_some(grade)
    }

    /// 一个颜色调色后的值，输入输出均为 0 到 1 的 RGB
    pub fn apply(&self, rgb: [f32; 3]) -> [f32; 3] {
        let mut c = rgb.map(|value| (value + self.brightness * 0.3 - 0.5) * (1.0 + self.contrast) + 0.5);

        c = saturate(c, 1.0 + self.saturation);
        c[0] += self.temperature * 0.08;
        c[1] += self.tint * 0.06;
        c[2] -= self.temperature * 0.08;

        if self.highlights != 0.0 || self.shadows != 0.0 {
            let l = luma(c);
            let lift = self.highlights * 0.25 * smoothstep(0.5, 1.0, l) + self.shadows * 0.25 * (1.0 - smoothstep(0.0, 0.5, l));

            c = c.map(|value| value + lift);
        }

        if let Some(preset) = self.filter {
            let target = filtered(preset, c.map(|value| value.clamp(0.0, 1.0)));

            c = std::array::from_fn(|index| c[index] + (target[index] - c[index]) * self.strength);
        }

        c.map(|value| value.clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_site_shader() {
        assert_eq!(Grade::of(&ColorAdjust { strength: Some(0.5), ..Default::default() }), None);
        assert_eq!(Grade::of(&ColorAdjust { filter: Some("warm".into()), strength: Some(0.0), ..Default::default() }), None);

        let near = |color: ColorAdjust, input: [f32; 3], expected: [f32; 3]| {
            let output = Grade::of(&color).unwrap().apply(input);

            assert!(output.iter().zip(expected).all(|(a, b)| (a - b).abs() < 1e-3), "{output:?} != {expected:?}");
        };

        // 亮度在对比度之前：(0.4 + 0.15 - 0.5) * 1.5 + 0.5
        near(ColorAdjust { brightness: Some(0.5), contrast: Some(0.5), ..Default::default() }, [0.4; 3], [0.575; 3]);
        // 阴影按亮度抬升，三个通道加同样的量
        near(ColorAdjust { shadows: Some(1.0), ..Default::default() }, [0.0; 3], [0.25; 3]);
        near(
            ColorAdjust { filter: Some("mono".into()), strength: Some(0.5), ..Default::default() },
            [1.0, 0.0, 0.0],
            [0.6063, 0.1063, 0.1063],
        );
        near(ColorAdjust { filter: Some("film".into()), ..Default::default() }, [1.0; 3], [1.0, 1.0, 0.8516]);
    }
}
