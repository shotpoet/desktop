//! 本机视频解码和姿态识别，模型与原片独立加载

use super::*;
use crate::canvas::media::{Original, VideoFile};
use crate::stages::storyboard::player::render_image;
use sha2::{Digest, Sha256};
use shotpoet_core::api::Client;
use shotpoet_player::{Decoder, DecoderOptions, Source};

struct Model {
    asset: &'static str,
    sha256: &'static str,
    size: usize,
}

const LANDMARKS: Model = Model {
    asset: "pose_landmark_full.tflite",
    sha256: "e9a5c5cb17f736fafd4c2ec1da3b3d331d6edbe8a0d32395855aeb2cdfd64b9f",
    size: 6_440_512,
};
const DETECTOR: Model = Model {
    asset: "pose_solution_packed_assets.data",
    sha256: "a63c614bef30d35947f13be361820b1e4e3bec9cfeebf4d11216a18373108e85",
    size: 2_962_288,
};
const RATE: f64 = 8.;
const EDGE: u32 = 960;

async fn model(client: &Client, model: &Model) -> anyhow::Result<Vec<u8>> {
    let valid = |data: &[u8]| data.len() == model.size && format!("{:x}", Sha256::digest(data)) == model.sha256;
    let dir = shotpoet_core::paths::data_dir().join("models");
    let path = dir.join(format!("pose-{}.tflite", model.sha256));
    if tokio::fs::metadata(&path).await.is_ok_and(|entry| entry.len() == model.size as u64)
        && let Ok(bytes) = tokio::fs::read(&path).await
        && valid(&bytes)
    {
        return Ok(bytes);
    }
    let url = client.site().join(&format!("/assets/pose-0.5.1675469404/{}", model.asset))?;
    let mut response = reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .get(url)
        .send()
        .await?;
    anyhow::ensure!(response.status() == reqwest::StatusCode::OK);
    let mut bytes = Vec::with_capacity(model.size);
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(bytes.len() + chunk.len() <= model.size);
        bytes.extend_from_slice(&chunk);
    }
    anyhow::ensure!(valid(&bytes));
    let saved = tokio::task::spawn_blocking(move || {
        if std::fs::create_dir_all(&dir).is_ok() {
            let temp = dir.join(format!(".pose-{}.part", new_key()));
            if std::fs::write(&temp, &bytes).and_then(|_| std::fs::rename(&temp, path)).is_err() {
                let _ = std::fs::remove_file(&temp);
            }
        }
        bytes
    })
    .await?;
    Ok(saved)
}

pub(super) struct Clip {
    decoder: Decoder,
    _file: VideoFile,
    pub image: Arc<RenderImage>,
    pub aspect: f32,
    pub seconds: f64,
}

fn video_error() -> Error {
    Error::Server(t("detail.frameUnreadable"))
}

impl Clip {
    pub(super) async fn open(
        video: Original,
        client: Arc<Client>,
        workspace: Option<Arc<shotpoet_local::Workspace>>,
    ) -> Result<Self, Error> {
        let file = video.local_video(&client, workspace).await?;
        tokio::task::spawn_blocking(move || {
            let options = DecoderOptions { cache_frames: 2, cache_bytes: 8 << 20 };
            let decoder = Decoder::open_with(Source::path(file.path.clone()), options).map_err(|_| video_error())?;
            let info = decoder.info();
            if !info.has_video || info.is_image || !info.duration.is_finite() || info.duration <= 0. {
                return Err(video_error());
            }
            let seconds = info.duration.min(15.);
            let first = decoder.frame_at(0., EDGE).map_err(|_| video_error())?;
            let aspect = first.width as f32 / first.height as f32;
            Ok(Self { decoder, _file: file, image: render_image(&first), aspect, seconds })
        })
        .await
        .map_err(|_| video_error())?
    }

    pub(super) async fn recognize(
        self: Arc<Self>,
        client: Arc<Client>,
        region: Option<Region>,
        fov: f32,
        follow: bool,
        progress: Arc<AtomicUsize>,
    ) -> Result<rig::Motion, Error> {
        let bytes = model(&client, &LANDMARKS).await.map_err(|_| Error::Server(t("canvasPose.modelFailed")))?;
        let manual = || Error::Server(t("canvasPose.findFailed"));
        let detection = if region.is_none() { Some(model(&client, &DETECTOR).await.map_err(|_| manual())?) } else { None };
        let fail = || Error::Server(t("canvasPose.failed"));
        tokio::task::spawn_blocking(move || {
            let count = (self.seconds * RATE).round().clamp(1., motion::MAX_STEPS as f64) as usize;
            let mut frames = Vec::with_capacity(count + 1);
            let detector = detection.as_deref().map(detector::Detector::new).transpose().map_err(|_| manual())?;
            let mut tracker = tracker::Tracker::new(&bytes, region, detector, self.seconds as f32 / count as f32).map_err(|_| fail())?;
            let mut missing = 0;
            for i in 0..=count {
                if progress.load(Ordering::Relaxed) == CANCELLED {
                    return Err(fail());
                }
                let time = (self.seconds * i as f64 / count as f64).min((self.decoder.info().duration - 0.001).max(0.));
                let frame = self.decoder.frame_at(time, EDGE).map_err(|_| video_error())?;
                let body = tracker.read(frame.width, frame.height, frame.rgba()).map_err(|_| fail())?;
                if body.is_none() {
                    missing += 1;
                    if missing * 2 > count + 1 {
                        return Err(Error::Server(t("canvasPose.none")));
                    }
                }
                frames.push(body);
                progress.fetch_max((i + 1) * 100 / (count + 1), Ordering::Relaxed);
            }
            rig::motion(&frames, self.seconds as f32, fov, self.aspect, follow).ok_or_else(|| Error::Server(t("canvasPose.none")))
        })
        .await
        .map_err(|_| fail())?
    }
}
