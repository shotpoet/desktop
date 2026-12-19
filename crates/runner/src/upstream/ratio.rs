//! 画面比例的写法与排序

use std::{cmp::Ordering, sync::LazyLock};

use regex::Regex;

/// 画面比例由模型决定，对应上游的 `auto` 或 `adaptive`
pub const RATIO_AUTO: &str = "auto";

/// 常用宽高比，用于没有官方规格的通道与可以任意指定尺寸的模型
pub const COMMON_RATIOS: &[&str] = &["21:9", "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "9:21"];

/// 按尺寸枚举匹配宽高比时的候选，取自各上游模型规格中出现过的比例
pub const KNOWN_RATIOS: &[&str] = &[
    "8:1", "4:1", "21:9", "20:9", "19.5:9", "2:1", "16:9", "3:2", "4:3", "5:4", "1:1", "4:5", "3:4", "2:3", "9:16", "1:2", "9:19.5",
    "9:20", "9:21", "1:4", "1:8",
];

static RATIO_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{1,3}(\.\d{1,2})?:\d{1,3}(\.\d{1,2})?$").unwrap());

/// 把上游的宽高比写法统一为本站的写法：`auto` 与 `adaptive` 为 `auto`，其余须是 `16:9`、`9:19.5` 这类宽与高都大于 0 的比例，不符合时为空
pub fn normalize_ratio(value: &str) -> String {
    let value = value.trim();

    if value.eq_ignore_ascii_case("auto") || value.eq_ignore_ascii_case("adaptive") {
        return RATIO_AUTO.to_owned();
    }

    if !RATIO_PATTERN.is_match(value) || ratio_value(value) == 0.0 {
        return String::new();
    }

    value.to_owned()
}

/// 宽除以高，`auto` 与无法识别的写法为 0
pub fn ratio_value(ratio: &str) -> f64 {
    let Some((left, right)) = ratio.split_once(':') else { return 0.0 };

    let Ok(width) = left.parse::<f64>() else { return 0.0 };
    if width <= 0.0 || width.is_nan() {
        return 0.0;
    }

    let Ok(height) = right.parse::<f64>() else { return 0.0 };
    if height <= 0.0 || height.is_nan() {
        return 0.0;
    }

    width / height
}

/// 去重并按从宽到窄排列，`auto` 排在最后
pub fn sort_ratios(ratios: &[String]) -> Vec<String> {
    let mut result = ratios.to_vec();

    result.sort_by(|first, second| sort_key(second).partial_cmp(&sort_key(first)).unwrap_or(Ordering::Equal));
    result.dedup();

    result
}

/// 排序用的宽高比，`auto` 取 -1 排在全部比例之后
fn sort_key(ratio: &str) -> f64 {
    if ratio == RATIO_AUTO { -1.0 } else { ratio_value(ratio) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_ratio() {
        assert_eq!(normalize_ratio(" Adaptive "), "auto");
        assert_eq!(normalize_ratio("AUTO"), "auto");
        assert_eq!(normalize_ratio("16:9"), "16:9");
        assert_eq!(normalize_ratio("9:19.5"), "9:19.5");
        assert_eq!(normalize_ratio("0:1"), "");
        assert_eq!(normalize_ratio("16x9"), "");
        assert_eq!(normalize_ratio("1000:9"), "");
    }

    #[test]
    fn ratio_value_is_width_over_height() {
        assert!((ratio_value("16:9") - 16.0 / 9.0).abs() < 1e-9);
        assert_eq!(ratio_value("auto"), 0.0);
        assert_eq!(ratio_value("a:b"), 0.0);
    }

    #[test]
    fn sorts_wide_to_narrow_with_auto_last() {
        let ratios = ["9:16", "auto", "16:9", "1:1", "16:9"].map(String::from);

        assert_eq!(sort_ratios(&ratios), ["16:9", "1:1", "9:16", "auto"]);
    }
}
