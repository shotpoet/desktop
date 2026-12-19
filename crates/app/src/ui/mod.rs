//! 共用的界面部件：图标等；优先用已套用品牌主题的 gpui-component 部件（Button、Dialog、PopupMenu、Switch、Slider、Tooltip、Notification 等），
//! 没有现成部件的再在本目录新增，一个部件一个文件

pub mod avatar;
pub mod button;
pub mod dialog;
pub mod field;
pub mod menu;
pub mod popup;
pub mod model_icon;
pub mod segmented;
pub mod slider;
pub mod spinner;
pub mod switch;
pub mod toast;
pub mod tooltip;

use gpui_kit::*;

/// 图标：`assets/icons/<name>.svg`，尺寸为 12、14、16、20、36、48；GPUI 的 SVG 不继承父元素的文字颜色，须显式给色
pub fn icon(name: &str, size: u32, color: impl Into<Hsla>) -> Svg {
    svg().path(SharedString::from(format!("icons/{name}.svg"))).size(px(size as f32)).flex_none().text_color(color)
}

/// 积分的紧凑写法：不到 100 万时按千分位写全，之后取一位小数的万、百万缩写
pub fn compact_credits(value: i64) -> String {
    fn group(value: i64) -> String {
        let digits = value.abs().to_string();
        let mut out = String::new();

        for (index, ch) in digits.chars().enumerate() {
            if index > 0 && (digits.len() - index) % 3 == 0 {
                out.push(',');
            }
            out.push(ch);
        }

        if value < 0 { format!("-{out}") } else { out }
    }

    if value < 1_000_000 {
        return group(value);
    }

    let floored = value / 100_000 * 100_000;

    format!("{:.1}M", floored as f64 / 1_000_000.0).replace(".0M", "M")
}

/// 账户显示名：昵称，没有时取邮箱的本地部分
pub fn account_name(name: &str, email: &str) -> String {
    if name.is_empty() { email.split('@').next().unwrap_or_default().to_owned() } else { name.to_owned() }
}

/// 窗口左上角给系统红绿灯留的宽度
pub const TRAFFIC_LIGHTS: f32 = if cfg!(target_os = "macos") { 68.0 } else { 0.0 };

/// 提示条与确认框的宿主：放在框架根部的最后，让它们显示在其他内容之上
pub fn overlays(cx: &mut App) -> impl IntoElement {
    div().child(toast::host(cx)).child(dialog::host(cx))
}
