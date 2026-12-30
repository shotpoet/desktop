//! 文本节点的代码成片。绘制程序在无站点会话的独立进程中运行

mod draw;
mod script;
mod text;

use std::io::{Read, Write};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::timeout;

pub const WORKER: &str = "--motion-worker";
pub const FPS: u32 = 30;
pub const MAX_SECONDS: u32 = 30;
pub const MAX_IMAGES: usize = 8;
pub const RATIOS: [&str; 5] = ["16:9", "9:16", "1:1", "4:3", "3:4"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub ratio: &'static str,
    pub seconds: u32,
}

fn header() -> &'static regex::Regex {
    static HEADER: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r"(?m)^//[ \t]*video[ \t]+(\d+:\d+)[ \t]+(\d+)s[^\n]*\n?").unwrap());
    &HEADER
}

impl Settings {
    pub fn read(source: &str) -> Self {
        let found = header().captures(source);
        let ratio = found.as_ref().and_then(|m| RATIOS.into_iter().find(|v| *v == &m[1])).unwrap_or(RATIOS[0]);
        let seconds = found.and_then(|m| m[2].parse::<u32>().ok()).filter(|s| *s > 0).unwrap_or(5).min(MAX_SECONDS);
        Self { ratio, seconds }
    }

    pub fn write(&self, source: &str) -> String {
        format!("// video {} {}s\n{}", self.ratio, self.seconds, header().replace(source, ""))
    }

    pub fn size(&self, preview: bool) -> (u32, u32) {
        let (w, h) = match self.ratio {
            "1:1" => (1080, 1080),
            "9:16" => (1080, 1920),
            "4:3" => (1440, 1080),
            "3:4" => (1080, 1440),
            _ => (1920, 1080),
        };
        if preview { (w / 2, h / 2) } else { (w, h) }
    }
}

pub struct Reference {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Job {
    source: String,
    width: u32,
    height: u32,
    duration: u32,
    images: Vec<(u32, u32)>,
}

impl Job {
    fn validate(&self) -> Result<()> {
        ensure!(self.source.len() <= 256 * 1024, "source too long");
        ensure!(self.images.len() <= MAX_IMAGES, "too many images");
        ensure!((1..=MAX_SECONDS).contains(&self.duration), "invalid duration");
        ensure!((1..=1920).contains(&self.width) && (1..=1920).contains(&self.height), "invalid frame size");
        for (w, h) in &self.images {
            ensure!((1..=4096).contains(w) && (1..=4096).contains(h) && w * h <= 4_194_304, "invalid image size");
        }
        Ok(())
    }
}

// 载入代码和绘制一帧的最长时间
const FRAME_TIME: Duration = Duration::from_secs(5);
const MAX_HEADER: usize = 1024 * 1024;
const MAX_ERROR: usize = 2048;

/// 子进程只接收绘制源码、画面尺寸、参考图像素和采样时间
pub struct Worker {
    _child: Child,
    input: ChildStdin,
    output: ChildStdout,
    bytes: usize,
}

impl Worker {
    pub async fn open(source: &str, preview: bool, refs: &[Reference]) -> Result<Self> {
        let settings = Settings::read(source);
        let (width, height) = settings.size(preview);
        let job = Job {
            source: source.to_owned(),
            width,
            height,
            duration: settings.seconds,
            images: refs.iter().map(|image| (image.width, image.height)).collect(),
        };
        job.validate()?;
        let data = serde_json::to_vec(&job)?;
        ensure!(data.len() <= MAX_HEADER, "source too long");
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(WORKER).env_clear().stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true);
        #[cfg(windows)]
        {
            command.creation_flags(0x08000000);
            if let Some(root) = std::env::var_os("SystemRoot") {
                command.env("SystemRoot", root);
            }
        }
        #[cfg(target_os = "linux")]
        if let Some(deps) = std::env::var_os("LD_LIBRARY_PATH") {
            command.env("LD_LIBRARY_PATH", deps);
        }
        let mut child = command.spawn()?;
        let mut worker = Self {
            input: child.stdin.take().context("worker input")?,
            output: child.stdout.take().context("worker output")?,
            bytes: (width * height * 4) as usize,
            _child: child,
        };
        timeout(Duration::from_secs(12), async {
            worker.input.write_u32_le(data.len() as u32).await?;
            worker.input.write_all(&data).await?;
            for image in refs {
                ensure!(image.rgba.len() == (image.width * image.height * 4) as usize, "invalid image");
                worker.input.write_all(&image.rgba).await?;
            }
            worker.status().await
        })
        .await
        .context("timeout")??;
        Ok(worker)
    }

    async fn status(&mut self) -> Result<()> {
        let size = self.output.read_u32_le().await? as usize;
        if size == 0 {
            return Ok(());
        }
        ensure!(size <= MAX_ERROR, "worker status");
        let mut message = vec![0; size];
        self.output.read_exact(&mut message).await?;
        bail!("{}", String::from_utf8_lossy(&message));
    }

    pub async fn frame(&mut self, time: f64) -> Result<Vec<u8>> {
        timeout(FRAME_TIME, async {
            self.input.write_f64_le(time).await?;
            self.status().await?;
            let mut rgba = vec![0; self.bytes];
            self.output.read_exact(&mut rgba).await?;
            Ok(rgba)
        })
        .await
        .context("timeout")?
    }
}

fn run(mut input: impl Read, output: &mut impl Write) -> Result<()> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let size = u32::from_le_bytes(len) as usize;
    ensure!(size <= MAX_HEADER, "invalid request");
    let mut raw = vec![0; size];
    input.read_exact(&mut raw)?;
    let job: Job = serde_json::from_slice(&raw)?;
    job.validate()?;
    let mut images = Vec::new();
    for &(width, height) in &job.images {
        let mut image = tiny_skia::Pixmap::new(width, height).context("image size")?;
        input.read_exact(image.data_mut())?;
        for pixel in image.data_mut().as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            if alpha != 255 {
                for channel in &mut pixel[..3] {
                    *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
        }
        images.push(image);
    }
    let mut program = script::Program::new(&job)?;
    output.write_all(&0u32.to_le_bytes())?;
    output.flush()?;
    let mut time = [0; 8];
    while input.read_exact(&mut time).is_ok() {
        let t = f64::from_le_bytes(time);
        ensure!(t.is_finite(), "invalid time");
        let pixmap = program.paint(&job, &images, t.clamp(0., job.duration as f64))?;
        output.write_all(&0u32.to_le_bytes())?;
        output.write_all(pixmap.data())?;
        output.flush()?;
    }
    Ok(())
}

/// 入口在初始化 GPUI、登录会话和本地工作目录之前调用
pub fn run_worker() {
    let mut output = std::io::stdout().lock();
    if let Err(error) = run(std::io::stdin().lock(), &mut output) {
        let message = error.to_string();
        let bytes = message.as_bytes();
        let n = bytes.len().min(MAX_ERROR);
        let _ = output.write_all(&(n as u32).to_le_bytes());
        let _ = output.write_all(&bytes[..n]);
        let _ = output.flush();
    }
}
