//! 更新的下载与安装（不含界面）：
//! - `plan` 按平台选安装包与方式：Windows 与 Linux 下载后在应用退出时静默安装并重启，macOS 只打开发布页（安装包未经公证，与旧客户端一致）；
//! - `Downloader::download` 带进度、取消与断点续传（`.part` 文件按 `Range` 续传），完成后校验大小与 SHA-256 再改名；
//! - `install` 启动一个脱离当前进程的安装步骤，调用后界面应立即退出应用。
//!
//! Windows 的安装包是 NSIS 安装程序，静默参数 `/S /UPDATE /PID=<进程号>`：安装程序等该进程退出后覆盖安装并重新启动应用；
//! Linux 的 AppImage 在应用退出后替换 `$APPIMAGE` 指向的文件再启动，deb 在应用退出后经 `pkexec dpkg -i` 安装再启动。

use std::{
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::StreamExt as _;
use reqwest::{StatusCode, header};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;

use crate::update::{Arch, Asset, Package, Platform, Release};

/// 校验和清单的文件名，发布工作流随安装包一起上传，每行 `<sha256>  <文件名>`
pub const CHECKSUMS_NAME: &str = "SHA256SUMS.txt";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("download cancelled")]
    Cancelled,
    #[error("download failed with status {0}")]
    Status(u16),
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("size mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: u64, actual: u64 },
    #[error("checksum mismatch")]
    ChecksumMismatch,
    #[error("the release has no installer for this platform")]
    NoPackage,
    #[error("installation is not supported here: {0}")]
    Unsupported(String),
}

/// 更新的安装方式
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// 下载安装包，退出后静默安装并重启
    Silent,
    /// 只打开发布页，由用户自己下载
    OpenPage,
}

/// 当前平台的更新安排
#[derive(Clone, Debug)]
pub struct Plan {
    pub method: Method,
    /// 需要下载的安装包；`OpenPage` 时为 `None`
    pub asset: Option<Asset>,
}

/// 当前平台与架构的更新安排：Linux 在 AppImage 里运行（设置了 `APPIMAGE`）时取 AppImage，否则取 deb
pub fn plan(release: &Release) -> Result<Plan, Error> {
    plan_for(release, Platform::current(), Arch::current(), std::env::var_os("APPIMAGE").is_some_and(|value| !value.is_empty()))
}

pub fn plan_for(release: &Release, platform: Platform, arch: Arch, appimage: bool) -> Result<Plan, Error> {
    match platform {
        Platform::Mac => Ok(Plan { method: Method::OpenPage, asset: None }),
        Platform::Windows => {
            let asset = release
                .assets
                .iter()
                .find(|asset| asset.platform == Platform::Windows && asset.package == Package::Exe)
                .ok_or(Error::NoPackage)?;

            Ok(Plan { method: Method::Silent, asset: Some(asset.clone()) })
        }
        Platform::Linux => {
            let wanted = if appimage { Package::AppImage } else { Package::Deb };
            let asset = release
                .assets
                .iter()
                .find(|asset| {
                    asset.platform == Platform::Linux && asset.package == wanted && (asset.arch == arch || asset.arch == Arch::Universal)
                })
                .ok_or(Error::NoPackage)?;

            Ok(Plan { method: Method::Silent, asset: Some(asset.clone()) })
        }
        Platform::Other => Err(Error::Unsupported("unknown platform".into())),
    }
}

/// 打开发布页（macOS 的更新方式）
pub fn open_release_page(release: &Release) -> Result<(), Error> {
    let page = if release.page.is_empty() {
        format!("https://github.com/{}/releases/latest", crate::update::REPOSITORY)
    } else {
        release.page.clone()
    };

    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg(page);
        command
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", "", &page]);
        command
    } else {
        let mut command = Command::new("xdg-open");
        command.arg(page);
        command
    };

    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;

    Ok(())
}

/// 下载取消标记，克隆后共享
#[derive(Clone, Debug, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// 下载进度：`total` 为 0 表示大小未知
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub downloaded: u64,
    pub total: u64,
}

impl Progress {
    /// 0 到 1 的完成比例，大小未知时为 `None`
    pub fn fraction(&self) -> Option<f64> {
        (self.total > 0).then(|| (self.downloaded as f64 / self.total as f64).min(1.0))
    }
}

pub struct Downloader {
    http: reqwest::Client,
}

impl Default for Downloader {
    fn default() -> Self {
        Self::new()
    }
}

impl Downloader {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(20))
            .read_timeout(Duration::from_secs(60))
            .build()
            .expect("valid http client");

        Self { http }
    }

    /// 安装包的期望 SHA-256：优先取 GitHub 给出的摘要，没有时读发布附件里的 `SHA256SUMS.txt`；都没有时为 `None`
    pub async fn expected_checksum(&self, release: &Release, asset: &Asset) -> Result<Option<String>, Error> {
        if let Some(sha256) = &asset.sha256 {
            return Ok(Some(sha256.clone()));
        }

        let Some(sums) = release.assets.iter().find(|candidate| candidate.name == CHECKSUMS_NAME) else { return Ok(None) };
        let response = self.http.get(&sums.url).send().await?;

        if !response.status().is_success() {
            return Err(Error::Status(response.status().as_u16()));
        }

        Ok(find_checksum(&response.text().await?, &asset.name))
    }

    /// 下载安装包到 `dir`，返回完成后的文件路径。
    /// 已有校验通过的完整文件时直接返回；`<文件名>.part` 存在时从断点续传；取消时保留 `.part`；
    /// 大小或 SHA-256 不符时删除 `.part` 并返回错误。`progress` 在下载中约每 100 毫秒与结束时各调用一次
    pub async fn download(
        &self,
        asset: &Asset,
        sha256: Option<&str>,
        dir: &Path,
        cancel: &CancelFlag,
        mut progress: impl FnMut(Progress) + Send,
    ) -> Result<PathBuf, Error> {
        let name = Path::new(&asset.name).file_name().ok_or_else(|| Error::Unsupported("invalid asset name".into()))?;
        tokio::fs::create_dir_all(dir).await?;

        let target = dir.join(name);
        let part = dir.join(format!("{}.part", name.to_string_lossy()));
        let total_hint = asset.size;

        if target.is_file() && verify(&target, total_hint, sha256).await.is_ok() {
            progress(Progress { downloaded: total_hint, total: total_hint });

            return Ok(target);
        }

        let _ = tokio::fs::remove_file(&target).await;

        let mut offset = tokio::fs::metadata(&part).await.map(|meta| meta.len()).unwrap_or(0);

        if total_hint > 0 && offset > total_hint {
            let _ = tokio::fs::remove_file(&part).await;
            offset = 0;
        }

        // 已经下满而未改名的 `.part`：直接校验
        let finished = total_hint > 0 && offset == total_hint;

        if !finished {
            let mut request = self.http.get(&asset.url);

            if offset > 0 {
                request = request.header(header::RANGE, format!("bytes={offset}-"));
            }

            let response = request.send().await?;
            let status = response.status();

            let (mut downloaded, total, mut file) = match status {
                StatusCode::PARTIAL_CONTENT => {
                    let file = tokio::fs::OpenOptions::new().append(true).open(&part).await?;
                    (offset, if total_hint > 0 { total_hint } else { offset + response.content_length().unwrap_or(0) }, file)
                }
                StatusCode::OK => {
                    // 服务器忽略了 Range：从头开始
                    let file = tokio::fs::File::create(&part).await?;
                    (0, response.content_length().unwrap_or(total_hint), file)
                }
                StatusCode::RANGE_NOT_SATISFIABLE => {
                    let _ = tokio::fs::remove_file(&part).await;

                    return Err(Error::Status(status.as_u16()));
                }
                other => return Err(Error::Status(other.as_u16())),
            };

            let mut stream = response.bytes_stream();
            let mut last = Instant::now();
            progress(Progress { downloaded, total });

            while let Some(chunk) = stream.next().await {
                if cancel.is_cancelled() {
                    file.flush().await?;

                    return Err(Error::Cancelled);
                }

                let chunk = chunk?;
                file.write_all(&chunk).await?;
                downloaded += chunk.len() as u64;

                if last.elapsed() >= Duration::from_millis(100) {
                    last = Instant::now();
                    progress(Progress { downloaded, total });
                }
            }

            file.flush().await?;
            file.sync_all().await?;
            drop(file);

            if cancel.is_cancelled() {
                return Err(Error::Cancelled);
            }

            progress(Progress { downloaded, total: total.max(downloaded) });
        }

        if let Err(error) = verify(&part, total_hint, sha256).await {
            let _ = tokio::fs::remove_file(&part).await;

            return Err(error);
        }

        tokio::fs::rename(&part, &target).await?;

        Ok(target)
    }
}

/// 校验大小（`expected_size` 为 0 时跳过）与 SHA-256（`sha256` 为 `None` 时跳过）
async fn verify(path: &Path, expected_size: u64, sha256: Option<&str>) -> Result<(), Error> {
    let size = tokio::fs::metadata(path).await?.len();

    if expected_size > 0 && size != expected_size {
        return Err(Error::SizeMismatch { expected: expected_size, actual: size });
    }

    if let Some(expected) = sha256 {
        let path = path.to_path_buf();
        let actual = tokio::task::spawn_blocking(move || file_sha256(&path)).await.map_err(io::Error::other)??;

        if !actual.eq_ignore_ascii_case(expected.trim()) {
            return Err(Error::ChecksumMismatch);
        }
    }

    Ok(())
}

/// 文件的 SHA-256（十六进制小写）
pub fn file_sha256(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    io::copy(&mut file, &mut hasher)?;

    Ok(hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect())
}

/// 在 `SHA256SUMS.txt` 里找某个文件的摘要，行格式 `<sha256>  <文件名>`（文件名前可有 `*`）
pub fn find_checksum(sums: &str, name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, file) = line.trim().split_once(char::is_whitespace)?;
        let file = file.trim().trim_start_matches('*');

        (file == name && hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())).then(|| hash.to_ascii_lowercase())
    })
}

/// 启动脱离当前进程的安装步骤，调用后应用应立即退出：
/// Windows 运行 NSIS 安装程序（静默，等本进程退出后覆盖安装并重启）；
/// Linux 的 AppImage 替换 `$APPIMAGE` 后重启，deb 经 `pkexec dpkg -i` 安装后重启
pub fn install(plan: &Plan, downloaded: &Path) -> Result<(), Error> {
    let mut command = match (Platform::current(), plan.asset.as_ref().map(|asset| asset.package)) {
        (Platform::Windows, Some(Package::Exe)) => windows_command(downloaded, std::process::id()),
        (Platform::Linux, Some(Package::AppImage)) => {
            let target = std::env::var_os("APPIMAGE")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .ok_or_else(|| Error::Unsupported("APPIMAGE is not set".into()))?;

            appimage_command(downloaded, &target, std::process::id())
        }
        (Platform::Linux, Some(Package::Deb)) => deb_command(downloaded, &std::env::current_exe()?, std::process::id()),
        _ => return Err(Error::Unsupported("this platform opens the release page instead".into())),
    };

    detach(&mut command);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;

    Ok(())
}

fn detach(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt as _;
        command.process_group(0);
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
        command.creation_flags(0x0000_0008 | 0x0000_0200);
    }

    #[cfg(not(any(unix, windows)))]
    let _ = command;
}

pub fn windows_command(installer: &Path, pid: u32) -> Command {
    let mut command = Command::new(installer);
    command.args(["/S", "/UPDATE", &format!("/PID={pid}")]);

    command
}

/// 等进程 `$1` 退出，把 `$2` 移到 `$3` 并启动 `$3`
const APPIMAGE_SCRIPT: &str = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; chmod 755 "$2" && mv -f "$2" "$3" && exec "$3""#;

/// 等进程 `$1` 退出，安装 deb `$2` 成功后启动 `$3`
const DEB_SCRIPT: &str = r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; if pkexec dpkg -i "$2"; then exec "$3"; fi"#;

pub fn appimage_command(downloaded: &Path, target: &Path, pid: u32) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", APPIMAGE_SCRIPT, "sh", &pid.to_string()]).arg(downloaded).arg(target);

    command
}

pub fn deb_command(downloaded: &Path, executable: &Path, pid: u32) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", DEB_SCRIPT, "sh", &pid.to_string()]).arg(downloaded).arg(executable);

    command
}

/// 清理下载目录里不属于当前版本的旧安装包与残留的 `.part`
pub fn clean(dir: &Path, keep: &[&str]) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let base = name.strip_suffix(".part").unwrap_or(&name);

        if !keep.contains(&base) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(names: &[&str]) -> Release {
        Release {
            version: "1.0.0".into(),
            tag: "v1.0.0".into(),
            name: String::new(),
            notes: String::new(),
            published_at: None,
            page: "https://example.test/release".into(),
            prerelease: false,
            assets: names.iter().map(|name| Asset::classify(name, &format!("https://example.test/{name}"), 10)).collect(),
        }
    }

    #[test]
    fn plans_follow_the_platform() {
        let release = release(&[
            "ShotPoet-1.0.0.dmg",
            "ShotPoet-1.0.0-arm64.dmg",
            "ShotPoet-Setup-1.0.0.exe",
            "ShotPoet-1.0.0.AppImage",
            "ShotPoet-1.0.0-arm64.AppImage",
            "shotpoet_1.0.0_amd64.deb",
            "shotpoet_1.0.0_arm64.deb",
        ]);

        let mac = plan_for(&release, Platform::Mac, Arch::Arm64, false).unwrap();
        assert_eq!((mac.method, mac.asset.is_none()), (Method::OpenPage, true));

        let windows = plan_for(&release, Platform::Windows, Arch::X64, false).unwrap();
        assert_eq!((windows.method, windows.asset.unwrap().name.as_str()), (Method::Silent, "ShotPoet-Setup-1.0.0.exe"));

        let image = plan_for(&release, Platform::Linux, Arch::Arm64, true).unwrap();
        assert_eq!(image.asset.unwrap().name, "ShotPoet-1.0.0-arm64.AppImage");

        let deb = plan_for(&release, Platform::Linux, Arch::X64, false).unwrap();
        assert_eq!(deb.asset.unwrap().name, "shotpoet_1.0.0_amd64.deb");

        assert!(matches!(plan_for(&release, Platform::Windows, Arch::Arm64, false).map(|plan| plan.asset.unwrap().arch), Ok(Arch::X64)));
        assert!(matches!(plan_for(&self::release(&["ShotPoet-1.0.0.dmg"]), Platform::Linux, Arch::X64, false), Err(Error::NoPackage)));
    }

    #[test]
    fn checksum_lookup() {
        let hash = "a".repeat(64);
        let sums = format!("{hash}  ShotPoet-1.0.0.dmg\n{}  *other.deb\nnot a line\n", "B".repeat(64));

        assert_eq!(find_checksum(&sums, "ShotPoet-1.0.0.dmg"), Some(hash));
        assert_eq!(find_checksum(&sums, "other.deb"), Some("b".repeat(64)));
        assert_eq!(find_checksum(&sums, "missing"), None);
        assert_eq!(find_checksum("abc  x", "x"), None);
    }

    #[test]
    fn windows_arguments() {
        let command = windows_command(Path::new("C:/Temp/ShotPoet-Setup-1.0.0.exe"), 42);
        let arguments: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();

        assert_eq!(arguments, ["/S", "/UPDATE", "/PID=42"]);
    }

    #[test]
    fn clean_keeps_the_current_installer() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        for name in ["new.exe", "new.exe.part", "old.exe", "old.exe.part"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }

        clean(&dir, &["new.exe"]);

        let mut left: Vec<_> =
            std::fs::read_dir(&dir).unwrap().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left, ["new.exe", "new.exe.part"]);
    }

    #[cfg(unix)]
    #[test]
    fn appimage_is_replaced_and_started() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let new = dir.join("new.AppImage");
        let target = dir.join("ShotPoet.AppImage");
        let marker = dir.join("started");

        std::fs::write(&target, "old").unwrap();
        std::fs::write(&new, format!("#!/bin/sh\necho started > '{}'\n", marker.display())).unwrap();

        // 进程号 0x7fff_fffe 不存在，不需要等待
        let status = appimage_command(&new, &target, 0x7fff_fffe).status().unwrap();

        assert!(status.success());
        assert!(marker.is_file());
        assert!(!new.exists());
        assert!(std::fs::read_to_string(&target).unwrap().contains("started"));
    }

    #[cfg(unix)]
    #[test]
    fn deb_arguments_are_positional() {
        let command = deb_command(Path::new("/tmp/a b.deb"), Path::new("/opt/ShotPoet/shotpoet"), 7);
        let arguments: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();

        assert_eq!(&arguments[2..], ["sh", "7", "/tmp/a b.deb", "/opt/ShotPoet/shotpoet"]);
    }
}
