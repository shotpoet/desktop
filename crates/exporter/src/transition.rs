//! 转场形状：与网站合成器的转场着色器一致，用 `xfade` 渲染

use shotpoet_editor::TransitionKind;

use crate::expr::num;

/// 划像与圆形边缘的过渡带，为画面宽度（划像）或高度（圆形）的比例
const SOFT: f64 = 0.02;
/// 缩放转场结束时放大的比例
pub const ZOOM: f64 = 0.6;

/// 片段开头的缩放与结尾的圆形反向播放：画面由放大收回，圆形向中心收拢
pub fn reversed(kind: TransitionKind, entering: bool) -> bool {
    kind == if entering { TransitionKind::Zoom } else { TransitionKind::Circle }
}

/// `xfade` 的 `transition` 参数。`reverse` 为反向播放；`solid` 为带透明度的画面在 `xfade` 的哪一侧（`A` 或 `B`），
/// 另一侧是透明的空白，颜色只取画面这一侧，形状只作用于透明度。
/// 黑场与白场由调用方在两段画面上各做淡出与淡入
pub fn xfade(kind: TransitionKind, width: u32, height: u32, reverse: bool, solid: Option<char>) -> String {
    let (w, h) = (f64::from(width), f64::from(height));
    // `P` 从 1 降到 0；反向播放时前后两段互换
    let (a, b, p) = if reverse { ("B", "A", "P") } else { ("A", "B", "(1-P)") };
    // `value` 小于 `center` 一侧取 `below`，另一侧取 `above`，中间在过渡带里渐变
    let band = |value: String, center: String, half: f64, below: &str, above: &str| {
        let half = num(half);
        let s = format!("(({value}-{center}+{half})/(2*{half}))");

        format!(
            "if(lt({value},{center}-{half}),{below},if(gt({value},{center}+{half}),{above},{below}+({above}-{below})*{s}*{s}*(3-2*{s})))"
        )
    };
    let shape = match kind {
        TransitionKind::Fade | TransitionKind::Black | TransitionKind::White if solid.is_none() => return "fade".into(),
        TransitionKind::Fade | TransitionKind::Black | TransitionKind::White => format!("{a}+({b}-{a})*{p}"),
        TransitionKind::SlideLeft => return "slideleft".into(),
        TransitionKind::SlideRight => return "slideright".into(),
        TransitionKind::SlideUp => return "slideup".into(),
        TransitionKind::SlideDown => return "slidedown".into(),
        TransitionKind::WipeLeft => band("X".into(), format!("(1-{p})*{}", num(w)), SOFT * w, a, b),
        TransitionKind::WipeRight => band("X".into(), format!("{p}*{}", num(w)), SOFT * w, b, a),
        TransitionKind::Circle => band(
            format!("hypot(X-{},Y-{})", num((w - 1.0) / 2.0), num((h - 1.0) / 2.0)),
            format!("{p}*{}", num(w.hypot(h) / 2.0)),
            SOFT * h,
            b,
            a,
        ),
        TransitionKind::Zoom => format!("{a}+({b}-{a})*{p}*{p}*(3-2*{p})"),
    };

    match solid {
        Some(side) => format!("custom:expr='if(lt(PLANE,3),{side},{shape})'"),
        None => format!("custom:expr='{shape}'"),
    }
}
