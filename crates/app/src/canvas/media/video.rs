//! 从视频取得静帧、片段和声音，素材保留来源与结果序号

mod picker;

use super::*;
use shotpoet_core::api::library::MediaKind;
use shotpoet_player::{Decoder, Size, Source};

#[derive(Clone)]
struct Video {
    node: String,
    output: String,
    index: usize,
    name: String,
    url: String,
}

#[derive(Clone, Copy)]
enum Extract {
    Current(f64),
    First,
    Last,
    Audio,
    Clip(f64, f64),
}

fn time(value: f64, places: usize) -> String {
    let fraction = 10usize.pow(places as u32);
    let ticks = (value * fraction as f64).round() as usize;
    format!("{:02}:{:02}.{:0places$}", ticks / fraction / 60, ticks / fraction % 60, ticks % fraction)
}

impl Video {
    fn from_node(node: &Value) -> Option<Self> {
        if !ready(node) {
            return None;
        }
        let out = output(node);
        let url = out["video"].as_str()?.strip_prefix("/api/")?;
        let index = array(&node["generation"]["outputs"]).iter().position(|item| item == out).unwrap_or(0);
        Some(Self {
            node: key(node).to_owned(),
            output: out["id"].as_str()?.to_owned(),
            index,
            name: basename(node),
            url: format!("/api/{url}"),
        })
    }

    fn present(&self, canvas: &Canvas) -> bool {
        canvas.owner()
            && canvas.node(&self.node).is_some_and(|node| {
                let out = if node["kind"] == "asset" { output(node) } else { &node["generation"]["outputs"][self.index] };
                out["id"] == self.output && out["deletedAt"].is_null()
            })
    }

    async fn extract(&self, action: Extract, client: &shotpoet_core::api::Client, source: Option<Source>) -> Result<Upload, String> {
        let name = self.name.clone();
        let title = |key| t_with(key, &[("name", name.clone())]);
        let body = match action {
            Extract::Audio => json!({"kind":"audio","source":self.url,"name":format!("{}.mp3",title("canvas.extract.audioName"))}),
            Extract::Clip(start, end) => {
                let name = t_with("canvas.extract.clipName", &[("name", name), ("start", time(start, 1)), ("end", time(end, 1))]);
                json!({"kind":"clip","source":self.url,"name":format!("{name}.mp4"),"start":start,"end":end})
            }
            _ => {
                let (target, label) = match action {
                    Extract::Current(at) => (Some(at), t_with("detail.frame.nameAt", &[("name", name), ("time", time(at, 2))])),
                    Extract::First => (Some(0.), title("detail.frame.nameFirst")),
                    _ => (None, title("detail.frame.nameLast")),
                };
                let source = source.ok_or_else(|| t("detail.frameUnreadable"))?;
                let frame = shotpoet_player::spawn(move || {
                    let decoder = Decoder::open(source)?;
                    let seconds = decoder.info().duration;
                    decoder.frame_sized(target.unwrap_or(seconds).clamp(0., (seconds - 0.001).max(0.)), Size::Native)
                })
                .await
                .map_err(|_| t("detail.frameUnreadable"))?;
                let data = tokio::task::spawn_blocking(move || {
                    use image::ImageEncoder as _;
                    let mut png = Vec::new();
                    image::codecs::png::PngEncoder::new(&mut png)
                        .write_image(frame.rgba(), frame.width, frame.height, image::ExtendedColorType::Rgba8)
                        .ok()?;
                    Some(png)
                })
                .await
                .ok()
                .flatten()
                .ok_or_else(|| t("detail.frameUnreadable"))?;
                let file = UploadFile::bytes(format!("{label}.png"), data);
                return client.upload(&file).await.map_err(|e| translate_server(&e.to_string()));
            }
        };
        client.post("/api/uploads/extractions", &body).await.map_err(|e| translate_server(&e.to_string()))
    }
}

impl Canvas {
    pub(in crate::canvas) fn open_extractor(&mut self, clip: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.selected.first() {
            self.show_extractor(id.clone(), clip, cx);
        }
    }

    pub(in crate::canvas) fn show_extractor(&mut self, id: String, clip: bool, cx: &mut Context<Self>) {
        if !self.owner() || self.fetching {
            return;
        }
        let Some(node) = self.node(&id) else { return };
        let Some(video) = Video::from_node(node) else { return };
        let out = output(node);
        let size = Rect::from_node(node);
        let duration = out["duration"].as_f64().unwrap_or(0.);
        let image = preview(node).and_then(|path| self.store.read(cx).image(path)).map(ImageSource::from);
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let (url, headers) = self.client(cx).file_source(&video.url);
        self.panel = None;
        self.flush_inspector(cx);
        self.pause_cut(cx);
        let asset = video.output.clone();
        cx.spawn(async move |this, cx| {
            let local = shotpoet_core::spawn(async move { workspace?.locate(&asset, None).await.ok().flatten() }).await.ok().flatten();
            let source = local.map(|path| Source::path(path.to_string_lossy().into_owned())).unwrap_or_else(|| Source::url(url, headers));
            let _ = this.update(cx, |this, cx| {
                if !video.present(this) || !this.selected.contains(&id) {
                    return;
                }
                let display = cx.new(|cx| picker::Picker::new(source.clone(), image, size.w / size.h, duration, clip, cx));
                cx.subscribe(&display, move |this, picker, event: &Vec<Extract>, cx| {
                    if !picker.read(cx).saving && !this.fetching {
                        this.submit_extract(video.clone(), Some(source.clone()), event.clone(), Some(picker.clone()), cx);
                    }
                })
                .detach();
                this.viewer = Some(display.into());
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn extract_audio(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        if let Some(video) = self.selected.first().and_then(|key| self.node(key)).and_then(Video::from_node) {
            self.submit_extract(video, None, vec![Extract::Audio], None, cx);
        }
    }

    fn submit_extract(
        &mut self,
        video: Video,
        source: Option<Source>,
        jobs: Vec<Extract>,
        editor: Option<Entity<picker::Picker>>,
        cx: &mut Context<Self>,
    ) {
        if self.fetching || jobs.is_empty() {
            return;
        }
        if !video.present(self) {
            toast::error(cx, t("canvas.history.conflict"));
            self.viewer = None;
            cx.notify();
            return;
        }
        self.fetching = true;
        if let Some(editor) = &editor {
            editor.update(cx, |editor, cx| editor.set_saving(true, cx));
        }
        let client = self.client(cx);
        cx.spawn(async move |this, cx| {
            let mut assets = Vec::new();
            let mut error = None;
            for action in jobs {
                let video = video.clone();
                let client = client.clone();
                let source = source.clone();
                match shotpoet_core::spawn(async move { video.extract(action, &client, source).await }).await {
                    Ok(Ok(upload)) => assets.push(upload),
                    Ok(Err(e)) => {
                        error = Some(e);
                        break;
                    }
                    Err(_) => {
                        error = Some(t("canvas.addTo.failed"));
                        break;
                    }
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.fetching = false;
                if let Some(editor) = editor {
                    if error.is_none() && this.viewer.as_ref().is_some_and(|view| view.entity_id() == editor.entity_id()) {
                        this.viewer = None;
                    } else {
                        editor.update(cx, |editor, cx| editor.set_saving(false, cx));
                    }
                }
                if let Some(error) = error {
                    toast::error(cx, error);
                }
                if !assets.is_empty() {
                    this.add_extracted(video, assets, cx);
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_extracted(&mut self, video: Video, assets: Vec<Upload>, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        if let Some(local) = &self.store.read(cx).local
            && let Some(root) = &self.store.read(cx).root
        {
            for upload in &assets {
                let kind = match upload.kind {
                    MediaKind::Audio => "audio",
                    MediaKind::Video => "video",
                    MediaKind::Image => "image",
                };
                if let Some(file) = &upload.output.file {
                    local.saver.save_copy(root.clone(), self.name.clone(), upload.output.id.clone(), kind.to_owned(), file.clone());
                }
            }
        }
        if !video.present(self) {
            toast::error(cx, t("canvas.history.conflict"));
            return;
        }
        let Some(source) = self.node(&video.node) else { return };
        let frame = source["frame"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
        let role = if source["kind"] == "asset" { "video" } else { "ref" };
        let mut rect = self.boxes.get(&video.node).copied().unwrap_or_else(|| Rect::from_node(source));
        rect.x += rect.w + 160.;
        let mut frames = vec![];
        for asset in assets {
            let id = new_key();
            let mut body = json!({"key":id,"kind":"asset","asset":asset.output.id,"inputs":[{"node":video.node,"role":role,"index":video.index}],"layoutVersion":LAYOUT_VERSION});
            if !self.auto {
                while let Some(other) = self.boxes.values().find(|r| r.overlaps(rect.around())) {
                    rect.y = other.y + other.h + 100.;
                }
                body["x"] = json!(snap(rect.x));
                body["y"] = json!(snap(rect.y));
                rect.y += rect.h + 100.;
            }
            self.send(Method::POST, self.endpoint("nodes"), body, cx);
            if let Some(frame) = &frame {
                frames.push(json!({"key":id,"frame":frame,"expectFrame":""}));
            }
        }
        if !frames.is_empty() {
            self.change(json!({"nodes":frames}), cx);
        }
    }
}
