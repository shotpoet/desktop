//! 调色：把 `ColorAdjust` 翻译成 ffmpeg 滤镜，取值与旧客户端合成器的着色器一致

use shotpoet_editor::ColorAdjust;

use crate::expr::num;

/// 滤镜预设：与旧客户端 `filterPresets` 同名同序
#[cfg(test)]
pub const PRESETS: [&str; 8] = ["vivid", "warm", "cool", "mono", "noir", "vintage", "film", "fade"];

fn nonzero(value: Option<f64>) -> f64 {
    value.filter(|value| value.abs() > 1e-9).unwrap_or(0.0)
}

fn smoothstep(edge0: f64, edge1: f64, x: f64) -> f64 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);

    t * t * (3.0 - 2.0 * t)
}

/// 逐通道加减一个常数（0 到 1 的比例）的 `lutrgb`
fn lut_offset(red: f64, green: f64, blue: f64) -> String {
    let channel = |name: &str, offset: f64| format!("{name}='clip(val+({})*maxval,0,maxval)'", num(offset));

    format!("lutrgb={}:{}:{}", channel("r", red), channel("g", green), channel("b", blue))
}

/// 基础调色：亮度、对比度、饱和度、色温、色调、高光、阴影，顺序与着色器一致；都为 0 时为 `None`
pub fn adjust_filters(color: &ColorAdjust) -> Option<String> {
    let (brightness, contrast, saturation) = (nonzero(color.brightness), nonzero(color.contrast), nonzero(color.saturation));
    let (temperature, tint) = (nonzero(color.temperature), nonzero(color.tint));
    let (highlights, shadows) = (nonzero(color.highlights), nonzero(color.shadows));
    let mut filters: Vec<String> = Vec::new();

    if brightness != 0.0 || contrast != 0.0 || saturation != 0.0 {
        filters.push(format!(
            "eq=brightness={}:contrast={}:saturation={}",
            num((brightness * 0.3).clamp(-1.0, 1.0)),
            num((1.0 + contrast).max(0.0)),
            num((1.0 + saturation).clamp(0.0, 3.0))
        ));
    }

    // 着色器：红加 temperature * 0.08、蓝减同样的量，绿加 tint * 0.06
    if temperature != 0.0 || tint != 0.0 {
        filters.push(lut_offset(temperature * 0.08, tint * 0.06, -temperature * 0.08));
    }

    // 高光压在亮部、阴影抬在暗部：按亮度算出 9 个控制点
    if highlights != 0.0 || shadows != 0.0 {
        let points: Vec<String> = (0..=8)
            .map(|index| {
                let x = f64::from(index) / 8.0;
                let y =
                    (x + highlights * 0.25 * smoothstep(0.5, 1.0, x) + shadows * 0.25 * (1.0 - smoothstep(0.0, 0.5, x))).clamp(0.0, 1.0);

                format!("{}/{}", num(x), num(y))
            })
            .collect();

        filters.push(format!("curves=master='{}'", points.join(" ")));
    }

    (!filters.is_empty()).then(|| filters.join(","))
}

/// 滤镜预设对应的滤镜链；`film` 是近似（着色器里的分色映射用色彩平衡代替），未知的预设为 `None`
pub fn preset_filters(name: &str) -> Option<String> {
    let luma = "colorchannelmixer=rr=0.2126:rg=0.7152:rb=0.0722:gr=0.2126:gg=0.7152:gb=0.0722:br=0.2126:bg=0.7152:bb=0.0722";

    Some(match name {
        "vivid" => "eq=saturation=1.35:contrast=1.12".to_owned(),
        "warm" => "lutrgb=r='clip(val*1.08+0.03*maxval,0,maxval)':g='clip(val+0.01*maxval,0,maxval)':b='val*0.88'".to_owned(),
        "cool" => "lutrgb=r='val*0.9':g='clip(val+0.01*maxval,0,maxval)':b='clip(val*1.1+0.03*maxval,0,maxval)'".to_owned(),
        "mono" => luma.to_owned(),
        "noir" => format!("{luma},eq=contrast=1.45"),
        "vintage" => format!("colorchannelmixer=rr=0.32226:rg=0.63058:rb=0.15498:gr=0.28618:gg=0.56252:gb=0.13776:br=0.22304:bg=0.43788:bb=0.10742,{}", lut_offset(0.08, 0.08, 0.08)),
        "film" => "colorbalance=rs=-0.06:gs=0.02:bs=0.08:rm=0.03:bm=-0.02:rh=0.1:gh=0.03:bh=-0.08,eq=saturation=1.05".to_owned(),
        "fade" => "eq=saturation=0.7,lutrgb=r='clip(val*0.86+0.12*maxval,0,maxval)':g='clip(val*0.86+0.12*maxval,0,maxval)':b='clip(val*0.86+0.12*maxval,0,maxval)'".to_owned(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjust() {
        assert_eq!(adjust_filters(&ColorAdjust::default()), None);

        let color =
            ColorAdjust { brightness: Some(0.5), saturation: Some(-0.2), temperature: Some(0.5), shadows: Some(1.0), ..Default::default() };
        let text = adjust_filters(&color).unwrap();

        assert!(text.contains("eq=brightness=0.15:contrast=1:saturation=0.8"), "{text}");
        assert!(text.contains("lutrgb=r='clip(val+(0.04)*maxval"), "{text}");
        assert!(text.contains("curves=master='0/0.25"), "{text}");
    }

    #[test]
    fn presets() {
        for name in PRESETS {
            assert!(preset_filters(name).is_some(), "{name}");
        }

        assert!(preset_filters("nope").is_none());
    }
}
