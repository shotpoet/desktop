//! ffmpeg 表达式：数值格式与关键帧的分段表达式

use shotpoet_editor::{Ease, Keyframe};

/// 数值：最多 6 位小数，去掉末尾的 0
pub fn num(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');

    if text.is_empty() || text == "-0" { "0".into() } else { text.into() }
}

/// 随时间变化的取值：常量，或以 `@` 代表时间的表达式（片段内的相对时间，求值时换成具体的时间变量）
#[derive(Clone, Debug, PartialEq)]
pub enum Ex {
    Const(f64),
    Dyn(String),
}

impl Ex {
    pub fn is_const(&self) -> bool {
        matches!(self, Ex::Const(_))
    }

    pub fn as_const(&self) -> Option<f64> {
        if let Ex::Const(value) = self { Some(*value) } else { None }
    }

    fn raw(&self) -> String {
        match self {
            Ex::Const(value) => num(*value),
            Ex::Dyn(text) => format!("({text})"),
        }
    }

    /// 求值用的文本：`var` 为时间变量（`t`、`T` 或 `(t-3)`）
    pub fn text(&self, var: &str) -> String {
        self.raw().replace('@', var)
    }

    pub fn mul(&self, other: &Ex) -> Ex {
        match (self, other) {
            (Ex::Const(a), Ex::Const(b)) => Ex::Const(a * b),
            (Ex::Const(a), b) if *a == 1.0 => b.clone(),
            (a, Ex::Const(b)) if *b == 1.0 => a.clone(),
            (a, b) => Ex::Dyn(format!("{}*{}", a.raw(), b.raw())),
        }
    }

    pub fn add(&self, other: &Ex) -> Ex {
        match (self, other) {
            (Ex::Const(a), Ex::Const(b)) => Ex::Const(a + b),
            (Ex::Const(a), b) if *a == 0.0 => b.clone(),
            (a, Ex::Const(b)) if *b == 0.0 => a.clone(),
            (a, b) => Ex::Dyn(format!("{}+{}", a.raw(), b.raw())),
        }
    }
}

/// 关键帧的取值，与 `shotpoet_editor::key_value` 一致：没有关键帧为 `base`，早于第一帧与晚于最后一帧取两端，之间线性或 `inOut` 缓动插值
pub fn keyframes(frames: Option<&[Keyframe]>, base: f64) -> Ex {
    let Some(frames) = frames.filter(|frames| !frames.is_empty()) else { return Ex::Const(base) };
    let mut frames = frames.to_vec();

    frames.sort_by(|a, b| a.t.total_cmp(&b.t));

    if frames.len() == 1 {
        return Ex::Const(frames[0].v);
    }

    let last = frames[frames.len() - 1];
    let mut text = num(last.v);

    // 自后向前嵌套：`if(lt(@,t1),段0,if(lt(@,t2),段1,...,末值))`
    for index in (0..frames.len() - 1).rev() {
        let (a, b) = (frames[index], frames[index + 1]);
        let span = (b.t - a.t).max(1e-6);
        let progress = format!("((@-{})/{})", num(a.t), num(span));
        let eased = if a.ease == Some(Ease::InOut) {
            format!("if(lt({progress},0.5),2*{progress}*{progress},1-pow(-2*{progress}+2,2)/2)")
        } else {
            progress
        };
        let segment = format!("{}+({})*{}", num(a.v), num(b.v - a.v), eased);

        text = format!("if(lt(@,{}),{segment},{text})", num(b.t));
    }

    Ex::Dyn(format!("if(lt(@,{}),{},{text})", num(frames[0].t), num(frames[0].v)))
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use shotpoet_editor::key_value;

    use super::*;
    use crate::tools::Toolchain;

    /// 表达式与 `key_value` 逐点一致：用 ffmpeg 的 `aevalsrc` 按 100 Hz 求值（没有 ffmpeg 时跳过）
    #[test]
    fn keyframe_expression_matches_key_value() {
        let Ok(tools) = Toolchain::locate(None) else { return };
        let frames = [
            Keyframe { t: 0.5, v: 0.2, ease: None },
            Keyframe { t: 1.5, v: 1.0, ease: Some(Ease::InOut) },
            Keyframe { t: 2.0, v: -0.5, ease: None },
            Keyframe { t: 3.0, v: 0.7, ease: None },
        ];
        let source = format!("aevalsrc='{}':s=100:d=4", keyframes(Some(&frames), 0.0).text("t"));
        let output = Command::new(&tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", &source, "-f", "f32le", "-"])
            .stdin(Stdio::null())
            .output()
            .unwrap();
        let values: Vec<f32> = output.stdout.chunks_exact(4).map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap())).collect();

        assert!(values.len() >= 399, "{}", String::from_utf8_lossy(&output.stderr));

        for (index, value) in values.iter().enumerate() {
            let expected = key_value(Some(&frames), index as f64 / 100.0, 0.0);

            assert!((f64::from(*value) - expected).abs() < 1e-3, "t={} {value} != {expected}", index as f64 / 100.0);
        }
    }

    /// 把表达式按 ffmpeg 的语法求值：这里只验证文本，数值验证走端到端
    #[test]
    fn constant_and_dynamic() {
        assert_eq!(num(0.5), "0.5");
        assert_eq!(num(2.0), "2");
        assert_eq!(num(-0.0), "0");

        assert_eq!(keyframes(None, 0.3), Ex::Const(0.3));

        let frames = [Keyframe { t: 0.0, v: 0.0, ease: None }, Keyframe { t: 2.0, v: 1.0, ease: None }];
        let ex = keyframes(Some(&frames), 0.0);

        assert_eq!(ex.text("t"), "(if(lt(t,0),0,if(lt(t,2),0+(1)*((t-0)/2),1)))");
    }
}
