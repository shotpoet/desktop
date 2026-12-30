//! 上传视频没有封面时，按视口逐个从原件读取封面和时长

use super::*;
use crate::stages::storyboard::player::render_image;
use shotpoet_player::{Decoder, Frame};

fn plain(frame: &Frame) -> bool {
    let Some(raw) = image::ImageBuffer::<image::Rgba<u8>, _>::from_raw(frame.width, frame.height, frame.rgba()) else { return false };
    let sample = image::imageops::thumbnail(&raw, 32, 18);
    (0..3).all(|channel| {
        let (low, high) =
            sample.pixels().map(|pixel| pixel[channel]).fold((u8::MAX, u8::MIN), |(low, high), value| (low.min(value), high.max(value)));
        high - low < 24
    })
}

pub(super) struct Poster {
    pub image: std::sync::Arc<RenderImage>,
    pub seconds: f64,
}

#[derive(Default)]
pub(super) struct Posters {
    frames: HashMap<(String, String), Option<Poster>>,
    loading: Option<Task<()>>,
}

fn video(node: &Value) -> Option<(&str, &str)> {
    if node["cut"].is_object() {
        let path = node["cut"]["video"].as_str().filter(|s| s.starts_with("/api/") && preview(node).is_none())?;
        return Some((path, path));
    }
    let out = output(node);
    if out["status"] != "succeeded" || !out["deletedAt"].is_null() || out["pending"] == true || preview(node).is_some() {
        return None;
    }
    let id = out["id"].as_str().filter(|s| !s.is_empty())?;
    let path = out["video"]
        .as_str()
        .or_else(|| if media(node) == "video" { out["file"].as_str() } else { None })
        .filter(|s| s.starts_with("/api/"))?;
    Some((id, path))
}

impl Posters {
    pub(super) fn get(&self, node: &Value) -> Option<&Poster> {
        let (id, path) = video(node)?;
        self.frames.get(&(id.to_owned(), path.to_owned()))?.as_ref()
    }

    pub(super) fn clear(&mut self, cx: &mut App) {
        self.loading = None;
        self.retain(&[], cx);
    }

    pub(super) fn retain(&mut self, nodes: &[Value], cx: &mut App) {
        if self.frames.is_empty() {
            return;
        }
        let keep: HashSet<_> = nodes.iter().filter_map(video).collect();
        self.frames.retain(|(id, path), value| {
            let present = keep.contains(&(id.as_str(), path.as_str()));
            if !present && let Some(poster) = value.take() {
                cx.drop_image(poster.image, None);
            }
            present
        });
    }
}

impl Canvas {
    pub(super) fn load_video_poster(&mut self, cx: &mut Context<Self>) {
        self.load_matching_poster(
            |canvas, node| {
                let Some(r) = canvas.boxes.get(key(node)) else { return false };
                let (x, y) = canvas.screen(r.x, r.y);
                x < canvas.size.0 && y < canvas.size.1 && x + r.w * canvas.scale > 0. && y + r.h * canvas.scale > 0.
            },
            cx,
        );
    }

    pub(super) fn load_matching_poster(&mut self, visible: impl Fn(&Self, &Value) -> bool, cx: &mut Context<Self>) {
        if self.video_posters.loading.is_some()
            || self.drag.is_some()
            || self.playback.busy(cx)
            || self.viewer.is_some()
            || self.cut_playing(cx)
        {
            return;
        }
        let Some((asset, path)) = self.nodes.iter().filter(|n| visible(self, n)).find_map(|n| {
            let (id, path) = video(n)?;
            let source = (id.to_owned(), path.to_owned());
            (!self.video_posters.frames.contains_key(&source)).then_some(source)
        }) else {
            return;
        };
        let input = self.playback_input(&path, cx);
        self.video_posters.loading = Some(cx.spawn(async move |this, cx| {
            let poster = if let Some(input) = input {
                let source = if asset == path { input.remote } else { input.resolve(asset.clone()).await };
                shotpoet_player::spawn(move || {
                    let decoder = Decoder::open(source)?;
                    let seconds = decoder.info().duration;
                    let mut frame = decoder.frame_at(0., 640)?;
                    for time in [1., 2., 4.] {
                        if time >= seconds || !plain(&frame) {
                            break;
                        }
                        if let Ok(later) = decoder.frame_at(time, 640) {
                            frame = later;
                        }
                    }
                    Ok(Poster { image: render_image(&frame), seconds })
                })
                .await
                .ok()
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                this.video_posters.loading = None;
                if this.nodes.iter().any(|n| video(n) == Some((&asset, &path))) {
                    let ready = poster.is_some();
                    this.video_posters.frames.insert((asset, path), poster);
                    if ready {
                        this.sync_clips(cx);
                    }
                }
                cx.notify();
            });
        }));
    }
}
