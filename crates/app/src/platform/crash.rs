//! 崩溃日志：未捕获的 panic 追加写入日志目录的 `crash.log`（时间、版本、位置、信息与调用栈），再交给原有的 panic 处理

use std::{
    backtrace::Backtrace,
    fs::{self, OpenOptions},
    io::Write as _,
    time::{SystemTime, UNIX_EPOCH},
};

/// 安装 panic 钩子
pub fn install() {
    let previous = std::panic::take_hook();

    std::panic::set_hook(Box::new(move |info| {
        let location = info.location().map(|location| format!("{}:{}", location.file(), location.line())).unwrap_or_default();
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_default();
        let thread = std::thread::current();
        let record = format!(
            "[{}] v{} thread '{}' panicked at {location}: {message}\n{}\n\n",
            timestamp(SystemTime::now()),
            env!("CARGO_PKG_VERSION"),
            thread.name().unwrap_or("unnamed"),
            Backtrace::force_capture()
        );

        let dir = shotpoet_core::paths::log_dir();
        let _ = fs::create_dir_all(&dir);

        if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(dir.join("crash.log")) {
            let _ = file.write_all(record.as_bytes());
        }

        previous(info);
    }));
}

/// UTC 时间的 `YYYY-MM-DDTHH:MM:SSZ`
fn timestamp(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map(|duration| duration.as_secs()).unwrap_or(0) as i64;
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));

    // 由天数换算公历日期（Howard Hinnant 的 civil_from_days）
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_index = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_index + 2) / 5 + 1;
    let month = if month_index < 10 { month_index + 3 } else { month_index - 9 };
    let year = year_of_era + era * 400 + i64::from(month <= 2);

    format!("{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z", rest / 3_600, rest % 3_600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn formats_utc_timestamps() {
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(951_782_400)), "2000-02-29T00:00:00Z");
        assert_eq!(timestamp(UNIX_EPOCH + Duration::from_secs(1_798_761_599)), "2026-12-31T23:59:59Z");
    }
}
