//! 文本节点的代码成片。代码与普通文本共用保存队列、版本和冲突处理

use super::*;
use crate::canvas::{
    edit::input,
    layout::{key, media, output},
};
use futures::StreamExt as _;
use render::{Clock, Event};
use shotpoet_core::api::{canvas::new_key, library::UploadFile};
use shotpoet_motion::{MAX_IMAGES, Settings};
use std::{sync::Arc, time::Instant};
use tokio::sync::watch;

mod controls;
mod render;

#[derive(Clone, Eq, PartialEq)]
struct Source {
    node: String,
    version: String,
    code: String,
    images: Vec<String>,
}

impl Source {
    fn written(&self) -> bool {
        self.code.contains("function draw(")
    }
}

struct Job {
    worker: tokio::task::JoinHandle<()>,
    _updates: Task<()>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

pub(super) struct Studio {
    source: Source,
    request: Entity<TextareaState>,
    settings: Settings,
    job: Option<Job>,
    clock: Option<watch::Sender<Clock>>,
    frame: Option<Arc<RenderImage>>,
    time: f64,
    bounds: BoundsCell,
    drag: bool,
    progress: Option<u32>,
    uploading: bool,
    writing: bool,
    error: Option<String>,
}

impl Studio {
    fn playing(&self) -> bool {
        self.clock.as_ref().is_some_and(|clock| clock.borrow().since.is_some())
    }

    fn seek(&mut self, time: f64, play: bool) {
        self.time = time.clamp(0., f64::from(self.settings.seconds));
        if let Some(clock) = &self.clock {
            clock.send_replace(Clock { time: self.time, since: play.then(Instant::now) });
        }
    }

    fn stop(&mut self, cx: &mut App) {
        self.clock = None;
        self.job = None;
        self.drag = false;
        self.progress = None;
        self.uploading = false;
        self.time = 0.;
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
    }

    fn can_write(&self, cx: &App) -> bool {
        let request = self.request.read(cx).value();
        let text = if request.trim().is_empty() && !self.source.written() { self.source.code.trim() } else { request.trim() };
        !text.is_empty() && text.chars().count() <= 2000
    }
}

fn sample() -> String {
    let title = json!(t("canvasMotion.sample")).to_string();
    include_str!("motion/sample.txt").replace("__TITLE__", &title)
}

impl Canvas {
    pub(in crate::canvas) fn new_motion(&mut self, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() || self.inspector.motion_new.is_some() {
            return;
        }
        let inputs: Vec<_> = self
            .sources
            .iter()
            .filter_map(|id| self.node(id))
            .filter(|n| media(n) == "image" && output(n)["image"].is_string() && output(n)["deletedAt"].is_null())
            .take(MAX_IMAGES)
            .map(input)
            .collect();
        let id = new_key();
        self.inspector.motion_new = Some(id.clone());
        self.place(json!({"key":id,"kind":"text","text":sample(),"inputs":inputs}), cx);
    }

    fn motion_source(&self) -> Option<Source> {
        let edit = self.inspector.active.as_ref().filter(|edit| edit.kind == "text")?;
        let node = self.node(&edit.key).filter(|node| edit.matches(node))?;
        let images = array(&node["inputs"])
            .iter()
            .filter_map(|link| {
                let parent = self.node(string(&link["node"]))?;
                let out = if parent["kind"] == "generation" {
                    &parent["generation"]["outputs"][link["index"].as_u64().unwrap_or_default() as usize]
                } else {
                    output(parent)
                };
                if media(parent) != "image" || out["video"].is_string() || !out["deletedAt"].is_null() {
                    return None;
                }
                [&out["file"], &out["image"]]
                    .into_iter()
                    .filter_map(Value::as_str)
                    .find(|path| path.starts_with("/api/"))
                    .map(str::to_owned)
            })
            .take(MAX_IMAGES)
            .collect();
        Some(Source { node: edit.key.clone(), version: version_key(node).to_owned(), code: string(&edit.value["text"]).to_owned(), images })
    }

    pub(in crate::canvas) fn open_motion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let [id] = self.selected.as_slice() else { return };
        let Some(node) = self.node(id).filter(|node| node["kind"] == "text").cloned() else { return };
        self.flush_inspector(cx);
        self.bind_editor(&node, window, cx);
        let Some(source) = self.motion_source() else { return };
        self.pause_cut(cx);
        self.panel = None;
        self.inspector.menu = None;
        self.inspector.focus_new = None;
        self.focus.focus(window, cx);
        let request = self
            .inspector
            .motion_requests
            .entry(key(&node).to_owned())
            .or_insert_with(|| {
                let input = cx.new(|cx| TextareaState::new(window, cx));
                cx.subscribe(&input, |_, _, event: &InputEvent, cx| {
                    if matches!(event, InputEvent::Change) {
                        cx.notify();
                    }
                })
                .detach();
                input
            })
            .clone();
        self.inspector.motion = Some(Studio {
            settings: Settings::read(&source.code),
            source,
            request,
            job: None,
            clock: None,
            frame: None,
            time: 0.,
            bounds: BoundsCell::default(),
            drag: false,
            progress: None,
            uploading: false,
            writing: false,
            error: None,
        });
        cx.notify();
    }

    pub(in crate::canvas) fn unsubmitted_motion(&self, cx: &App) -> bool {
        self.inspector.motion_requests.values().any(|r| !r.read(cx).value().trim().is_empty())
    }

    fn end_motion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.motion.as_ref().is_some_and(|s| s.uploading || s.progress.is_some()) {
            return;
        }
        self.flush_inspector(cx);
        if let Some(mut studio) = self.inspector.motion.take() {
            studio.stop(cx);
        }
        self.inspector.motion_requests.retain(|_, input| !input.read(cx).value().trim().is_empty());
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn edit_settings(&mut self, ratio: Option<&'static str>, step: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(studio) = &mut self.inspector.motion else { return };
        if self.read_only || studio.progress.is_some() || studio.writing {
            return;
        }
        if let Some(ratio) = ratio {
            studio.settings.ratio = ratio;
        }
        studio.settings.seconds = studio.settings.seconds.saturating_add_signed(step).clamp(1, shotpoet_motion::MAX_SECONDS);
        if studio.source.written()
            && let Some(edit) = &mut self.inspector.active
        {
            let source = studio.settings.write(&studio.source.code);
            edit.value["text"] = json!(source);
            edit.editor.update(cx, |s, cx| s.set_value(source, window, cx));
            self.schedule_save(cx);
        }
        cx.notify();
    }

    fn write_motion(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.busy || self.failed || self.loading {
            return;
        }
        let Some(s) = self.inspector.motion.as_mut().filter(|s| s.can_write(cx) && s.progress.is_none()) else { return };
        let body = json!({"request":s.request.read(cx).value().trim(),"ratio":s.settings.ratio,
            "seconds":s.settings.seconds,"images":s.source.images.len()});
        s.stop(cx);
        s.error = None;
        s.writing = true;
        self.save_and_send(Method::POST, "motion", body, cx);
    }

    pub(in crate::canvas) fn motion_written(&mut self, path: &str, body: &Value, cx: &mut Context<Self>) {
        let Some(id) = path.strip_prefix("/api/canvas/nodes/").and_then(|s| s.strip_suffix("/motion")) else { return };
        if self.inspector.motion_requests.get(id).is_some_and(|r| r.read(cx).value().trim() == body["request"]) {
            self.inspector.motion_requests.remove(id);
        }
    }

    fn motion_current(&self) -> bool {
        !self.failed
            && self.inspector.active.as_ref().is_some_and(|edit| {
                !edit.dirty()
                    && edit.save_error.is_none()
                    && edit.saving == 0
                    && self.node(&edit.key).is_some_and(|n| edit.matches(n) && n["text"] == edit.value["text"] && !self.locked(n))
            })
    }

    fn motion_saved(&self) -> bool {
        !self.busy && !self.loading && !self.refresh_pending && self.motion_current()
    }

    fn start_motion(&mut self, preview: bool, cx: &mut Context<Self>) {
        if !preview && !(self.owner() && self.motion_saved()) {
            return;
        }
        let Some(source) = self.motion_source().filter(Source::written) else { return };
        let client = self.client(cx);
        let Some(studio) = self.inspector.motion.as_mut().filter(|s| s.source == source && s.progress.is_none()) else { return };
        studio.stop(cx);
        studio.error = None;
        let clock = if preview {
            let (tx, rx) = watch::channel(Clock { time: 0., since: None });
            studio.clock = Some(tx);
            Some(rx)
        } else {
            studio.progress = Some(0);
            None
        };
        let (sender, mut events) = futures::channel::mpsc::channel(1);
        let worker = shotpoet_core::spawn(render::run(client, source.clone(), clock, sender));
        let updates = cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if !this.update(cx, |this, cx| this.motion_event(&source, event, cx)).unwrap_or_default() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| this.motion_event(&source, Event::Error(t("canvasMotion.renderFailed")), cx));
        });
        studio.job = Some(Job { worker, _updates: updates });
        cx.notify();
    }

    fn motion_event(&mut self, source: &Source, event: Event, cx: &mut Context<Self>) -> bool {
        let Some(studio) = self.inspector.motion.as_mut().filter(|s| &s.source == source && s.job.is_some()) else { return false };
        cx.notify();
        match event {
            Event::Frame(at, mut bytes) => {
                let (w, h) = studio.settings.size(true);
                for px in bytes.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                let Some(frame) = image::RgbaImage::from_raw(w, h, bytes) else { return false };
                let frame = Arc::new(RenderImage::new(vec![image::Frame::new(frame)]));
                studio.time = at;
                if let Some(old) = studio.frame.replace(frame) {
                    cx.drop_image(old, None);
                } else {
                    studio.seek(at, true);
                }
            }
            Event::Progress(value) => studio.progress = Some(value),
            Event::Video(data) => {
                if !self.owner() || !self.motion_current() || self.motion_source().as_ref() != Some(source) {
                    self.cancel_motion(true, cx);
                } else {
                    self.upload_motion(source.clone(), data, cx);
                }
                return false;
            }
            Event::Error(detail) => {
                studio.stop(cx);
                studio.error = Some(if detail.contains("timeout") || detail.contains("interrupted") {
                    t("canvasMotion.timeout")
                } else {
                    detail.chars().take(320).collect()
                });
                return false;
            }
        }
        true
    }

    fn cancel_motion(&mut self, changed: bool, cx: &mut Context<Self>) {
        if let Some(studio) = &mut self.inspector.motion {
            studio.stop(cx);
            studio.error = changed.then(|| t("canvasMotion.changed"));
            cx.notify();
        }
    }

    fn upload_motion(&mut self, source: Source, data: Vec<u8>, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector.motion else { return };
        s.uploading = true;
        s.job = None;
        let request = s.request.entity_id();
        let name = self
            .node(&source.node)
            .and_then(|node| node["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| t("canvasMotion.title"));
        let client = self.client(cx);
        let board = self.board.clone();
        let id = self.client_key.clone();
        let at = self.at;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let file = UploadFile::bytes(format!("{name}.mp4"), data);
                let upload = client.upload(&file).await?;
                // 上传期间的团队改动可能早于本机收到实时消息
                let latest = client.canvas_delta(&id, &board, at).await;
                Ok((upload, latest))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.denied || !this.owner() {
                    return;
                }
                cx.notify();
                let active =
                    this.inspector.motion.as_ref().is_some_and(|s| s.request.entity_id() == request && s.uploading && s.source == source);
                let (upload, latest) = match result {
                    Ok(Ok(result)) => result,
                    failure => {
                        let message = match failure {
                            Ok(Err(shotpoet_core::api::Error::Unauthorized)) => {
                                this.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
                                return;
                            }
                            Ok(Err(e)) => crate::i18n::translate_server(&e.to_string()),
                            _ => t("canvasMotion.renderFailed"),
                        };
                        if active && let Some(s) = &mut this.inspector.motion {
                            s.stop(cx);
                            s.error = Some(message);
                        } else {
                            toast::error(cx, message);
                        }
                        return;
                    }
                };
                this.save_uploaded(&upload, cx);
                let checked = match latest {
                    Ok(delta) if !this.busy && delta.content.at >= this.at => this.apply_delta(delta, cx),
                    Err(shotpoet_core::api::Error::Unauthorized) => {
                        this.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
                        return;
                    }
                    _ => false,
                };
                if !active || !checked || !this.owner() || !this.motion_current() || this.motion_source().as_ref() != Some(&source) {
                    if active {
                        this.cancel_motion(true, cx);
                    }
                    this.refresh(cx);
                    toast::error(cx, t("canvasMotion.moved"));
                    return;
                }
                this.inspector.motion = None;
                this.anchor = None;
                this.place(
                    json!({"kind":"asset","asset":upload.output.id,
                    "inputs":[{"node":source.node,"index":0,"role":"prompt"}]}),
                    cx,
                );
            });
        })
        .detach();
    }
}
