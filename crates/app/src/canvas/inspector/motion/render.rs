//! 每次预览或输出独占一个绘制进程。预览只保留当前播放位置，输出逐帧写入编码器

use super::*;
use crate::canvas::repaint;
use anyhow::{Context as _, Result, ensure};
use futures::SinkExt as _;
use shotpoet_core::api::Client;
use shotpoet_exporter::Toolchain;
use shotpoet_motion::{FPS, Reference, Worker};
use std::process::Stdio;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

pub(super) enum Event {
    Images(Arc<Vec<Reference>>),
    Frame(f64, Vec<u8>),
    Progress(u32),
    Video(Vec<u8>),
    Error(String),
}

type Sender = futures::channel::mpsc::Sender<Event>;

#[derive(Clone, Copy)]
pub(super) struct Clock {
    pub time: f64,
    pub since: Option<Instant>,
}

fn decode(bytes: &[u8]) -> Result<Reference> {
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 * 1024 * 1024);
    let (image, _) = repaint::upright(bytes, limits)?;
    let image = if image.width().max(image.height()) > 2048 { image.thumbnail(2048, 2048) } else { image };
    let buffer = image.into_rgba8();
    Ok(Reference { width: buffer.width(), height: buffer.height(), rgba: buffer.into_raw() })
}

// 读不出的图片不计入，其余按连入顺序编号
async fn load(client: &Client, source: &Source, sender: &mut Sender) -> Result<Arc<Vec<Reference>>> {
    let mut images = Vec::new();
    for picture in &source.images {
        let Ok((data, _)) = client.bytes(&picture.path).await else { continue };
        images.extend(tokio::task::spawn_blocking(move || decode(&data)).await?.ok());
    }
    let images = Arc::new(images);
    sender.send(Event::Images(images.clone())).await?;
    Ok(images)
}

async fn preview(mut worker: Worker, duration: f64, mut clock: watch::Receiver<Clock>, sender: &mut Sender) -> Result<()> {
    loop {
        let state = *clock.borrow_and_update();
        let at = match state.since {
            Some(start) => (state.time + start.elapsed().as_secs_f64()) % duration,
            None => state.time.clamp(0., duration),
        };
        let start = tokio::time::Instant::now();
        let pixels = worker.frame(at).await?;
        if !clock.has_changed()? {
            sender.send(Event::Frame(at, pixels)).await?;
        }
        if state.since.is_some() {
            tokio::time::sleep_until(start + Duration::from_secs_f64(1. / f64::from(FPS))).await;
        } else {
            clock.changed().await?;
        }
    }
}

struct TemporaryFile(std::path::PathBuf);

impl Drop for TemporaryFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn encode(mut worker: Worker, settings: Settings, sender: &mut Sender) -> Result<()> {
    let (w, h) = settings.size(false);
    let frames = settings.seconds * FPS;
    let (tools, encoder) = tokio::task::spawn_blocking(|| -> Result<_> {
        let tools = Toolchain::locate(None)?;
        let encoder = tools.pick_encoder()?;
        Ok((tools, encoder))
    })
    .await??;
    let dir = shotpoet_core::paths::data_dir().join("motion");
    tokio::fs::create_dir_all(&dir).await?;
    let file = TemporaryFile(dir.join(format!("{}.mp4", new_key())));
    let mut command = tokio::process::Command::new(&tools.ffmpeg);
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    command.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        &FPS.to_string(),
        "-i",
        "pipe:0",
        "-an",
        "-c:v",
        encoder,
        "-b:v",
        "10000000",
        "-g",
        &(FPS * 2).to_string(),
        "-vf",
        "scale=in_range=full:out_range=tv:out_color_matrix=bt709,format=yuv420p",
        "-colorspace",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_primaries",
        "bt709",
        "-movflags",
        "+faststart",
    ]);
    match encoder {
        "libx264" => {
            command.args(["-preset", "fast", "-profile:v", "high"]);
        }
        "h264_videotoolbox" => {
            command.args(["-allow_sw", "1", "-profile:v", "high"]);
        }
        _ => {}
    }
    let mut child = command.arg(&file.0).stdin(Stdio::piped()).stdout(Stdio::null()).kill_on_drop(true).spawn()?;
    let mut input = child.stdin.take().context("FFmpeg stdin")?;
    let mut percent = 0;
    for i in 0..frames {
        let pixels = worker.frame(f64::from(i) / f64::from(FPS)).await?;
        tokio::time::timeout(Duration::from_secs(30), input.write_all(&pixels)).await??;
        let next = (i + 1) * 100 / frames;
        if next != percent {
            percent = next;
            sender.send(Event::Progress(percent)).await?;
        }
    }
    drop(input);
    ensure!(tokio::time::timeout(Duration::from_secs(30), child.wait()).await??.success(), "FFmpeg");
    sender.send(Event::Video(tokio::fs::read(&file.0).await?)).await?;
    Ok(())
}

pub(super) async fn run(
    client: Arc<Client>,
    source: Source,
    images: Option<Arc<Vec<Reference>>>,
    clock: Option<watch::Receiver<Clock>>,
    mut sender: Sender,
) {
    let result = async {
        let images = match images {
            Some(images) => images,
            None => load(&client, &source, &mut sender).await?,
        };
        let settings = Settings::read(&source.code);
        let worker = Worker::open(&source.code, clock.is_some(), &images).await?;
        match clock {
            Some(receiver) => preview(worker, f64::from(settings.seconds), receiver, &mut sender).await,
            None => encode(worker, settings, &mut sender).await,
        }
    }
    .await;
    if let Err(error) = result {
        let _ = sender.send(Event::Error(error.to_string())).await;
    }
}
