//! 定位 ffmpeg 与 ffprobe，检查滤镜与编码器

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::ExportError;

#[derive(Clone, Debug)]
pub struct Toolchain {
    pub ffmpeg: PathBuf,
    pub ffprobe: Option<PathBuf>,
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);

    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(&file)).find(|path| path.is_file())
}

impl Toolchain {
    /// 定位顺序：显式指定的路径、环境变量 `SHOTPOET_FFMPEG`、`PATH`；ffprobe 取 `SHOTPOET_FFPROBE`、ffmpeg 同目录、`PATH`
    pub fn locate(explicit: Option<&Path>) -> Result<Self, ExportError> {
        let ffmpeg = match explicit.map(Path::to_path_buf).or_else(|| std::env::var_os("SHOTPOET_FFMPEG").filter(|value| !value.is_empty()).map(PathBuf::from)) {
            Some(path) if path.is_file() => path,
            Some(path) => return Err(ExportError::Unsupported(format!("ffmpeg not found at {}", path.display()))),
            None => find_in_path("ffmpeg").ok_or_else(|| ExportError::Unsupported("ffmpeg not found".into()))?,
        };

        let sibling = ffmpeg.parent().map(|dir| dir.join(format!("ffprobe{}", std::env::consts::EXE_SUFFIX))).filter(|path| path.is_file());
        let ffprobe = std::env::var_os("SHOTPOET_FFPROBE").map(PathBuf::from).filter(|path| path.is_file()).or(sibling).or_else(|| find_in_path("ffprobe"));

        Ok(Self { ffmpeg, ffprobe })
    }

    fn list(&self, flag: &str) -> Result<String, ExportError> {
        let output = Command::new(&self.ffmpeg).args(["-hide_banner", flag]).stdin(Stdio::null()).output().map_err(|error| ExportError::Unsupported(format!("cannot run ffmpeg: {error}")))?;

        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }

    fn has(listing: &str, name: &str) -> bool {
        listing.lines().any(|line| line.split_whitespace().nth(1) == Some(name))
    }

    /// 检查导出用到的滤镜都存在
    pub fn require_filters(&self, names: &[&str]) -> Result<(), ExportError> {
        let listing = self.list("-filters")?;

        match names.iter().find(|name| !Self::has(&listing, name)) {
            Some(name) => Err(ExportError::Unsupported(format!("ffmpeg lacks the {name} filter"))),
            None => Ok(()),
        }
    }

    /// 选 H.264 编码器：`libx264` 优先，依次回退 `h264_videotoolbox`、`h264_mf`、`libopenh264`；还要有 AAC 编码器
    pub fn pick_encoder(&self) -> Result<&'static str, ExportError> {
        let listing = self.list("-encoders")?;

        if !Self::has(&listing, "aac") {
            return Err(ExportError::Unsupported("ffmpeg lacks the aac encoder".into()));
        }

        ["libx264", "h264_videotoolbox", "h264_mf", "libopenh264"].into_iter().find(|name| Self::has(&listing, name)).ok_or_else(|| ExportError::Unsupported("ffmpeg lacks an H.264 encoder".into()))
    }
}
