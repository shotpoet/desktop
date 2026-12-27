//! 从视频取得静帧、片段和声音，素材保留来源与结果序号

pub(super) mod erase;
mod local;
mod picker;
mod sample;

use super::*;
use shotpoet_player::{Decoder, Size, Source};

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
    let value = value.max(0.) * fraction as f64;
    let ticks = if places == 2 { value.floor() } else { value.round() } as usize;
    format!("{:02}:{:02}.{:0places$}", ticks / fraction / 60, ticks / fraction % 60, ticks % fraction)
}

impl Original {
    async fn extract(
        &self,
        action: Extract,
        client: &shotpoet_core::api::Client,
        source: Option<Source>,
        local: Option<&std::sync::Arc<local::Video>>,
    ) -> Result<Upload, String> {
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
                let file = Self::frame_file(source, target, label).await?;
                return client.upload(&file).await.map_err(|e| translate_server(&e.to_string()));
            }
        };
        if let Some(local) = local {
            return local.extract(action, body["name"].as_str().unwrap_or_default(), client).await;
        }
        client.post("/api/uploads/extractions", &body).await.map_err(|e| translate_server(&e.to_string()))
    }

    pub(in crate::canvas) async fn frame_file(source: Source, target: Option<f64>, label: String) -> Result<UploadFile, String> {
        let frame = shotpoet_player::spawn(move || {
            let decoder = Decoder::open(source)?;
            let seconds = decoder.info().duration;
            decoder.frame_sized(target.unwrap_or(seconds).clamp(0., (seconds - 0.001).max(0.)), Size::Native)
        })
        .await
        .map_err(|_| t("detail.frameUnreadable"))?;
        tokio::task::spawn_blocking(move || {
            let pixels = image::RgbaImage::from_raw(frame.width, frame.height, std::sync::Arc::unwrap_or_clone(frame.data))?;
            repaint::image_file(pixels, &label).ok()
        })
        .await
        .ok()
        .flatten()
        .ok_or_else(|| t("detail.frameUnreadable"))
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
        let Some(video) = Original::video(node) else { return };
        let out = output(node);
        let size = Rect::from_node(node);
        let poster = self.video_posters.get(node);
        let duration = out["duration"]
            .as_f64()
            .filter(|value| *value > 0.)
            .or_else(|| poster.map(|p| p.seconds))
            .or_else(|| node["generation"]["duration"].as_f64())
            .unwrap_or(0.);
        let image = preview(node)
            .and_then(|path| self.store.read(cx).image(path))
            .map(ImageSource::from)
            .or_else(|| poster.map(|p| ImageSource::from(p.image.clone())));
        let Some(input) = self.playback_input(&video.url, cx) else { return };
        let position = self.playback.take_position(&id, &video.output, &video.url, cx);
        let start = if clip { 0. } else { position };
        let epoch = self.access_epoch;
        self.panel = None;
        self.flush_inspector(cx);
        self.pause_cut(cx);
        let asset = video.output.clone();
        cx.spawn(async move |this, cx| {
            let Ok(_permit) = input.gate.clone().acquire_owned().await else { return };
            let source = input.resolve(asset).await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner()
                    || this.viewer.is_some()
                    || this.closing
                    || this.access_epoch != epoch
                    || !this.selected.contains(&id)
                    || this
                        .node(&id)
                        .and_then(Original::video)
                        .is_none_or(|current| current.output != video.output || current.url != video.url)
                {
                    return;
                }
                let display = cx.new(|cx| picker::Picker::new(source.clone(), image, size.w / size.h, duration, clip, start, cx));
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
        if let Some(video) = self.selected.first().and_then(|key| self.node(key)).and_then(Original::video) {
            self.submit_extract(video, None, vec![Extract::Audio], None, cx);
        }
    }

    fn submit_extract(
        &mut self,
        video: Original,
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
        let native = !self.realtime() && jobs.iter().any(|job| matches!(job, Extract::Audio | Extract::Clip(_, _)));
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let mut original = video.clone();
        if native && let Some(node) = self.node(&video.node) {
            let out = if node["kind"] == "asset" { output(node) } else { &node["generation"]["outputs"][video.index] };
            if let Some(file) = out["file"].as_str().filter(|file| file.starts_with("/api/files/")) {
                original.url = file.to_owned();
            }
        }
        cx.spawn(async move |this, cx| {
            let (assets, error) = shotpoet_core::spawn(async move {
                let mut assets = Vec::new();
                let local = if native {
                    match local::Video::prepare(&original, &client, workspace).await {
                        Ok(video) => Some(video),
                        Err(e) => return (assets, Some(e)),
                    }
                } else {
                    None
                };
                for action in jobs {
                    match original.extract(action, &client, source.clone(), local.as_ref()).await {
                        Ok(upload) => assets.push(upload),
                        Err(e) => return (assets, Some(e)),
                    }
                }
                (assets, None)
            })
            .await
            .unwrap_or_else(|_| (Vec::new(), Some(t("canvas.addTo.failed"))));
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
}
