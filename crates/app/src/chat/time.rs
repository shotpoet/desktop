//! 时间：RFC 3339 时间戳转毫秒、对话列表里的相对时间与用时

use crate::i18n::{Language, language};

/// 解析 `2026-12-18T10:00:00Z`、`...+02:00`、带小数秒的时间戳，返回毫秒时间戳
pub fn parse_millis(value: &str) -> Option<i64> {
    let (date, rest) = value.split_once(['T', ' '])?;
    let mut parts = date.split('-');
    let year: i64 = parts.next()?.parse().ok()?;
    let month: i64 = parts.next()?.parse().ok()?;
    let day: i64 = parts.next()?.parse().ok()?;

    let (clock, offset) = match rest.find(['Z', '+']).or_else(|| rest.rfind('-')) {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "Z"),
    };
    let mut fields = clock.split(':');
    let hour: i64 = fields.next()?.parse().ok()?;
    let minute: i64 = fields.next().unwrap_or("0").parse().ok()?;
    let second: f64 = fields.next().unwrap_or("0").parse().ok()?;

    let shift = match offset.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let digits: Vec<&str> = offset[1..].split(':').collect();
            let hours: i64 = digits.first()?.parse().ok()?;
            let minutes: i64 = digits.get(1).and_then(|value| value.parse().ok()).unwrap_or(0);
            let total = hours * 3600 + minutes * 60;

            if sign == '+' { total } else { -total }
        }
        _ => 0,
    };

    // 公历日期换算为 1970-01-01 起的天数
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;

    Some(((days * 86_400 + hour * 3600 + minute * 60 - shift) as f64 * 1000.0 + second * 1000.0) as i64)
}

pub fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// 对话的最近更新时间：一分钟内为「现在」，按分钟、小时、天，一个月以前显示月日
pub fn ago(value: &str) -> String {
    let Some(at) = parse_millis(value) else { return String::new() };
    let seconds = (now_millis() - at) / 1000;
    let (count, unit) = if seconds >= 86_400 {
        (seconds / 86_400, 2)
    } else if seconds >= 3600 {
        (seconds / 3600, 1)
    } else if seconds >= 60 {
        (seconds / 60, 0)
    } else {
        return match language() {
            Language::ZhCn | Language::ZhTw => "现在",
            Language::Ja => "今",
            Language::Es => "ahora",
            Language::En => "now",
        }
        .to_owned();
    };

    if count >= 30 && unit == 2 {
        return month_day(at);
    }

    match (language(), unit) {
        (Language::ZhCn, 0) => format!("{count}分钟前"),
        (Language::ZhCn, 1) => format!("{count}小时前"),
        (Language::ZhCn, _) => format!("{count}天前"),
        (Language::ZhTw, 0) => format!("{count}分鐘前"),
        (Language::ZhTw, 1) => format!("{count}小時前"),
        (Language::ZhTw, _) => format!("{count}天前"),
        (Language::Ja, 0) => format!("{count}分前"),
        (Language::Ja, 1) => format!("{count}時間前"),
        (Language::Ja, _) => format!("{count}日前"),
        (Language::Es, 0) => format!("hace {count} min"),
        (Language::Es, 1) => format!("hace {count} h"),
        (Language::Es, _) => format!("hace {count} d"),
        (Language::En, 0) => format!("{count} min. ago"),
        (Language::En, 1) => format!("{count} hr. ago"),
        (Language::En, _) => format!("{count} days ago"),
    }
}

fn month_day(millis: i64) -> String {
    let days = millis.div_euclid(86_400_000) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days - era * 146_097;
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };

    match language() {
        Language::ZhCn | Language::ZhTw => format!("{month}月{day}日"),
        Language::Ja => format!("{month}月{day}日"),
        Language::Es => format!("{day}/{month}"),
        Language::En => format!("{month}/{day}"),
    }
}

/// 用时：一分钟以内为秒，之后为分与秒
pub fn duration_text(seconds: i64) -> String {
    let (minute, second) = match language() {
        Language::ZhCn | Language::ZhTw => ("分", "秒"),
        Language::Ja => ("分", "秒"),
        _ => ("m", "s"),
    };

    if seconds < 60 {
        format!("{seconds}{second}")
    } else if matches!(language(), Language::En | Language::Es) {
        format!("{minute_count}{minute} {rest}{second}", minute_count = seconds / 60, rest = seconds % 60)
    } else {
        format!("{}{minute}{}{second}", seconds / 60, seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc3339() {
        assert_eq!(parse_millis("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_millis("2026-12-18T10:00:00Z"), Some(1_797_588_000_000));
        assert_eq!(parse_millis("2026-12-18T12:00:00+02:00"), Some(1_797_588_000_000));
        assert_eq!(parse_millis("2026-12-18T10:00:00.500Z"), Some(1_797_588_000_500));
        assert_eq!(parse_millis(""), None);
    }
}
