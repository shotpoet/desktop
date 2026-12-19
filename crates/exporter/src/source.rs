//! 素材：调用方把时间线片段的 `media`、`upload` 标识解析成本地文件；导出器不下载文件

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use shotpoet_editor::{Item, SourceInfo, SourceKind};

use crate::error::ExportError;
use crate::tools::Toolchain;

/// 一个可读的本地素材：`info` 为类型、时长（秒，图片为 0）与宽高，`has_audio` 为文件带不带声音
#[derive(Clone, Debug)]
pub struct Source {
    pub path: PathBuf,
    pub info: SourceInfo,
    pub has_audio: bool,
}

/// 把片段的素材标识解析成本地文件；解析不到时返回 `None`，导出报 `Missing`
pub trait SourceResolver {
    fn resolve(&self, item: &Item) -> Option<Source>;
}

impl<F: Fn(&Item) -> Option<Source>> SourceResolver for F {
    fn resolve(&self, item: &Item) -> Option<Source> {
        self(item)
    }
}

/// 素材标识：`media` 优先，其次 `upload`
pub fn source_id(item: &Item) -> Option<&str> {
    item.media.as_deref().or(item.upload.as_deref())
}

/// 按素材标识查表
impl SourceResolver for HashMap<String, Source> {
    fn resolve(&self, item: &Item) -> Option<Source> {
        self.get(source_id(item)?).cloned()
    }
}

/// 用 ffprobe 读文件的类型、时长、宽高与是否带声音，供调用方构造 `Source`
pub fn probe(tools: &Toolchain, path: &Path, id: &str) -> Result<Source, ExportError> {
    let ffprobe = tools.ffprobe.as_ref().ok_or_else(|| ExportError::Unsupported("ffprobe not found".into()))?;
    let output = Command::new(ffprobe)
        .args(["-v", "error", "-show_entries", "format=format_name,duration:stream=codec_type,width,height,duration", "-of", "json"])
        .arg(path)
        .stdin(Stdio::null())
        .output()?;

    if !output.status.success() {
        return Err(ExportError::Missing(format!("{id}: {}", String::from_utf8_lossy(&output.stderr).trim())));
    }

    let json: serde_json::Value = serde_json::from_slice(&output.stdout).map_err(|error| ExportError::Missing(format!("{id}: {error}")))?;
    let streams = json["streams"].as_array().cloned().unwrap_or_default();
    let video = streams.iter().find(|stream| stream["codec_type"] == "video");
    let has_audio = streams.iter().any(|stream| stream["codec_type"] == "audio");
    let number = |value: &serde_json::Value| value.as_str().and_then(|text| text.parse::<f64>().ok()).or_else(|| value.as_f64());
    let format_name = json["format"]["format_name"].as_str().unwrap_or("");
    let still = format_name.contains("image2") || format_name.ends_with("_pipe") || format_name == "webp_pipe";
    let duration =
        number(&json["format"]["duration"]).or_else(|| streams.iter().find_map(|stream| number(&stream["duration"]))).unwrap_or(0.0);

    let (kind, duration) = match video {
        Some(_) if still => (SourceKind::Image, 0.0),
        Some(_) => (SourceKind::Video, duration),
        None if has_audio => (SourceKind::Audio, duration),
        None => return Err(ExportError::Missing(format!("{id}: no media stream"))),
    };
    let dimension = |key: &str| video.and_then(|stream| stream[key].as_u64()).unwrap_or(0) as u32;

    Ok(Source {
        path: path.to_path_buf(),
        info: SourceInfo { kind, src: id.to_owned(), duration, width: dimension("width"), height: dimension("height") },
        has_audio: has_audio && kind != SourceKind::Image,
    })
}
