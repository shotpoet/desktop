//! 视频动作先在副本中预览，确认后在当前场景中一次写入姿态、各步与机位时长

use super::*;
use crate::canvas::media::Original;
use input::Clip;
use std::sync::atomic::{AtomicUsize, Ordering};
use tracker::Region;

mod detector;
mod input;
mod picker;
mod rig;
mod tracker;

const CANCELLED: usize = usize::MAX;

struct Job {
    progress: Arc<AtomicUsize>,
    abort: tokio::task::AbortHandle,
    _wait: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.progress.store(CANCELLED, Ordering::Relaxed);
        self.abort.abort();
    }
}

enum ResultFrame {
    Video(Clip),
    Motion(rig::Motion),
}

struct Preview {
    scene: Arc<Value>,
    frame: Option<Arc<RenderImage>>,
    progress: f32,
    playing: Option<Task<()>>,
}

pub(super) struct Capture {
    item: Value,
    camera: Value,
    source: Option<(String, String)>,
    clip: Option<Arc<Clip>>,
    region: Option<Region>,
    bounds: ui::popup::BoundsCell,
    start: Option<XY>,
    follow: bool,
    job: Option<Job>,
    error: Option<String>,
    preview: Option<Preview>,
}

impl Capture {
    fn new(item: &Value, camera: &Value) -> Self {
        Self {
            item: item.clone(),
            camera: camera.clone(),
            source: None,
            clip: None,
            region: None,
            bounds: Default::default(),
            start: None,
            follow: true,
            job: None,
            error: None,
            preview: None,
        }
    }

    fn target(&self, studio: &Studio) -> Option<usize> {
        let camera = active(&studio.scene);
        let i = array(&studio.scene["items"]).iter().position(|v| v["id"] == self.item["id"])?;
        let item = &studio.scene["items"][i];
        (studio.issue.is_none()
            && studio.finish.is_none()
            && !studio.forking
            && merge::same_fields(camera, &self.camera, &["id", "seconds", "fov"])
            && merge::same_fields(item, &self.item, &["kind", "pose", "steps", "position", "rotation"]))
        .then_some(i)
    }

    fn show(&mut self, motion: rig::Motion, scene: &Value, target: usize) {
        let mut next = scene.clone();
        let camera = camera_index(scene);
        next["cameras"][camera]["seconds"] = json!(motion.seconds);
        let item = &mut next["items"][target];
        let start = vector(&item["position"]);
        let rotation = render::rotation(vector(&item["rotation"]));
        let mut steps = vec![];
        for (i, key) in motion.keys.into_iter().enumerate() {
            if i == 0 {
                item["pose"] = json!(key.pose);
            } else {
                let shift = render::transform(rotation, key.shift);
                let at = render::add(start, shift).map(|v| ((v * 100.).round() / 100.).clamp(-1000., 1000.));
                steps.push(json!({"position":at,"rotation":item["rotation"],"pose":key.pose}));
            }
        }
        item["steps"] = Value::Array(steps);
        self.preview = Some(Preview { scene: Arc::new(next), frame: None, progress: 0., playing: None });
    }
}

impl Canvas {
    pub(super) fn open_pose(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        let Some(i) = d.item else { return };
        if self.read_only || d.finish.is_some() || d.issue.is_some() || d.forking || d.scene["items"][i]["kind"] != "figure" {
            return;
        }
        d.playing = None;
        d.capture = Some(Capture::new(&d.scene["items"][i], active(&d.scene)));
        cx.notify();
    }

    fn capture_mut(&mut self) -> Option<&mut Capture> {
        self.director.as_mut()?.capture.as_mut()
    }

    fn valid_capture(&self) -> Option<usize> {
        let d = self.director.as_ref()?;
        let capture = d.capture.as_ref()?;
        if self.read_only || self.node(&d.id).is_none() {
            return None;
        }
        if let Some((id, output_id)) = &capture.source {
            let node = self.node(id)?;
            if output(node)["id"] != *output_id || output(node)["status"] != "succeeded" || !output(node)["deletedAt"].is_null() {
                return None;
            }
        }
        capture.target(d)
    }

    fn load_clip(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.valid_capture().is_none() {
            return;
        }
        let Some(node) = self.node(id) else { return };
        let Some(video) = Original::video(node) else { return };
        let source = (id.to_owned(), output(node)["id"].as_str().unwrap_or_default().to_owned());
        let Some(capture) = self.capture_mut().filter(|c| c.job.is_none()) else { return };
        capture.source = Some(source);
        let client = self.client(cx);
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        self.pose_job(move |_| async move { Clip::open(video, client, workspace).await.map(ResultFrame::Video) }, cx);
    }

    fn start_pose(&mut self, cx: &mut Context<Self>) {
        if self.valid_capture().is_none() {
            return;
        }
        let Some(capture) = self.capture_mut().filter(|c| c.job.is_none()) else { return };
        let Some(clip) = capture.clip.clone() else { return };
        capture.start = None;
        let (region, follow, fov) = (capture.region, capture.follow, num(&capture.camera["fov"]));
        let client = self.client(cx);
        self.pose_job(
            move |progress| async move { clip.recognize(client, region, fov, follow, progress).await.map(ResultFrame::Motion) },
            cx,
        );
    }

    fn pose_job<F>(&mut self, start: impl FnOnce(Arc<AtomicUsize>) -> F, cx: &mut Context<Self>)
    where
        F: Future<Output = Result<ResultFrame, Error>> + Send + 'static,
    {
        let Some(capture) = self.capture_mut() else { return };
        capture.error = None;
        let progress = Arc::new(AtomicUsize::new(0));
        let mut handle = shotpoet_core::spawn(start(progress.clone()));
        let abort = handle.abort_handle();
        let wait = cx.spawn(async move |this, cx| {
            let result = loop {
                let tick = cx.background_executor().timer(Duration::from_millis(120));
                match futures::future::select(&mut handle, tick).await {
                    futures::future::Either::Left((result, _)) => break result,
                    futures::future::Either::Right(_) => {
                        if this.update(cx, |_, cx| cx.notify()).is_err() {
                            return;
                        }
                    }
                }
            };
            let _ = this.update(cx, |this, cx| {
                let valid = this.valid_capture();
                let Some(d) = &mut this.director else { return };
                let Some(capture) = &mut d.capture else { return };
                capture.job = None;
                cx.notify();
                let Some(target) = valid else { return };
                match result {
                    Ok(Ok(ResultFrame::Video(clip))) => capture.clip = Some(Arc::new(clip)),
                    Ok(Ok(ResultFrame::Motion(motion))) => {
                        capture.show(motion, &d.scene, target);
                        this.toggle_pose_preview(cx);
                    }
                    Ok(Err(Error::Unauthorized)) => {
                        d.capture = None;
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    err => {
                        if capture.clip.is_none() {
                            capture.source = None;
                        }
                        capture.error = Some(match err {
                            Ok(Err(Error::Server(message))) => message,
                            _ => t("canvasPose.failed"),
                        });
                    }
                }
            });
        });
        capture.job = Some(Job { progress, abort, _wait: wait });
        cx.notify();
    }

    fn toggle_pose_preview(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.capture_mut().and_then(|c| c.preview.as_mut()) else { return };
        if view.playing.take().is_some() {
            cx.notify();
            return;
        }
        let scene = view.scene.clone();
        let duration = num(&active(&scene)["seconds"]).max(1.);
        let from = if view.progress >= 1. { 0. } else { view.progress };
        view.playing = Some(cx.spawn(async move |this, cx| {
            let start = Instant::now();
            loop {
                let t = (from + start.elapsed().as_secs_f32() / duration).min(1.);
                let source = scene.clone();
                let image = cx
                    .background_executor()
                    .spawn(async move {
                        let key = motion::camera_at(active(&source), t);
                        let mut world = render::World::new(&source, Frame::At(t));
                        preview(&mut world, &source, &key, aspect(&source), 520., false)
                    })
                    .await;
                let more = this
                    .update(cx, |this, cx| {
                        let Some(view) = this.capture_mut().and_then(|c| c.preview.as_mut()) else { return false };
                        view.frame = Some(image);
                        view.progress = t;
                        cx.notify();
                        if t >= 1. {
                            view.playing = None;
                        }
                        t < 1.
                    })
                    .unwrap_or(false);
                if !more {
                    break;
                }
                cx.background_executor().timer(Duration::from_millis(32)).await;
            }
        }));
        cx.notify();
    }

    fn apply_pose(&mut self, cx: &mut Context<Self>) {
        self.director_sync(cx);
        let Some(i) = self.valid_capture() else {
            cx.notify();
            return;
        };
        let Some(capture) = self.director.as_mut().and_then(|d| d.capture.take()) else { return };
        let Some(view) = capture.preview else { return };
        let Some(item) = array(&view.scene["items"]).iter().find(|v| v["id"] == capture.item["id"]) else { return };
        self.edit_scene(cx, |d| {
            d.select_item(i);
            d.select_step(0);
            d.scene["items"][i]["pose"] = item["pose"].clone();
            d.scene["items"][i]["steps"] = item["steps"].clone();
            d.camera()["seconds"] = active(&view.scene)["seconds"].clone();
        });
    }
}
