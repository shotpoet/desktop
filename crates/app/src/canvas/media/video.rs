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
    ) -> Result<Upload, Error> {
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
                let source = source.ok_or_else(|| Error::Server(t("detail.frameUnreadable")))?;
                let file = Self::frame_file(source, target, label).await.map_err(Error::Server)?;
                return client.upload(&file).await;
            }
        };
        if let Some(local) = local {
            return local.extract(action, body["name"].as_str().unwrap_or_default(), client).await;
        }
        client.post("/api/uploads/extractions", &body).await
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
        self.prepare_extraction(id, clip, None, cx);
    }

    pub(in crate::canvas) fn capture_still(&mut self, id: String, frame: &'static str, cx: &mut Context<Self>) {
        self.prepare_extraction(id, false, Some(frame), cx);
    }

    fn prepare_extraction(&mut self, id: String, clip: bool, frame: Option<&'static str>, cx: &mut Context<Self>) {
        if !self.owner() {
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
        let still = match frame {
            Some("first") => Some(Extract::First),
            Some("last") => Some(Extract::Last),
            Some("current") => Some(Extract::Current(position)),
            _ => None,
        };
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
                    || !video.present(this)
                {
                    return;
                }
                if let Some(action) = still {
                    this.submit_extract(video, Some(source), vec![action], None, cx);
                    return;
                }
                let segments = this.segments.get(&video.output).cloned();
                let display = cx.new(|cx| {
                    let poster = (image, size.w / size.h);
                    picker::Picker::new(video, source.clone(), poster, duration, clip, start, cx).with_segments(segments)
                });
                cx.observe(&display, |this, picker, cx| {
                    if this.viewer.as_ref().is_some_and(|view| view.entity_id() == picker.entity_id())
                        && let Some((output, segments)) = picker.read(cx).picked()
                    {
                        this.segments.insert(output, segments);
                    }
                })
                .detach();
                cx.subscribe(&display, move |this, picker, event: &Vec<Extract>, cx| {
                    if !picker.read(cx).saving {
                        let original = picker.read(cx).original.clone();
                        this.submit_extract(original, Some(source.clone()), event.clone(), Some(picker.clone()), cx);
                    }
                })
                .detach();
                this.viewer = Some(display.into());
                cx.notify();
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn sync_extractor(&mut self, cx: &mut Context<Self>) {
        let Some(picker) = self.viewer.clone().and_then(|view| view.downcast::<picker::Picker>().ok()) else { return };
        if !picker.read(cx).original.present(self) {
            self.viewer = None;
            if !picker.read(cx).saving && self.owner() {
                toast::error(cx, t("canvas.history.changed"));
            }
        }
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
        let op = if jobs.iter().any(|job| matches!(job, Extract::Audio)) { Op::Audio } else { Op::Extract };
        if jobs.is_empty() || op == Op::Audio && self.slots.held(&video.node, op) {
            return;
        }
        if !video.present(self) {
            toast::error(cx, t("canvas.history.conflict"));
            self.viewer = None;
            cx.notify();
            return;
        }
        let ranges: Vec<_> = jobs.iter().map(|job| if let Extract::Clip(start, end) = job { Some((*start, *end)) } else { None }).collect();
        let asset = video.output.clone();
        self.flush_inspector(cx);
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
        let work = async move {
            let mut assets = Vec::new();
            let mut error = None;
            let local = if native {
                match local::Video::prepare(&original, &client, workspace).await {
                    Ok(video) => Some(video),
                    Err(e) => return (assets, Some(e)),
                }
            } else {
                None
            };
            for (index, action) in jobs.into_iter().enumerate() {
                match original.extract(action, &client, source.clone(), local.as_ref()).await {
                    Ok(upload) => assets.push((index, upload)),
                    Err(e @ (Error::Unauthorized | Error::WorkspaceGone)) => return (assets, Some(e)),
                    Err(e) => {
                        error.get_or_insert(e);
                    }
                }
            }
            (assets, error)
        };
        self.derive_media(
            video,
            op,
            work,
            move |this, done, saved, cx| {
                let saved: Vec<_> = saved.iter().filter_map(|index| ranges[*index]).collect();
                // 已保存的时段不再保留，没有存好的留待重试
                if let Some(kept) = this.segments.get_mut(&asset) {
                    kept.retain(|range| !saved.contains(range));
                    if kept.is_empty() {
                        this.segments.remove(&asset);
                    }
                }
                if let Some(editor) = editor {
                    if done && this.viewer.as_ref().is_some_and(|view| view.entity_id() == editor.entity_id()) {
                        this.viewer = None;
                    } else {
                        editor.update(cx, |editor, cx| editor.retry_segments(&saved, cx));
                    }
                }
            },
            cx,
        );
    }
}
