//! 更新检查：读取 GitHub Releases 上最新的桌面客户端版本，比较语义化版本并按平台列出安装包地址；
//! 只做读取，不下载也不安装。旧客户端用 electron-updater 读取同一个公开仓库（`electron-builder.yml` 的 `publish`），不带登录会话

use std::cmp::Ordering;

use reqwest::{StatusCode, header};
use serde::Deserialize;
use url::Url;

/// 发布桌面客户端安装包的公开仓库
pub const REPOSITORY: &str = "shotpoet/desktop-releases";

/// GitHub 接口的默认地址
pub const GITHUB_API: &str = "https://api.github.com";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// GitHub 限流（403 或 429 且额度用尽）：`reset` 为额度恢复的 Unix 时间（秒），`retry_after` 为 `Retry-After` 的秒数
    #[error("rate limited by GitHub")]
    RateLimited { reset: Option<u64>, retry_after: Option<u64> },
    /// 仓库还没有发布过版本（404）
    #[error("no release published")]
    NotFound,
    #[error("{message}")]
    Status { status: u16, message: String },
    /// 版本号不是合法的语义化版本
    #[error("invalid version: {0}")]
    InvalidVersion(String),
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("unexpected response: {0}")]
    Decode(#[from] serde_json::Error),
}

/// 语义化版本：`v` 前缀与构建元数据（`+` 之后）在解析时去掉，不参与比较
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    /// 预发布标识，如 `beta.1` 的 `["beta", "1"]`，正式版为空
    pub pre: Vec<String>,
}

impl Version {
    /// 解析 `1.2.3`、`v1.2.3`、`1.2.3-beta.1+build`；缺少次版本或修订号时补 0，不合法时为 `None`
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let text = text.split('+').next()?;
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (text, None),
        };

        let mut numbers = core.split('.');
        let mut next = |required: bool| -> Option<u64> {
            match numbers.next() {
                Some(part)
                    if !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()) && (part == "0" || !part.starts_with('0')) =>
                {
                    part.parse().ok()
                }
                Some(_) => None,
                None if required => None,
                None => Some(0),
            }
        };

        let (major, minor, patch) = (next(true)?, next(false)?, next(false)?);

        if numbers.next().is_some() {
            return None;
        }

        let pre = match pre {
            Some(pre) => {
                let identifiers: Vec<String> = pre.split('.').map(str::to_owned).collect();

                if identifiers.iter().any(|item| item.is_empty() || !item.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'))
                {
                    return None;
                }

                identifiers
            }
            None => Vec::new(),
        };

        Some(Self { major, minor, patch, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch)).then_with(|| {
            match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // 正式版高于同号的预发布版
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => compare_pre(&self.pre, &other.pre),
            }
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}.{}.{}", self.major, self.minor, self.patch)?;

        if !self.pre.is_empty() {
            write!(formatter, "-{}", self.pre.join("."))?;
        }

        Ok(())
    }
}

/// 预发布标识逐项比较：数字按数值比较，数字低于字母数字混合的标识，前缀相同时项数多的更高
fn compare_pre(left: &[String], right: &[String]) -> Ordering {
    for (a, b) in left.iter().zip(right) {
        let order = match (a.parse::<u64>(), b.parse::<u64>()) {
            (Ok(a), Ok(b)) => a.cmp(&b),
            (Ok(_), Err(_)) => Ordering::Less,
            (Err(_), Ok(_)) => Ordering::Greater,
            (Err(_), Err(_)) => a.cmp(b),
        };

        if order != Ordering::Equal {
            return order;
        }
    }

    left.len().cmp(&right.len())
}

/// 比较两个版本号文字，任一不合法时返回 `InvalidVersion`
pub fn compare(left: &str, right: &str) -> Result<Ordering, Error> {
    let parse = |text: &str| Version::parse(text).ok_or_else(|| Error::InvalidVersion(text.to_owned()));

    Ok(parse(left)?.cmp(&parse(right)?))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Windows,
    Linux,
    /// 更新元数据（`latest*.yml`、`.blockmap`）与无法识别的附件
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arch {
    X64,
    Arm64,
    Universal,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Package {
    Dmg,
    Zip,
    Exe,
    AppImage,
    Deb,
    Other,
}

impl Platform {
    /// 当前运行的平台
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else {
            Self::Other
        }
    }
}

impl Arch {
    /// 当前运行的架构
    pub fn current() -> Self {
        if cfg!(target_arch = "aarch64") {
            Self::Arm64
        } else if cfg!(target_arch = "x86_64") {
            Self::X64
        } else {
            Self::Unknown
        }
    }
}

/// Release 的一个安装包附件
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
    pub platform: Platform,
    pub arch: Arch,
    pub package: Package,
    /// GitHub 给出的 SHA-256 摘要（十六进制小写），没有时为 `None`
    pub sha256: Option<String>,
}

impl Asset {
    /// 按文件名识别平台、架构与安装包类型，命名取自 `electron-builder.yml`：
    /// macOS 为 `ShotPoet-<版本>[-arm64].dmg`、`ShotPoet-<版本>[-arm64]-mac.zip`，Windows 为 `ShotPoet-Setup-<版本>.exe`（仅 x64），
    /// Linux 为 `ShotPoet-<版本>[-arm64].AppImage`、`shotpoet_<版本>_<amd64|arm64>.deb`；没有架构标记的 macOS 与 Linux 附件为 x64
    pub fn classify(name: &str, url: &str, size: u64) -> Self {
        let lower = name.to_ascii_lowercase();
        let (platform, package) = if lower.ends_with(".dmg") {
            (Platform::Mac, Package::Dmg)
        } else if lower.ends_with(".zip") {
            (Platform::Mac, Package::Zip)
        } else if lower.ends_with(".exe") {
            (Platform::Windows, Package::Exe)
        } else if lower.ends_with(".appimage") {
            (Platform::Linux, Package::AppImage)
        } else if lower.ends_with(".deb") {
            (Platform::Linux, Package::Deb)
        } else {
            (Platform::Other, Package::Other)
        };

        let arch = if platform == Platform::Other {
            Arch::Unknown
        } else if lower.contains("arm64") || lower.contains("aarch64") {
            Arch::Arm64
        } else if lower.contains("universal") {
            Arch::Universal
        } else {
            Arch::X64
        };

        Self { name: name.to_owned(), url: url.to_owned(), size, platform, arch, package, sha256: None }
    }
}

/// 最新的 Release：`version` 为去掉 `v` 前缀的版本号
#[derive(Clone, Debug)]
pub struct Release {
    pub version: String,
    pub tag: String,
    pub name: String,
    /// 发布说明（Markdown）
    pub notes: String,
    pub published_at: Option<String>,
    pub page: String,
    pub prerelease: bool,
    pub assets: Vec<Asset>,
}

impl Release {
    /// 某个平台与架构的安装包：优先取安装程序（`dmg`、`exe`、`AppImage`），其次是压缩包与 `deb`；
    /// 架构不符时 macOS 可退而取通用包
    pub fn asset_for(&self, platform: Platform, arch: Arch) -> Option<&Asset> {
        let rank = |asset: &Asset| match asset.package {
            Package::Dmg | Package::Exe | Package::AppImage => 0,
            Package::Zip | Package::Deb => 1,
            Package::Other => 2,
        };

        self.assets
            .iter()
            .filter(|asset| {
                asset.platform == platform && asset.package != Package::Other && (asset.arch == arch || asset.arch == Arch::Universal)
            })
            .min_by_key(|asset| (rank(asset), asset.arch != arch))
    }

    /// 当前平台与架构的安装包
    pub fn asset_for_current(&self) -> Option<&Asset> {
        self.asset_for(Platform::current(), Arch::current())
    }
}

/// 检查结果
#[derive(Clone, Debug)]
pub enum Outcome {
    /// 当前已是最新（含当前版本高于已发布的版本），`latest` 为已发布的最新版本号
    UpToDate {
        latest: String,
    },
    Available(Release),
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    #[serde(default)]
    browser_download_url: String,
    #[serde(default)]
    size: u64,
    /// 形如 `sha256:<十六进制>`
    #[serde(default)]
    digest: Option<String>,
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Option<Vec<RawAsset>>,
}

/// 更新检查器：读取公开仓库的最新 Release，不带登录会话
pub struct Updater {
    http: reqwest::Client,
    api: Url,
    repository: String,
}

impl Updater {
    /// 读取 `REPOSITORY` 在 GitHub 上的最新 Release
    pub fn new() -> Self {
        Self::with_api(Url::parse(GITHUB_API).expect("valid api url"), REPOSITORY)
    }

    /// 指定接口地址与仓库（`owner/repo`），测试时指向本机模拟服务
    pub fn with_api(api: Url, repository: &str) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("valid http client");

        Self { http, api, repository: repository.to_owned() }
    }

    /// 读取最新的正式 Release（GitHub 的 `releases/latest` 不含草稿与预发布）
    pub async fn latest(&self) -> Result<Release, Error> {
        let url = self.api.join(&format!("/repos/{}/releases/latest", self.repository)).expect("valid path");
        let response = self.http.get(url).header(header::ACCEPT, "application/vnd.github+json").send().await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await?;

        if !status.is_success() {
            let number =
                |name: &str| headers.get(name).and_then(|value| value.to_str().ok()).and_then(|value| value.trim().parse::<u64>().ok());
            let exhausted = number("x-ratelimit-remaining") == Some(0) || number("retry-after").is_some();

            return Err(match status {
                StatusCode::NOT_FOUND => Error::NotFound,
                StatusCode::TOO_MANY_REQUESTS => {
                    Error::RateLimited { reset: number("x-ratelimit-reset"), retry_after: number("retry-after") }
                }
                StatusCode::FORBIDDEN if exhausted => {
                    Error::RateLimited { reset: number("x-ratelimit-reset"), retry_after: number("retry-after") }
                }
                _ => {
                    #[derive(Deserialize)]
                    struct Body {
                        message: Option<String>,
                    }

                    let message = serde_json::from_slice::<Body>(&body)
                        .ok()
                        .and_then(|body| body.message)
                        .unwrap_or_else(|| status.canonical_reason().unwrap_or_default().to_owned());

                    Error::Status { status: status.as_u16(), message }
                }
            });
        }

        let raw: RawRelease = serde_json::from_slice(&body)?;
        let version = Version::parse(&raw.tag_name).ok_or_else(|| Error::InvalidVersion(raw.tag_name.clone()))?;
        let assets = raw
            .assets
            .unwrap_or_default()
            .iter()
            .map(|asset| Asset {
                sha256: asset.digest.as_deref().and_then(|digest| digest.strip_prefix("sha256:")).map(str::to_ascii_lowercase),
                ..Asset::classify(&asset.name, &asset.browser_download_url, asset.size)
            })
            .collect();

        Ok(Release {
            version: version.to_string(),
            tag: raw.tag_name,
            name: raw.name.unwrap_or_default(),
            notes: raw.body.unwrap_or_default(),
            published_at: raw.published_at,
            page: raw.html_url,
            prerelease: raw.prerelease,
            assets,
        })
    }

    /// 与当前版本比较，最新版本高于当前版本时为 `Available`
    pub async fn check(&self, current: &str) -> Result<Outcome, Error> {
        let current = Version::parse(current).ok_or_else(|| Error::InvalidVersion(current.to_owned()))?;
        let release = self.latest().await?;
        let latest = Version::parse(&release.version).ok_or_else(|| Error::InvalidVersion(release.version.clone()))?;

        Ok(if latest > current { Outcome::Available(release) } else { Outcome::UpToDate { latest: release.version } })
    }

    /// 与本客户端的版本（`CARGO_PKG_VERSION`）比较
    pub async fn check_current(&self) -> Result<Outcome, Error> {
        self.check(env!("CARGO_PKG_VERSION")).await
    }
}

impl Default for Updater {
    fn default() -> Self {
        Self::new()
    }
}
