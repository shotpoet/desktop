//! 本机渲染完成后上传原件。素材及引用它们的草稿在同一次写入中加入画布

use super::*;
use crate::canvas::layout::Rect;
use shotpoet_core::api::{
    library::{Upload, UploadFile},
    models::{InputMode, Kind, Model},
};
use shotpoet_exporter::{CancellationToken, Resolution, frame_size};
use std::sync::atomic::{AtomicUsize, Ordering};

mod source;
pub(in crate::canvas) use source::Source;

pub(in crate::canvas) struct Job {
    pub(super) node: String,
    cancel: CancellationToken,
    progress: Arc<AtomicUsize>,
    uploading: bool,
}

impl Job {
    pub(super) fn ticket(&self) -> Arc<AtomicUsize> {
        self.progress.clone()
    }

    fn label(&self) -> String {
        if self.uploading {
            return t("agent.editing.uploading");
        }
        format!("{} {}%", title("rendering"), self.progress.load(Ordering::Relaxed))
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel.cancel()
    }
}

pub(super) fn is_video(kind: &str) -> bool {
    matches!(kind, "video" | "bones")
}

pub(super) fn label(kind: &str) -> String {
    if kind == "bones" { t("canvasDirector.bones") } else { title(&format!("outputs.{kind}")) }
}

fn files(
    scene: &Value,
    shot: usize,
    frame: Frame,
    kinds: &[String],
    cancel: &CancellationToken,
    progress: &AtomicUsize,
) -> anyhow::Result<Vec<(String, UploadFile)>> {
    let camera = active(scene);
    let key = array(&camera["keys"]).get(shot).unwrap_or(&camera["keys"][0]);
    let name = camera["name"].as_str().unwrap_or_default();
    let (w, h) = frame_size(f64::from(aspect(scene)), Resolution::P1080);
    let world = render::World::new(scene, frame);
    let mut files = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        anyhow::ensure!(!cancel.is_cancelled());
        let report = |frame: f32| progress.store(((i as f32 + frame) * 100. / kinds.len() as f32) as usize, Ordering::Relaxed);
        let (extension, bytes) = match kind.as_str() {
            "video" | "bones" => ("mp4", render::video::video(&world, scene, kind == "bones", cancel, report)?),
            "color" | "depth" | "skeleton" => ("png", world.picture(scene, key, kind, w, h).encode_png()?),
            _ => continue,
        };
        let label = label(kind);
        let file = UploadFile::bytes(format!("{label} {name}.{extension}"), bytes);
        files.push((kind.to_owned(), file));
        report(1.);
    }
    Ok(files)
}

fn scene_model(models: &[Model], video: bool) -> Option<&Model> {
    let (kind, mode) = if video { (Kind::Video, InputMode::Video) } else { (Kind::Image, InputMode::Image) };
    let mut matching = models.iter().filter(|m| {
        let caps = m.capabilities_of(Some(mode));
        m.kind == kind && if video { caps.max_videos > 0 } else { caps.max_references > 0 }
    });
    matching.clone().find(|m| m.is_default).or_else(|| matching.next())
}

impl Canvas {
    pub(super) fn director_draftable(&self, kinds: &[String], cx: &App) -> bool {
        let models = &self.store.read(cx).acct.models;
        kinds.iter().any(|kind| matches!(kind.as_str(), "color" | "video") && scene_model(models, kind == "video").is_some())
    }

    /// 编辑器停在原处并锁定场景，成功后关闭，失败或取消后可以再次渲染
    pub(super) fn render_director(&mut self, cx: &mut Context<Self>) {
        let Some(studio) = &self.director else { return };
        let (frame, shot, drafts) = (studio.still(), studio.shot, studio.drafts);
        let (id, scene, kinds) = (studio.id.clone(), studio.scene.clone(), studio.outputs.clone());
        if self.director_job.is_some() || !self.owner() || self.node(&id).is_none() || kinds.is_empty() {
            return;
        }
        let drafts = drafts && self.director_draftable(&kinds, cx);
        let Some(source) = Source::capture(self, &id, scene, drafts) else {
            return toast::error(cx, t("canvas.history.changed"));
        };
        let scope = media::Scope::new(self, cx);
        let slot = self.slots.take(&id, media::Op::Render);
        let cancel = CancellationToken::new();
        let progress = Arc::new(AtomicUsize::new(0));
        self.director_job = Some(Job { node: id, cancel: cancel.clone(), progress: progress.clone(), uploading: false });
        if let Some(d) = &mut self.director {
            d.job = Some(progress.clone());
            d.playing = None;
            d.number = None;
        }
        cx.notify();
        let watch = cancel.clone();
        cx.spawn(async move |this, cx| {
            while !watch.is_cancelled() {
                cx.background_executor().timer(Duration::from_millis(140)).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    break;
                }
            }
        })
        .detach();
        let render_scene = source.scene.clone();
        let stop = cancel.clone();
        let ticket = progress.clone();
        cx.spawn(async move |this, cx| {
            let active = |canvas: &Canvas| canvas.director_job.as_ref().is_some_and(|job| Arc::ptr_eq(&job.progress, &ticket));
            let result = shotpoet_core::spawn(async move {
                tokio::task::spawn_blocking(move || files(&render_scene, shot, frame, &kinds, &stop, &progress)).await
            })
            .await;
            let mut uploaded = vec![];
            let mut error = None;
            if let Ok(Ok(Ok(files))) = result {
                if !cancel.is_cancelled() {
                    let verify = scope.clone();
                    let snapshot = shotpoet_core::spawn(async move {
                        verify.profile().await?;
                        verify.snapshot().await
                    })
                    .await
                    .unwrap_or_else(|_| Err(Error::Server(title("renderFailed"))));
                    let Ok(check) = this.update(cx, |this, cx| {
                        if !active(this) || !Arc::ptr_eq(&scope.client, &this.client(cx)) {
                            return Err(Error::WorkspaceGone);
                        }
                        if matches!(snapshot, Err(Error::Unauthorized)) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                        let snapshot = this.check_media_access(snapshot, cx)?;
                        if !scope.current(this, cx) {
                            return Err(Error::WorkspaceGone);
                        }
                        if !source.current(this) || !source.matches(&snapshot) {
                            this.load(true, cx);
                            return Err(Error::Server(t("canvas.history.changed")));
                        }
                        if let Some(job) = &mut this.director_job {
                            job.uploading = true;
                        }
                        cx.notify();
                        Ok(())
                    }) else {
                        return;
                    };
                    error = check.err();
                }
                for (kind, file) in files {
                    if error.is_some() || cancel.is_cancelled() {
                        break;
                    }
                    let client = scope.client.clone();
                    let result = shotpoet_core::spawn(async move { client.upload(&file).await }).await;
                    match result {
                        Ok(Ok(upload)) => {
                            let Ok(attached) = this.update(cx, |this, cx| {
                                if !active(this) || !scope.current(this, cx) {
                                    return false;
                                }
                                this.save_uploaded(&upload, cx);
                                source.current(this)
                            }) else {
                                return;
                            };
                            uploaded.push((kind, upload));
                            if !attached {
                                error = Some(Error::Server(t("canvas.extract.detached")));
                            }
                        }
                        Ok(Err(e)) => error = Some(e),
                        Err(_) => error = Some(Error::Server(title("renderFailed"))),
                    }
                }
            } else if !cancel.is_cancelled() {
                error = Some(Error::Server(title("renderFailed")));
            }
            let _ = this.update(cx, |this, cx| {
                if !active(this) {
                    return;
                }
                let cancelled = cancel.is_cancelled();
                this.director_job = None;
                drop(slot);
                let mut opened = this.director.as_mut().filter(|d| d.job.as_ref().is_some_and(|job| Arc::ptr_eq(job, &ticket)));
                if let Some(d) = &mut opened {
                    d.job = None;
                }
                let opened = opened.is_some();
                cx.notify();
                if !Arc::ptr_eq(&scope.client, &this.client(cx)) {
                    return;
                }
                if matches!(error, Some(Error::Unauthorized)) {
                    this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                }
                if !scope.current(this, cx) || matches!(error, Some(Error::Unauthorized | Error::WorkspaceGone)) {
                    return this.deny_access(cx);
                }
                if !uploaded.is_empty() && (!source.current(this) || cancelled) {
                    this.cancel_close();
                    this.load(true, cx);
                    return toast::error(cx, t("canvas.extract.detached"));
                }
                if opened && error.is_none() && !cancelled && !this.unsaved_director() {
                    this.director = None;
                }
                let drafts = drafts && error.is_none();
                if let Some(reason) = error {
                    this.cancel_close();
                    toast::error(cx, crate::store::chat::failure_text(&reason, &title("renderFailed")));
                }
                if !uploaded.is_empty() {
                    this.place_outputs(source, uploaded, drafts, cx);
                }
                if this.closing {
                    this.close(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn director_progress(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let job = self.director_job.as_ref()?;
        let p = cx.theme();
        Some(
            div()
                .absolute()
                .top(px(64.))
                .left_0()
                .w_full()
                .h_flex()
                .justify_center()
                .child(
                    div()
                        .id("director-export")
                        .occlude()
                        .h_flex()
                        .items_center()
                        .rounded(px(14.))
                        .bg(p.surface)
                        .shadow(p.popover())
                        .px(px(14.))
                        .py(px(8.))
                        .gap(px(12.))
                        .t_body()
                        .text_color(p.primary)
                        .child(job.label())
                        .children(self.stop_render(cx)),
                )
                .into_any_element(),
        )
    }

    fn stop_render(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let job = self.director_job.as_ref().filter(|job| !job.uploading)?;
        let stop = button::outline("director-stop-render", t("common.cancel")).small().disabled(job.cancel.is_cancelled()).on_click(
            cx.listener(|this, _, _, cx| {
                if let Some(job) = &this.director_job {
                    job.cancel.cancel();
                }
                cx.notify();
            }),
        );
        Some(stop.into_any_element())
    }

    /// 编辑器里的渲染进度，占用渲染按钮的位置
    pub(super) fn render_status(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let d = self.director.as_ref()?;
        let job = self.director_job.as_ref().filter(|job| d.job.as_ref().is_some_and(|ticket| Arc::ptr_eq(ticket, &job.progress)))?;
        Some(
            div()
                .h_flex()
                .items_center()
                .flex_none()
                .min_h(px(36.))
                .gap(px(8.))
                .t_body()
                .text_color(p.primary)
                .child(div().flex_1().min_w_0().tabular().child(job.label()))
                .children(self.stop_render(cx)),
        )
    }

    fn place_outputs(&mut self, source: Source, uploaded: Vec<(String, Upload)>, drafts: bool, cx: &mut Context<Self>) {
        let id = &source.placement.id;
        let Some(node) = self.node(id) else { return toast::error(cx, t("canvas.run.reason.changed")) };
        let frame = node["frame"].clone();
        let origin = self.boxes.get(id).copied();
        let mut placed: Vec<_> = self.boxes.values().copied().collect();
        let mut nodes = Vec::new();
        let mut order = self.nodes.iter().filter_map(|n| n["order"].as_i64()).max().unwrap_or_default().saturating_add(1);
        let mut append = |mut node: Value, parent: Option<Rect>, size: Rect| {
            node["order"] = json!(order);
            order = order.saturating_add(1);
            if frame.as_str().is_some_and(|s| !s.is_empty()) {
                node["frame"] = frame.clone()
            }
            let mut result = None;
            if !self.auto
                && let Some(parent) = parent
            {
                let mut rect = Rect { x: snap(parent.x + parent.w + 160.), y: parent.y, ..size };
                while let Some(hit) = placed.iter().find(|other| other.overlaps(rect.around())) {
                    rect.y = snap(hit.y + hit.h + 100.);
                }
                node["x"] = json!(rect.x);
                node["y"] = json!(rect.y);
                placed.push(rect);
                result = Some(rect);
            }
            nodes.push(node);
            result
        };
        for (kind, upload) in uploaded {
            let key = new_key();
            let asset = json!({"key":key,"kind":"asset","asset":upload.output.id,"inputs":[{"node":id,"index":0,"role":"ref"}]});
            let size =
                Rect::from_node(&json!({"kind":"asset","upload":{"output":{"width":upload.output.width,"height":upload.output.height}}}));
            let at = append(asset, origin, size);
            if drafts
                && matches!(kind.as_str(), "color" | "video")
                && let Some(draft) = self.scene_draft(&source.scene, &key, kind == "video", cx)
            {
                let size = Rect::from_node(&draft);
                append(draft, at, size);
            }
        }
        self.send_director_outputs(nodes, source, cx);
    }

    fn scene_draft(&self, scene: &Value, asset: &str, video: bool, cx: &App) -> Option<Value> {
        let mode = if video { InputMode::Video } else { InputMode::Image };
        let models = &self.store.read(cx).acct.models;
        let model = scene_model(models, video)?;
        let caps = model.capabilities_of(Some(mode));
        let max = (caps.max_references - i64::from(!video)).max(0) as usize;
        let mut cast: Vec<(String, usize, Vec<String>)> = vec![];
        for item in array(&scene["items"]) {
            let Some(picture) = characters::Picture::bound(item, &self.nodes) else { continue };
            let id = picture.node.as_str();
            let index = picture.index;
            let color = item["color"].as_str().unwrap_or_default();
            let names = ["red", "blue", "yellow", "green", "purple", "orange", "cyan", "pink", "gray"];
            let label = scene::COLORS
                .iter()
                .position(|&c| c.eq_ignore_ascii_case(color))
                .map_or_else(|| color.to_owned(), |i| title(&format!("colors.{}", names[i])));
            if let Some((_, _, colors)) = cast.iter_mut().find(|(source, at, _)| source == id && *at == index) {
                colors.push(label);
            } else if cast.len() < max {
                cast.push((id.to_owned(), index, vec![label]));
            }
        }
        let mut prompt = vec![];
        mention(
            &mut prompt,
            if video && motion::moving(scene) {
                t("canvasDirector.videoMotionPrompt")
            } else {
                title(if video { "videoPrompt" } else { "imagePrompt" })
            },
            if video { "{video}" } else { "{image}" },
            if video { json!({"video":1}) } else { json!({"ref":1}) },
        );
        let mut inputs = vec![json!({"node":asset,"role":if video{"video"}else{"ref"},"index":0})];
        for (i, (id, index, colors)) in cast.into_iter().enumerate() {
            inputs.push(json!({"node":id,"role":"ref","index":index}));
            let sentence = title("characterPrompt").replace("{color}", &colors.join(&title("colorJoin")));
            mention(&mut prompt, format!("\n{sentence}"), "{image}", json!({"ref":i+if video{1}else{2}}));
        }
        text(&mut prompt, "\n");
        let mut value = json!({"key":new_key(),"kind":"draft","inputs":inputs,"draft":{
            "kind": if video{"video"}else{"image"}, "model":model.id,"ratio":scene["ratio"],"resolution":"","quality":"","prompt":prompt,"outputs":1
        }});
        if video {
            value["draft"]["duration"] = active(scene)["seconds"].clone();
        }
        self.normalize_draft(&mut value, cx);
        Some(value)
    }
}

fn text(parts: &mut Vec<Value>, text: &str) {
    if text.is_empty() {
        return;
    }
    if let Some(Value::String(s)) = parts.last_mut() { s.push_str(text) } else { parts.push(json!(text)) }
}

fn mention(parts: &mut Vec<Value>, sentence: String, placeholder: &str, reference: Value) {
    let (before, after) = sentence.split_once(placeholder).unwrap_or(("", &sentence));
    text(parts, before);
    parts.push(reference);
    text(parts, after);
}
