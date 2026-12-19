//! 素材来源：本机文件，或带请求头的 URL

use std::{
    path::{Path, PathBuf},
    sync::Once,
};

use ffmpeg_next as ffmpeg;

use crate::error::Result;

/// 素材来源。云端文件由调用方给出完整 URL 与请求头（如 `Cookie: sp_session=…`）
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    Path(PathBuf),
    Url { url: String, headers: Vec<(String, String)> },
}

impl Source {
    pub fn path(path: impl Into<PathBuf>) -> Self {
        Source::Path(path.into())
    }

    pub fn url(url: impl Into<String>, headers: impl IntoIterator<Item = (String, String)>) -> Self {
        Source::Url { url: url.into(), headers: headers.into_iter().collect() }
    }

    /// 同一素材的稳定标识，用作解码器池与探测缓存的键；请求头不同的同一 URL 视为同一素材（请求头只影响鉴权）
    pub fn key(&self) -> String {
        match self {
            Source::Path(path) => path.to_string_lossy().into_owned(),
            Source::Url { url, .. } => url.clone(),
        }
    }

    /// 打开解封装器，已读取流信息
    pub(crate) fn open(&self) -> Result<ffmpeg::format::context::Input> {
        init();

        match self {
            Source::Path(path) => Ok(ffmpeg::format::input(path)?),
            Source::Url { url, headers } => {
                let mut options = ffmpeg::Dictionary::new();

                if !headers.is_empty() {
                    let joined: String = headers.iter().map(|(name, value)| format!("{name}: {value}\r\n")).collect();

                    options.set("headers", &joined);
                }

                if url.starts_with("http://") || url.starts_with("https://") {
                    // 网络抖动时重连；读写超时 15 秒（单位微秒）
                    options.set("reconnect", "1");
                    options.set("reconnect_streamed", "1");
                    options.set("reconnect_delay_max", "5");
                    options.set("rw_timeout", "15000000");
                }

                Ok(ffmpeg::format::input_with_dictionary(url, options)?)
            }
        }
    }
}

impl From<PathBuf> for Source {
    fn from(path: PathBuf) -> Self {
        Source::Path(path)
    }
}

impl From<&PathBuf> for Source {
    fn from(path: &PathBuf) -> Self {
        Source::Path(path.clone())
    }
}

impl From<&Path> for Source {
    fn from(path: &Path) -> Self {
        Source::Path(path.to_owned())
    }
}

/// 以 `http://` 或 `https://` 开头的字符串视为不带请求头的 URL，其余视为本机路径
impl From<&str> for Source {
    fn from(value: &str) -> Self {
        if value.starts_with("http://") || value.starts_with("https://") {
            Source::Url { url: value.to_owned(), headers: Vec::new() }
        } else {
            Source::Path(PathBuf::from(value))
        }
    }
}

impl From<String> for Source {
    fn from(value: String) -> Self {
        Source::from(value.as_str())
    }
}

/// 初始化 ffmpeg 并把日志降到只输出错误
pub(crate) fn init() {
    static INIT: Once = Once::new();

    INIT.call_once(|| {
        let _ = ffmpeg::init();
        ffmpeg::log::set_level(ffmpeg::log::Level::Error);
    });
}
