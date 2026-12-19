//! 定位 ffmpeg 与 ffprobe，检查滤镜与编码器

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::ExportError;

#[derive(Clone, Debug)]
pub struct Toolchain {
    pub ffmpeg: PathBuf,
    pub ffprobe: Option<PathBuf>,
}

fn exe_name(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

fn find_in(dirs: impl Iterator<Item = PathBuf>, name: &str) -> Option<PathBuf> {
    let file = exe_name(name);

    dirs.map(|dir| dir.join(&file)).find(|path| path.is_file())
}

/// 应用可执行文件所在的目录：安装包把 ffmpeg 与 ffprobe 放在这里
fn app_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// 定位时用到的外部输入，测试时可替换
#[derive(Default)]
struct Sources {
    explicit: Option<PathBuf>,
    ffmpeg_env: Option<PathBuf>,
    ffprobe_env: Option<PathBuf>,
    app_dir: Option<PathBuf>,
    path: Option<std::ffi::OsString>,
}

impl Sources {
    fn current(explicit: Option<&Path>) -> Self {
        let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty()).map(PathBuf::from);

        Self {
            explicit: explicit.map(Path::to_path_buf),
            ffmpeg_env: var("SHOTPOET_FFMPEG"),
            ffprobe_env: var("SHOTPOET_FFPROBE"),
            app_dir: app_dir(),
            path: std::env::var_os("PATH"),
        }
    }

    fn path_dirs(&self) -> Vec<PathBuf> {
        self.path.as_ref().map(|path| std::env::split_paths(path).collect()).unwrap_or_default()
    }
}

impl Toolchain {
    /// 定位顺序：显式指定的路径、环境变量 `SHOTPOET_FFMPEG`、应用可执行文件旁的 `ffmpeg`、`PATH`；
    /// ffprobe 取 `SHOTPOET_FFPROBE`、ffmpeg 同目录、`PATH`
    pub fn locate(explicit: Option<&Path>) -> Result<Self, ExportError> {
        Self::locate_from(Sources::current(explicit))
    }

    fn locate_from(sources: Sources) -> Result<Self, ExportError> {
        let ffmpeg = match sources.explicit.clone().or_else(|| sources.ffmpeg_env.clone()) {
            Some(path) if path.is_file() => path,
            Some(path) => return Err(ExportError::Unsupported(format!("ffmpeg not found at {}", path.display()))),
            None => find_in(sources.app_dir.clone().into_iter(), "ffmpeg")
                .or_else(|| find_in(sources.path_dirs().into_iter(), "ffmpeg"))
                .ok_or_else(|| ExportError::Unsupported("ffmpeg not found".into()))?,
        };

        let sibling = ffmpeg.parent().map(|dir| dir.join(exe_name("ffprobe"))).filter(|path| path.is_file());
        let ffprobe = sources
            .ffprobe_env
            .clone()
            .filter(|path| path.is_file())
            .or(sibling)
            .or_else(|| find_in(sources.path_dirs().into_iter(), "ffprobe"));

        Ok(Self { ffmpeg, ffprobe })
    }

    fn list(&self, flag: &str) -> Result<String, ExportError> {
        let output = Command::new(&self.ffmpeg)
            .args(["-hide_banner", flag])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| ExportError::Unsupported(format!("cannot run ffmpeg: {error}")))?;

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

        ["libx264", "h264_videotoolbox", "h264_mf", "libopenh264"]
            .into_iter()
            .find(|name| Self::has(&listing, name))
            .ok_or_else(|| ExportError::Unsupported("ffmpeg lacks an H.264 encoder".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(dir: &Path, name: &str) -> PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        let path = dir.join(exe_name(name));
        std::fs::write(&path, b"").unwrap();

        path
    }

    #[test]
    fn app_directory_comes_before_path_and_after_the_environment() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let app = root.join("app");
        let system = root.join("system");
        let custom = root.join("custom");
        let bundled = touch(&app, "ffmpeg");
        let bundled_probe = touch(&app, "ffprobe");
        let on_path = touch(&system, "ffmpeg");
        let override_path = touch(&custom, "ffmpeg");
        let path = std::env::join_paths([&system]).unwrap();

        let found = Toolchain::locate_from(Sources { app_dir: Some(app.clone()), path: Some(path.clone()), ..Sources::default() }).unwrap();
        assert_eq!(found.ffmpeg, bundled);
        assert_eq!(found.ffprobe, Some(bundled_probe));

        let found = Toolchain::locate_from(Sources {
            app_dir: Some(app.clone()),
            path: Some(path.clone()),
            ffmpeg_env: Some(override_path.clone()),
            ..Sources::default()
        })
        .unwrap();
        assert_eq!(found.ffmpeg, override_path);

        let found = Toolchain::locate_from(Sources {
            app_dir: Some(app.clone()),
            path: Some(path.clone()),
            explicit: Some(on_path.clone()),
            ffmpeg_env: Some(override_path),
            ..Sources::default()
        })
        .unwrap();
        assert_eq!(found.ffmpeg, on_path);

        // 应用旁没有 ffmpeg 时回退 PATH
        let found = Toolchain::locate_from(Sources { app_dir: Some(root.join("empty")), path: Some(path), ..Sources::default() }).unwrap();
        assert_eq!(found.ffmpeg, on_path);
    }

    #[test]
    fn missing_everywhere_is_an_error() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();

        assert!(
            Toolchain::locate_from(Sources {
                app_dir: Some(root.clone()),
                path: Some(std::env::join_paths([&root]).unwrap()),
                ..Sources::default()
            })
            .is_err()
        );
        assert!(Toolchain::locate_from(Sources { ffmpeg_env: Some(root.join("nope")), ..Sources::default() }).is_err());
    }
}
