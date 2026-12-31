//! 端到端测试的公共部分：用 ffmpeg 的 `lavfi` 在临时目录生成素材，用 ffprobe 检查成片；没有 ffmpeg 时返回 `None` 让测试跳过

#![allow(dead_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use shotpoet_editor::{Item, Timeline, Track, TrackKind};
use shotpoet_exporter::{Source, Toolchain, probe};

pub struct Env {
    pub tools: Toolchain,
    pub dir: tempfile::TempDir,
}

/// ffmpeg 与 ffprobe 都能找到时才有环境
pub fn env() -> Option<Env> {
    let tools = Toolchain::locate(None).ok()?;

    tools.ffprobe.as_ref()?;
    tools.pick_encoder().ok()?;

    Some(Env { tools, dir: tempfile::tempdir().ok()? })
}

impl Env {
    fn ffmpeg(&self, args: &[&str]) {
        let status = Command::new(&self.tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-y"])
            .args(args)
            .stdin(Stdio::null())
            .status()
            .unwrap();

        assert!(status.success(), "ffmpeg {args:?}");
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// 带声音的测试视频：`testsrc2` 画面加 `sine` 音轨
    pub fn video(&self, name: &str, seconds: f64, size: &str, audio: bool) -> Source {
        let path = self.path(name);
        let (video, sine) = (format!("testsrc2=s={size}:r=30:d={seconds}"), format!("sine=frequency=440:sample_rate=48000:d={seconds}"));
        let mut args = vec!["-f", "lavfi", "-i", &video];

        if audio {
            args.extend(["-f", "lavfi", "-i", &sine, "-c:a", "aac"]);
        }

        args.extend(["-c:v", self.tools.pick_encoder().unwrap(), "-pix_fmt", "yuv420p", "-g", "30", path.to_str().unwrap()]);
        self.ffmpeg(&args);

        probe(&self.tools, &path, name).unwrap()
    }

    pub fn image(&self, name: &str, size: &str) -> Source {
        let path = self.path(name);
        let source = format!("smptebars=s={size}:d=1");

        self.ffmpeg(&["-f", "lavfi", "-i", &source, "-frames:v", "1", path.to_str().unwrap()]);

        probe(&self.tools, &path, name).unwrap()
    }

    /// 纯色图片
    pub fn solid(&self, name: &str, color: &str, size: &str) -> Source {
        let path = self.path(name);

        self.ffmpeg(&["-f", "lavfi", "-i", &format!("color={color}:s={size}:d=1"), "-frames:v", "1", path.to_str().unwrap()]);

        probe(&self.tools, &path, name).unwrap()
    }

    pub fn sound(&self, name: &str, seconds: f64) -> Source {
        let path = self.path(name);
        let source = format!("sine=frequency=880:sample_rate=48000:d={seconds}");

        self.ffmpeg(&["-f", "lavfi", "-i", &source, "-c:a", "aac", path.to_str().unwrap()]);

        probe(&self.tools, &path, name).unwrap()
    }

    /// 设了环境变量 `SHOTPOET_TEST_KEEP` 时把成片复制过去，便于人工查看
    pub fn keep(&self, path: &Path) {
        if let Some(dir) = std::env::var_os("SHOTPOET_TEST_KEEP") {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::copy(path, PathBuf::from(dir).join(path.file_name().unwrap()));
        }
    }

    /// 成片的流信息
    pub fn inspect(&self, path: &Path) -> Info {
        self.keep(path);

        let output = Command::new(self.tools.ffprobe.as_ref().unwrap())
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration:stream=codec_type,codec_name,width,height,avg_frame_rate",
                "-of",
                "json",
            ])
            .arg(path)
            .output()
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let streams = json["streams"].as_array().unwrap();
        let video = streams.iter().find(|stream| stream["codec_type"] == "video").expect("video stream");
        let audio = streams.iter().find(|stream| stream["codec_type"] == "audio");
        let rate = video["avg_frame_rate"].as_str().unwrap();
        let (numerator, denominator) = rate.split_once('/').unwrap();

        Info {
            duration: json["format"]["duration"].as_str().unwrap().parse().unwrap(),
            width: video["width"].as_u64().unwrap() as u32,
            height: video["height"].as_u64().unwrap() as u32,
            fps: numerator.parse::<f64>().unwrap() / denominator.parse::<f64>().unwrap(),
            video_codec: video["codec_name"].as_str().unwrap().to_owned(),
            audio_codec: audio.map(|stream| stream["codec_name"].as_str().unwrap().to_owned()),
        }
    }

    /// 取成片某一刻的一帧，缩成 `w x h` 的原始 RGB 数据
    pub fn frame(&self, path: &Path, time: f64, w: u32, h: u32) -> Vec<u8> {
        let output = Command::new(&self.tools.ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-ss", &time.to_string(), "-i"])
            .arg(path)
            .args(["-frames:v", "1", "-vf", &format!("scale={w}:{h}:flags=area"), "-f", "rawvideo", "-pix_fmt", "rgb24", "-"])
            .output()
            .unwrap();

        assert_eq!(output.stdout.len(), (w * h * 3) as usize, "取帧失败：{}", String::from_utf8_lossy(&output.stderr));

        output.stdout
    }
}

pub struct Info {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub video_codec: String,
    pub audio_codec: Option<String>,
}

/// 片段 `key` 指向素材名 `id`
pub fn clip(key: &str, id: &str) -> Item {
    Item { key: key.into(), upload: Some(id.into()), ..Default::default() }
}

pub fn track(key: &str, kind: TrackKind, main: bool, items: Vec<Item>) -> Track {
    Track {
        key: key.into(),
        kind,
        main: main.then_some(true),
        muted: None,
        hidden: None,
        locked: None,
        subtitles: None,
        intro: None,
        outro: None,
        items,
    }
}

pub fn timeline(tracks: Vec<Track>) -> Timeline {
    Timeline { tracks, ratio: None }
}

pub fn sources(list: Vec<(&str, Source)>) -> HashMap<String, Source> {
    list.into_iter().map(|(id, source)| (id.to_owned(), source)).collect()
}

/// 画面在 `(x, y)`（0 到 1）处的平均颜色，取一小块
pub fn pixel(frame: &[u8], w: u32, h: u32, x: f64, y: f64) -> [u8; 3] {
    let (px, py) = (((x * f64::from(w)) as u32).min(w - 1), ((y * f64::from(h)) as u32).min(h - 1));
    let index = ((py * w + px) * 3) as usize;

    [frame[index], frame[index + 1], frame[index + 2]]
}
