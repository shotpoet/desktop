//! 测试公共部分：用 `ffmpeg` 命令行的 `lavfi` 生成素材到临时目录，没有 ffmpeg 时由调用方跳过

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

use shotpoet_player::Frame;

pub fn ffmpeg_available() -> bool {
    Command::new("ffmpeg").arg("-version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|status| status.success())
}

/// 没有 ffmpeg 命令行时跳过当前测试
#[macro_export]
macro_rules! require_ffmpeg {
    () => {
        if !common::ffmpeg_available() {
            eprintln!("跳过：没有 ffmpeg 命令行");
            return;
        }
    };
}

/// 默认输出设备是否存在
pub fn has_audio_device() -> bool {
    use cpal::traits::HostTrait;

    cpal::default_host().default_output_device().is_some()
}

/// 唯一的临时目录，丢弃时删除
pub struct Tmp(pub PathBuf);

impl Tmp {
    pub fn new() -> Tmp {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);

        let dir =
            std::env::temp_dir().join(format!("shotpoet-player-test-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));

        std::fs::create_dir_all(&dir).unwrap();

        Tmp(dir)
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    /// 运行 ffmpeg，输出文件为 `name`，返回其路径
    pub fn make(&self, name: &str, args: &[&str]) -> PathBuf {
        let path = self.path(name);
        let output = Command::new("ffmpeg").args(["-v", "error", "-y"]).args(args).arg(&path).output().expect("run ffmpeg");

        assert!(output.status.success(), "ffmpeg 生成 {name} 失败：{}", String::from_utf8_lossy(&output.stderr));

        path
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const TESTSRC: &str = "testsrc2=size=640x360:rate=25:duration=4";

/// 640x360、25 fps、4 秒、H.264，带 44.1 kHz 正弦音轨
pub fn make_av(tmp: &Tmp) -> PathBuf {
    tmp.make(
        "av.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            TESTSRC,
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:sample_rate=44100:duration=4",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            "25",
            "-pix_fmt",
            "yuv420p",
            "-c:a",
            "aac",
            "-shortest",
        ],
    )
}

/// 只有视频
pub fn make_video_only(tmp: &Tmp, name: &str, size: &str, rate: u32, seconds: u32) -> PathBuf {
    tmp.make(
        name,
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("testsrc2=size={size}:rate={rate}:duration={seconds}"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-g",
            &rate.to_string(),
            "-pix_fmt",
            "yuv420p",
        ],
    )
}

/// 用 ffmpeg 命令行取 `time` 时刻的一帧（RGBA，显示方向，已自动转正），作为对照
pub fn cli_frame(path: &Path, time: f64, width: u32, height: u32) -> Frame {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", &format!("{time:.4}"), "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .expect("run ffmpeg");

    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert_eq!(output.stdout.len(), width as usize * height as usize * 4, "ffmpeg 输出尺寸与预期不符");

    Frame::new(width, height, time, output.stdout)
}
