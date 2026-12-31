//! 文本节点的代码成片。代码与普通文本共用保存队列、版本和冲突处理

use super::*;
use crate::canvas::{
    Snapshot,
    edit::input,
    layout::{key, media, output, output_ready},
    media::Op,
};
use futures::StreamExt as _;
use render::{Clock, Event};
use shotpoet_core::api::{canvas::new_key, library::UploadFile};
use shotpoet_motion::{MAX_IMAGES, Reference, Settings};
use std::{sync::Arc, time::Instant};
use tokio::sync::watch;

mod controls;
mod render;

#[derive(Clone, Eq, PartialEq)]
struct Picture {
    node: String,
    version: String,
    index: usize,
    id: String,
    path: String,
}

#[derive(Clone, Eq, PartialEq)]
pub(in crate::canvas) struct Source {
    pub(in crate::canvas) node: String,
    version: String,
    code: String,
    images: Vec<Picture>,
}

fn written(code: &str) -> bool {
    code.contains("function draw(")
}

impl Edit {
    // 面板中的内容不再是成片代码时只留在编辑区，节点保留上一次可用的代码
    pub(super) fn broken(&self) -> bool {
        self.motion && written(string(&self.base["text"])) && !written(string(&self.value["text"]))
    }

    pub(super) fn withheld(&self) -> Option<String> {
        if self.broken() { Some(t("canvasMotion.invalid")) } else { self.too_long().then(|| t("canvasText.tooLong")) }
    }
}

impl Source {
    fn written(&self) -> bool {
        written(&self.code)
    }

    pub(in crate::canvas) fn current(&self, canvas: &Canvas) -> bool {
        canvas.inspector.motion.as_ref().is_some_and(|s| s.uploading && s.source == *self)
            && canvas.motion_current()
            && canvas.motion_source().as_ref() == Some(self)
    }

    pub(in crate::canvas) fn matches(&self, node: &Value, snapshot: &Snapshot) -> bool {
        node["kind"] == "text"
            && version_key(node) == self.version
            && node["text"] == self.code
            && pictures(node, |id| snapshot.content.nodes.iter().find(|n| key(n) == id)) == self.images
    }
}

fn pictures<'a>(node: &Value, find: impl Fn(&str) -> Option<&'a Value>) -> Vec<Picture> {
    array(&node["inputs"])
        .iter()
        .filter_map(|link| {
            let parent = find(string(&link["node"]))?;
            let index = link["index"].as_u64().unwrap_or_default() as usize;
            let out = if parent["kind"] == "generation" { &parent["generation"]["outputs"][index] } else { output(parent) };
            if media(parent) != "image" || out["video"].is_string() || !output_ready(out) {
                return None;
            }
            let path = [&out["file"], &out["image"]].into_iter().filter_map(Value::as_str).find(|path| path.starts_with("/api/"))?;
            Some(Picture {
                node: key(parent).to_owned(),
                version: version_key(parent).to_owned(),
                index,
                id: string(&out["id"]).to_owned(),
                path: path.to_owned(),
            })
        })
        .take(MAX_IMAGES)
        .collect()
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

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Time,
    Seconds,
}

pub(super) struct Studio {
    source: Source,
    request: Entity<TextareaState>,
    settings: Settings,
    // 读出的参考图，重新载入与输出共用，连入的图片变化后重读
    images: Option<Arc<Vec<Reference>>>,
    job: Option<Job>,
    clock: Option<watch::Sender<Clock>>,
    frame: Option<Arc<RenderImage>>,
    // 当前代码已画出第一帧
    ready: bool,
    playing: bool,
    time: f64,
    bounds: BoundsCell,
    drag: Option<Drag>,
    slider: BoundsCell,
    slider_focus: FocusHandle,
    progress: Option<u32>,
    uploading: bool,
    writing: bool,
    error: Option<String>,
}

impl Studio {
    fn seek(&mut self, time: f64, play: bool) {
        self.time = time.clamp(0., f64::from(self.settings.seconds));
        self.playing = play;
        if self.ready
            && let Some(clock) = &self.clock
        {
            clock.send_replace(Clock { time: self.time, since: play.then(Instant::now) });
        }
    }

    // 保留最后一帧、播放位置与播放状态，重新载入后接着播放
    fn halt(&mut self) {
        self.clock = None;
        self.job = None;
        self.ready = false;
        self.drag = self.drag.filter(|drag| *drag == Drag::Seconds);
        self.progress = None;
        self.uploading = false;
    }

    fn clear(&mut self, cx: &mut App) {
        self.halt();
        if let Some(frame) = self.frame.take() {
            cx.drop_image(frame, None);
        }
    }

    fn images(&self) -> usize {
        self.images.as_ref().map_or(self.source.images.len(), |images| images.len())
    }

    fn can_write(&self, edit: &Edit, cx: &App) -> bool {
        let request = self.request.read(cx).value();
        let text = if request.trim().is_empty() && !self.source.written() { string(&edit.value["text"]).trim() } else { request.trim() };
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
            .filter(|n| media(n) == "image" && output(n)["image"].is_string() && output_ready(output(n)))
            .take(MAX_IMAGES)
            .map(input)
            .collect();
        let id = new_key();
        self.inspector.motion_new = Some(id.clone());
        self.place(json!({"key":id,"kind":"text","text":sample(),"inputs":inputs}), cx);
    }

    // 预览和输出使用节点中已保存的代码
    fn motion_source(&self) -> Option<Source> {
        let edit = self.inspector.active.as_ref().filter(|edit| edit.kind == "text")?;
        let node = self.node(&edit.key).filter(|node| edit.matches(node))?;
        let images = pictures(node, |id| self.node(id));
        Some(Source { node: edit.key.clone(), version: version_key(node).to_owned(), code: string(&edit.base["text"]).to_owned(), images })
    }

    pub(in crate::canvas) fn open_motion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.denied {
            return;
        }
        let [id] = self.selected.as_slice() else { return };
        let Some(node) = self.node(id).filter(|node| node["kind"] == "text" && !self.working(id)).cloned() else { return };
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
            images: None,
            source,
            request,
            job: None,
            clock: None,
            frame: None,
            ready: false,
            playing: true,
            time: 0.,
            bounds: BoundsCell::default(),
            drag: None,
            slider: BoundsCell::default(),
            slider_focus: cx.focus_handle().tab_stop(true),
            progress: None,
            uploading: false,
            writing: false,
            error: None,
        });
        cx.notify();
    }

    pub(in crate::canvas) fn unsubmitted_motion(&self, cx: &App) -> bool {
        self.inspector.motion_requests.iter().any(|(id, r)| !self.working(id) && !r.read(cx).value().trim().is_empty())
    }

    pub(in crate::canvas) fn collect_motion_requests(&self, notes: &mut crate::canvas::guest::Notes, cx: &App) {
        for request in self.inspector.motion_requests.values() {
            notes.add("canvasMotion.change", &request.read(cx).value());
        }
    }

    fn end_motion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.inspector.motion.as_ref().is_some_and(|s| s.uploading || s.progress.is_some()) {
            return;
        }
        self.flush_inspector(cx);
        if self.inspector.active.as_ref().is_some_and(Edit::broken) {
            let canvas = cx.weak_entity();
            let on_ok: crate::ui::WindowCallback = std::rc::Rc::new(move |window, cx| {
                let canvas = canvas.clone();
                window.defer(cx, move |window, cx| {
                    let _ = canvas.update(cx, |this, cx| {
                        if let Some(edit) = this.inspector.active.as_mut().filter(|edit| edit.broken()) {
                            edit.value["text"] = edit.base["text"].clone();
                            edit.editor.update(cx, |s, cx| s.set_value(display_prompt(&edit.value), window, cx));
                        }
                        this.close_motion(window, cx);
                    });
                });
            });
            let discard = t("canvas.composer.discard");
            return self.show_close_prompt(discard.clone(), t("canvasMotion.invalid"), discard, on_ok, cx);
        }
        self.close_motion(window, cx);
    }

    fn drop_studio(&mut self, cx: &mut Context<Self>) {
        if let Some(mut studio) = self.inspector.motion.take() {
            studio.clear(cx);
        }
        if let Some(edit) = &mut self.inspector.active {
            edit.motion = edit.broken();
        }
    }

    fn close_motion(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.drop_studio(cx);
        self.inspector.motion_requests.retain(|_, input| !input.read(cx).value().trim().is_empty());
        self.focus.focus(window, cx);
        cx.notify();
    }

    // 画面比例与时长写在代码首行。编辑区的内容暂缓保存时，只改写节点中已保存的代码，编辑区保留原有内容
    fn edit_settings(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        let Some(studio) = &mut self.inspector.motion else { return };
        if self.read_only || studio.progress.is_some() || studio.writing {
            return;
        }
        studio.settings = settings.clone();
        cx.notify();
        if !studio.source.written() || Settings::read(&studio.source.code) == settings {
            return;
        }
        let Some(edit) = &mut self.inspector.active else { return };
        edit.capture_text(cx);
        let held = edit.broken().then(|| settings.write(string(&edit.value["text"])));
        let field = if held.is_some() { &edit.base["text"] } else { &edit.value["text"] };
        let mut show = |edit: &mut Edit, text: String, cx: &mut Context<Self>| {
            edit.value["text"] = json!(text);
            edit.editor.update(cx, |s, cx| s.set_value(text, window, cx));
        };
        let text = settings.write(string(field));
        show(edit, text, cx);
        self.flush_inspector(cx);
        if let Some(text) = held
            && let Some(edit) = &mut self.inspector.active
        {
            show(edit, text, cx);
        }
    }

    fn write_motion(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.busy || self.failed || self.loading {
            return;
        }
        let Some(edit) = &self.inspector.active else { return };
        let Some(s) = self.inspector.motion.as_mut().filter(|s| s.can_write(edit, cx) && s.progress.is_none()) else { return };
        let body = json!({"request":s.request.read(cx).value().trim(),"ratio":s.settings.ratio,
            "seconds":s.settings.seconds,"images":s.images()});
        s.writing = true;
        self.save_and_send(Method::POST, "motion", body, cx);
    }

    pub(in crate::canvas) fn motion_written(&mut self, id: &str, body: &Value, cx: &mut Context<Self>) {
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
                    && !self.working(&edit.key)
                    && self.node(&edit.key).is_some_and(|n| edit.matches(n) && n["text"] == edit.value["text"] && !self.locked(n))
            })
    }

    fn uploading_motion(&self) -> bool {
        self.inspector.active.as_ref().is_some_and(|edit| self.slots.held(&edit.key, Op::Motion))
    }

    fn motion_saved(&self) -> bool {
        !self.uploading_motion() && !self.busy && !self.loading && !self.refresh_pending && self.motion_current()
    }

    fn start_motion(&mut self, preview: bool, cx: &mut Context<Self>) {
        if !preview && !(self.owner() && self.motion_saved()) {
            return;
        }
        let Some(source) = self.motion_source().filter(Source::written) else { return };
        let client = self.client(cx);
        let Some(studio) = self.inspector.motion.as_mut().filter(|s| s.source == source && s.progress.is_none()) else { return };
        studio.halt();
        studio.error = None;
        let clock = if preview {
            studio.time = studio.time.min(f64::from(studio.settings.seconds));
            let (tx, rx) = watch::channel(Clock { time: studio.time, since: None });
            studio.clock = Some(tx);
            Some(rx)
        } else {
            studio.progress = Some(0);
            None
        };
        let (sender, mut events) = futures::channel::mpsc::channel(1);
        let worker = shotpoet_core::spawn(render::run(client, source.clone(), studio.images.clone(), clock, sender));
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
            Event::Images(images) => studio.images = Some(images),
            Event::Frame(at, mut bytes) => {
                let (w, h) = Settings::read(&source.code).size(true);
                for px in bytes.as_chunks_mut::<4>().0 {
                    px.swap(0, 2);
                }
                let Some(frame) = image::RgbaImage::from_raw(w, h, bytes) else { return false };
                let frame = Arc::new(RenderImage::new(vec![image::Frame::new(frame)]));
                studio.time = at;
                if let Some(old) = studio.frame.replace(frame) {
                    cx.drop_image(old, None);
                }
                if !studio.ready {
                    studio.ready = true;
                    studio.seek(at, studio.playing);
                }
            }
            Event::Progress(value) => studio.progress = Some(value),
            Event::Video(data) => {
                if self.uploading_motion() || !self.owner() || !self.motion_current() || self.motion_source().as_ref() != Some(source) {
                    self.cancel_motion(true, cx);
                } else {
                    self.upload_motion(source.clone(), data, cx);
                }
                return false;
            }
            Event::Error(detail) => {
                studio.halt();
                studio.playing = false;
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
            studio.halt();
            studio.error = changed.then(|| t("canvasMotion.changed"));
            cx.notify();
        }
    }

    fn upload_motion(&mut self, source: Source, data: Vec<u8>, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector.motion else { return };
        s.uploading = true;
        s.job = None;
        let name = self
            .node(&source.node)
            .and_then(|node| node["name"].as_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| t("canvasMotion.title"));
        let client = self.client(cx);
        self.derive_media(
            source,
            Op::Motion,
            async move {
                let file = UploadFile::bytes(format!("{name}.mp4"), data);
                match client.upload(&file).await {
                    Ok(upload) => (vec![(0, upload)], None),
                    Err(error) => (vec![], Some(error)),
                }
            },
            |this, done, _, cx| {
                if this.inspector.motion.as_ref().is_some_and(|studio| studio.uploading) {
                    if done {
                        this.drop_studio(cx);
                        this.anchor = None;
                    } else {
                        this.cancel_motion(false, cx);
                    }
                }
            },
            cx,
        );
    }

    pub(in crate::canvas) fn rendering_motion(&self) -> bool {
        self.inspector.motion.as_ref().is_some_and(|s| s.progress.is_some() && !s.uploading)
    }
}
