//! 版本时间的短写法：月日与时分，按界面语言排列，时间取本地时区

use crate::i18n::{Language, language};

struct Local {
    month: usize,
    day: u32,
    hour: u32,
    minute: u32,
}

/// 把 `2026-12-19T04:12:40Z` 换算成本地时间
fn parse(iso: &str) -> Option<Local> {
    let (date, time) = iso.split_once('T')?;
    let mut d = date.split('-').map(|part| part.parse::<i32>().ok());
    let (year, month, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time.trim_end_matches('Z').split(['+', '.']).next()?.split(':').map(|part| part.parse::<i32>().ok());
    let (hour, minute, second) = (t.next()??, t.next()??, t.next().flatten().unwrap_or(0));

    let seconds = days_from_civil(year, month as u32, day as u32) * 86400 + (hour * 3600 + minute * 60 + second) as i64;
    let time = seconds as libc::time_t;
    let mut out: libc::tm = unsafe { std::mem::zeroed() };

    // SAFETY: `time` 与 `out` 都是局部变量，`localtime_r` 只写 `out`
    if unsafe { libc::localtime_r(&time, &mut out) }.is_null() {
        return None;
    }

    Some(Local { month: out.tm_mon as usize, day: out.tm_mday as u32, hour: out.tm_hour as u32, minute: out.tm_min as u32 })
}

/// 公历日期到 1970-01-01 起的天数
fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year } as i64;
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let shifted = (month as i64 + 9) % 12;
    let day_of_year = (153 * shifted + 2) / 5 + day as i64 - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;

    era * 146097 + day_of_era - 719468
}

pub fn short(iso: &str) -> String {
    let Some(local) = parse(iso) else { return iso.to_owned() };

    match language() {
        Language::ZhCn | Language::ZhTw | Language::Ja => {
            format!("{}月{}日 {:02}:{:02}", local.month + 1, local.day, local.hour, local.minute)
        }
        Language::Es => {
            const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];
            format!("{} {}, {:02}:{:02}", local.day, MONTHS[local.month], local.hour, local.minute)
        }
        Language::En => {
            const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
            let hour = if local.hour % 12 == 0 { 12 } else { local.hour % 12 };
            format!("{} {}, {:02}:{:02} {}", MONTHS[local.month], local.day, hour, local.minute, if local.hour < 12 { "AM" } else { "PM" })
        }
    }
}
