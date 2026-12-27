//! 上传视频没有封面时，按视口逐个从原件读取首帧和时长

use super::*;
use crate::stages::storyboard::player::render_image;
use shotpoet_player::Decoder;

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
        if self.video_posters.loading.is_some()
            || self.drag.is_some()
            || self.playback.busy(cx)
            || self.viewer.is_some()
            || self.cut_playing(cx)
        {
            return;
        }
        let Some((asset, path)) = self.nodes.iter().find_map(|n| {
            let r = self.boxes.get(key(n))?;
            let (x, y) = self.screen(r.x, r.y);
            if x >= self.size.0 || y >= self.size.1 || x + r.w * self.scale <= 0. || y + r.h * self.scale <= 0. {
                return None;
            }
            let (id, path) = video(n)?;
            let source = (id.to_owned(), path.to_owned());
            (!self.video_posters.frames.contains_key(&source)).then_some(source)
        }) else {
            return;
        };
        let input = self.playback_input(&path, cx);
        self.video_posters.loading = Some(cx.spawn(async move |this, cx| {
            let poster = if let Some(input) = input {
                let source = input.resolve(asset.clone()).await;
                shotpoet_player::spawn(move || {
                    let decoder = Decoder::open(source)?;
                    let image = render_image(&decoder.frame_at(0., 640)?);
                    Ok(Poster { image, seconds: decoder.info().duration })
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
