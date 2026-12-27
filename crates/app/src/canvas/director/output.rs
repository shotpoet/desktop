//! 本机渲染完成后上传原件。素材及引用它们的草稿在同一次写入中加入画布

use super::*;
use crate::canvas::layout::Rect;
use shotpoet_core::api::{
    library::{Upload, UploadFile},
    models::{InputMode, Kind, Model},
};
use shotpoet_exporter::{CancellationToken, Resolution, frame_size};
use std::sync::atomic::{AtomicUsize, Ordering};

pub(in crate::canvas) struct Job {
    cancel: CancellationToken,
    progress: Arc<AtomicUsize>,
    uploading: bool,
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
    let mut world = render::World::new(scene, frame);
    let mut files = Vec::new();
    for (i, kind) in kinds.iter().enumerate() {
        anyhow::ensure!(!cancel.is_cancelled());
        let report = |frame: f32| progress.store(((i as f32 + frame) * 100. / kinds.len() as f32) as usize, Ordering::Relaxed);
        let (extension, bytes) = match kind.as_str() {
            "video" | "bones" => ("mp4", render::video::video(&mut world, scene, kind == "bones", cancel, report)?),
            "color" | "depth" | "skeleton" => ("png", world.draw(scene, key, kind, w, h).encode_png()?),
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

    pub(super) fn render_director(&mut self, studio: Studio, cx: &mut Context<Self>) {
        let frame = studio.still();
        let Studio { id, scene, shot, outputs: kinds, drafts, .. } = studio;
        if self.fetching || !self.owner() || self.node(&id).is_none() || kinds.is_empty() {
            return;
        }
        self.fetching = true;
        let cancel = CancellationToken::new();
        let progress = Arc::new(AtomicUsize::new(0));
        self.director_job = Some(Job { cancel: cancel.clone(), progress: progress.clone(), uploading: false });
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
        let render_scene = scene.clone();
        let stop = cancel.clone();
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                tokio::task::spawn_blocking(move || files(&render_scene, shot, frame, &kinds, &stop, &progress)).await
            })
            .await;
            let mut uploaded = vec![];
            let mut error = None;
            if let Ok(Ok(Ok(files))) = result {
                let ready = this
                    .update(cx, |this, cx| {
                        if let Some(job) = &mut this.director_job {
                            job.uploading = true;
                        }
                        cx.notify();
                        this.owner() && this.node(&id).is_some()
                    })
                    .unwrap_or(false);
                if !ready && !cancel.is_cancelled() {
                    error = Some(title("renderFailed"))
                }
                for (kind, file) in files {
                    if !ready || cancel.is_cancelled() {
                        break;
                    }
                    let client = client.clone();
                    let result = shotpoet_core::spawn(async move { client.upload(&file).await }).await;
                    match result {
                        Ok(Ok(item)) => {
                            let ok = this
                                .update(cx, |this, cx| {
                                    if !this.owner() {
                                        return false;
                                    }
                                    let store = this.store.read(cx);
                                    if let (Some(local), Some(root), Some(path)) = (&store.local, &store.root, &item.output.file) {
                                        let media = if is_video(&kind) { "video" } else { "image" };
                                        local.saver.save_copy(
                                            root.clone(),
                                            this.name.clone(),
                                            item.output.id.clone(),
                                            media.to_owned(),
                                            path.clone(),
                                        );
                                    }
                                    true
                                })
                                .unwrap_or(false);
                            if !ok {
                                break;
                            }
                            uploaded.push((kind, item));
                        }
                        Ok(Err(Error::Unauthorized)) => {
                            let _ = this.update(cx, |this, cx| this.store.update(cx, |_, cx| cx.emit(SessionExpired)));
                            break;
                        }
                        Ok(Err(e)) => {
                            let message = e.to_string();
                            error = Some(if message.is_empty() { title("renderFailed") } else { translate_server(&message) });
                            break;
                        }
                        _ => {
                            error = Some(title("renderFailed"));
                            break;
                        }
                    }
                }
            } else if !cancel.is_cancelled() {
                error = Some(title("renderFailed"))
            }
            let _ = this.update(cx, |this, cx| {
                this.director_job = None;
                this.fetching = false;
                if let Some(reason) = error {
                    toast::error(cx, reason)
                }
                if !uploaded.is_empty() && this.owner() {
                    this.place_outputs(&id, &scene, uploaded, drafts, cx);
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn director_progress(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let job = self.director_job.as_ref()?;
        let p = cx.theme();
        let progress = job.progress.load(Ordering::Relaxed);
        let text = if job.uploading { t("agent.editing.uploading") } else { format!("{} {progress}%", title("rendering")) };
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
                        .child(text)
                        .when(!job.uploading, |d| {
                            d.child(
                                button::outline("director-stop-render", t("common.cancel"))
                                    .small()
                                    .disabled(job.cancel.is_cancelled())
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(job) = &this.director_job {
                                            job.cancel.cancel();
                                        }
                                        cx.notify();
                                    })),
                            )
                        }),
                )
                .into_any_element(),
        )
    }

    fn place_outputs(&mut self, id: &str, scene: &Value, uploaded: Vec<(String, Upload)>, drafts: bool, cx: &mut Context<Self>) {
        let Some(source) = self.node(id) else { return toast::error(cx, t("canvas.run.reason.changed")) };
        let frame = source["frame"].clone();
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
                && let Some(draft) = self.scene_draft(scene, &key, kind == "video", cx)
            {
                let size = Rect::from_node(&draft);
                append(draft, at, size);
            }
        }
        self.send(Method::POST, self.endpoint("nodes/batch"), json!({"nodes":nodes,"frames":[],"layoutVersion":LAYOUT_VERSION}), cx);
    }

    fn scene_draft(&self, scene: &Value, asset: &str, video: bool, cx: &App) -> Option<Value> {
        let mode = if video { InputMode::Video } else { InputMode::Image };
        let models = &self.store.read(cx).acct.models;
        let model = scene_model(models, video)?;
        let caps = model.capabilities_of(Some(mode));
        let max = (caps.max_references - i64::from(!video)).max(0) as usize;
        let mut cast: Vec<(String, usize, Vec<String>)> = vec![];
        for item in array(&scene["items"]) {
            let source = &item["source"];
            let Some(id) = source["node"].as_str() else { continue };
            let Some(node) = self.node(id) else { continue };
            let outputs = array(&node["generation"]["outputs"]);
            let wanted = source["index"].as_u64().unwrap_or_default() as usize;
            let mut index = wanted;
            if outputs.get(wanted).is_none_or(|v| !v["image"].is_string() || !v["deletedAt"].is_null()) {
                let file = output(node);
                if !file["image"].is_string() {
                    continue;
                }
                index = outputs.iter().position(|v| v == file).unwrap_or_default();
            }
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
