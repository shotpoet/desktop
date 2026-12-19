//! 按当前界面语言格式化数字：同旧客户端的 `formatNumber`（`Intl.NumberFormat`）

use crate::i18n::{Language, language};

/// 千分位与小数点；西班牙语的千分位用 `.`、小数点用 `,`，四位数不分组
fn symbols(language: Language) -> (char, char, usize) {
    match language {
        Language::Es => ('.', ',', 5),
        _ => (',', '.', 4),
    }
}

fn group_in(language: Language, digits: &str) -> String {
    let (separator, _, minimum) = symbols(language);
    let mut out = String::new();

    for (index, ch) in digits.chars().enumerate() {
        if digits.len() >= minimum && index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(separator);
        }
        out.push(ch);
    }

    out
}

/// 整数的千分位写法
pub fn integer(value: i64) -> String {
    integer_in(language(), value)
}

pub fn integer_in(language: Language, value: i64) -> String {
    let text = group_in(language, &value.abs().to_string());

    if value < 0 { format!("-{text}") } else { text }
}

/// 固定小数位的写法，如 9.99
pub fn decimal(value: f64, digits: usize) -> String {
    decimal_in(language(), value, digits)
}

pub fn decimal_in(language: Language, value: f64, digits: usize) -> String {
    let (_, point, _) = symbols(language);
    let text = format!("{:.*}", digits, value.abs());
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    let sign = if value < 0. { "-" } else { "" };

    if fraction.is_empty() {
        format!("{sign}{}", group_in(language, whole))
    } else {
        format!("{sign}{}{point}{fraction}", group_in(language, whole))
    }
}

/// 美元金额，写法同 `Intl.NumberFormat` 的货币格式：英文与日文为 `$1.37`，中文为 `US$1.37`，西班牙语为 `1,37 US$`
pub fn usd(value: f64) -> String {
    let text = decimal(value, 2);

    match language() {
        Language::Es => format!("{text} US$"),
        Language::ZhCn | Language::ZhTw => format!("US${text}"),
        _ => format!("${text}"),
    }
}

/// 侧栏里的积分余额：不到一百万时写全，之后向下取整到十万并用当前语言的简写
pub fn compact(value: i64) -> String {
    compact_in(language(), value)
}

pub fn compact_in(language: Language, value: i64) -> String {
    if value < 1_000_000 {
        return integer_in(language, value);
    }

    let floored = value / 100_000 * 100_000;

    match language {
        Language::En => format!("{}M", trim(floored as f64 / 1_000_000.0, '.')),
        Language::Es => format!("{} M", trim(floored as f64 / 1_000_000.0, ',')),
        // 中文与日文以万为单位
        _ => format!("{}万", trim(floored as f64 / 10_000.0, '.')),
    }
}

fn trim(value: f64, point: char) -> String {
    let text = format!("{value:.1}");
    let text = text.trim_end_matches('0').trim_end_matches('.').to_owned();

    text.replace('.', &point.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn grouping_decimals_and_compact_follow_the_language() {
        assert_eq!(integer_in(Language::En, 1234), "1,234");
        assert_eq!(integer_in(Language::Es, 1234), "1234");
        assert_eq!(integer_in(Language::Es, 12345), "12.345");
        assert_eq!(integer_in(Language::ZhCn, -1234567), "-1,234,567");
        assert_eq!(decimal_in(Language::En, 1234.5, 2), "1,234.50");
        assert_eq!(decimal_in(Language::Es, 9.9, 2), "9,90");
        assert_eq!(compact_in(Language::En, 1_250_000), "1.2M");
        assert_eq!(compact_in(Language::Es, 1_200_000), "1,2 M");
        assert_eq!(compact_in(Language::Ja, 12_300_000), "1230万");
        assert_eq!(compact_in(Language::ZhCn, 999_999), "999,999");
    }
}
