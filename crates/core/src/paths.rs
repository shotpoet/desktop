//! 本机目录：用户数据目录与日志目录。
//! 命令行参数 `--user-data-dir=<目录>` 把数据目录换成指定目录（与旧客户端一致，用于隔离多个客户端的数据），
//! 其余取系统默认位置（macOS 为 `~/Library/Application Support/ai.shotpoet.ShotPoet`，Windows 为 `%APPDATA%\shotpoet\ShotPoet\data`，Linux 为 `~/.local/share/ShotPoet`）

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use directories::ProjectDirs;

static OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

/// 命令行里 `--user-data-dir` 的取值，支持 `--user-data-dir=<目录>` 与 `--user-data-dir <目录>`，多次出现时取最后一个
pub fn user_data_dir_argument<I, S>(arguments: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let mut found = None;
    let mut arguments = arguments.into_iter().map(Into::into);

    while let Some(argument) = arguments.next() {
        let text = argument.to_string_lossy();

        if let Some(value) = text.strip_prefix("--user-data-dir=") {
            found = Some(PathBuf::from(value));
        } else if text == "--user-data-dir" {
            found = arguments.next().map(PathBuf::from);
        }
    }

    found.filter(|path| !path.as_os_str().is_empty())
}

/// 指定数据目录，只在进程启动时调用一次；相对路径按当前目录转成绝对路径。已指定过时返回 `false`
pub fn set_data_dir(path: impl Into<PathBuf>) -> bool {
    let path = path.into();
    let path = if path.is_absolute() { path } else { std::env::current_dir().map(|current| current.join(&path)).unwrap_or(path) };

    OVERRIDE.set(path).is_ok()
}

/// 从命令行参数里读取 `--user-data-dir` 并生效，返回指定的目录
pub fn init_from_arguments<I, S>(arguments: I) -> Option<PathBuf>
where
    I: IntoIterator<Item = S>,
    S: Into<OsString>,
{
    let path = user_data_dir_argument(arguments)?;
    set_data_dir(path);

    OVERRIDE.get().cloned()
}

fn project_dirs() -> Option<ProjectDirs> {
    ProjectDirs::from("ai", "shotpoet", "ShotPoet")
}

/// 系统没有主目录时，数据放在临时目录下
fn fallback() -> PathBuf {
    std::env::temp_dir().join("ShotPoet")
}

/// 用户数据目录：会话、渠道凭证、语言偏好、本机工作区与设备标识都在这里
pub fn data_dir() -> PathBuf {
    OVERRIDE.get().cloned().unwrap_or_else(|| project_dirs().map(|dirs| dirs.data_dir().to_path_buf()).unwrap_or_else(fallback))
}

/// 日志目录：macOS 为 `~/Library/Logs/ShotPoet`，其余在数据目录的 `logs` 下；指定了 `--user-data-dir` 时也在它的 `logs` 下
pub fn log_dir() -> PathBuf {
    log_dir_in(OVERRIDE.get().map(PathBuf::as_path))
}

fn log_dir_in(data_override: Option<&Path>) -> PathBuf {
    if let Some(path) = data_override {
        return path.join("logs");
    }

    #[cfg(target_os = "macos")]
    if let Some(home) = directories::BaseDirs::new() {
        return home.home_dir().join("Library/Logs/ShotPoet");
    }

    data_dir().join("logs")
}

/// 更新安装包的下载目录
pub fn update_dir() -> PathBuf {
    data_dir().join("updates")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_data_dir_forms() {
        let parse = |arguments: &[&str]| user_data_dir_argument(arguments.iter().copied());

        assert_eq!(parse(&["shotpoet"]), None);
        assert_eq!(parse(&["shotpoet", "--user-data-dir=/tmp/a"]), Some(PathBuf::from("/tmp/a")));
        assert_eq!(parse(&["shotpoet", "--user-data-dir", "/tmp/b"]), Some(PathBuf::from("/tmp/b")));
        assert_eq!(parse(&["--user-data-dir=/tmp/a", "--user-data-dir=/tmp/c"]), Some(PathBuf::from("/tmp/c")));
        assert_eq!(parse(&["--user-data-dir="]), None);
        assert_eq!(parse(&["--user-data-dir"]), None);
        assert_eq!(parse(&["--user-data-dirx=/tmp/a", "shotpoet://auth?code=1"]), None);
    }

    #[test]
    fn logs_follow_the_override() {
        assert_eq!(log_dir_in(Some(Path::new("/data/x"))), PathBuf::from("/data/x/logs"));
    }

    // 进程内的覆盖只能设置一次，数据目录的各项断言放在同一个测试里
    #[test]
    fn data_dir_override() {
        let default = data_dir();
        assert!(default.is_absolute());

        let target = std::env::temp_dir().join("shotpoet-paths-test");
        assert_eq!(init_from_arguments(["shotpoet", &format!("--user-data-dir={}", target.display())]), Some(target.clone()));

        assert_eq!(data_dir(), target);
        assert_eq!(log_dir(), target.join("logs"));
        assert_eq!(update_dir(), target.join("updates"));
        assert!(!set_data_dir("/elsewhere"));
        assert_eq!(data_dir(), target);
    }
}
