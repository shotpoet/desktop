//! 每个音视频输出单独记录探测到的时长。单节点和连续生成共用同一套取源和校验规则

use super::*;
use crate::stages::storyboard::player::render_image;
use crate::ui::popup::BoundsCell;
use shotpoet_player::{Decoder, Size, Source};
use std::sync::Arc;

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct Movie {
    id: String,
    pub(super) file: String,
}

#[derive(Default)]
pub(in crate::canvas::inspector) struct Ranges {
    pub(super) preferred: HashMap<String, String>,
    lengths: HashMap<Movie, Option<f64>>,
    probing: Option<Task<()>>,
    pub(super) current: Option<Strip>,
}

impl Ranges {
    // 重新选中节点或打开连续生成时，再读一次此前读不出的时长
    pub(in crate::canvas::inspector) fn retry(&mut self) {
        self.lengths.retain(|_, length| length.is_some());
    }
}

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Edge(usize, segments::Side),
    Point,
}

pub(super) struct Strip {
    pub(super) movie: Movie,
    pub(super) editor: EntityId,
    model: Value,
    spec: Value,
    loading: Option<Task<()>>,
    decoder: Option<Decoder>,
    strip_task: Option<Task<()>>,
    frame_task: Option<Task<()>>,
    pub(super) frames: Vec<Arc<RenderImage>>,
    pub(super) preview: Option<Arc<RenderImage>>,
    pub(super) preview_aspect: f32,
    pub(super) preview_failed: bool,
    pub(super) keep: bool,
    pub(super) preview_time: f64,
    pub(super) bounds: BoundsCell,
    pub(super) handles: Vec<FocusHandle>,
    pub(super) drag: Option<Drag>,
}

impl Strip {
    pub(super) fn busy(&self) -> bool {
        self.loading.is_some()
    }

    pub(super) fn unavailable(&self) -> bool {
        self.decoder.is_none() && !self.busy()
    }

    pub(super) fn time_at(&self, x: Pixels, duration: f64) -> f64 {
        let bounds = self.bounds.get();
        f64::from((f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.)).clamp(0., 1.)) * duration
    }
}

pub(super) fn input(value: &Value) -> Option<&Value> {
    let role = if value["draft"]["audio"]["operation"] == "separate" { "audio" } else { "video" };
    array(&value["inputs"]).iter().find(|i| i["role"] == role)
}

// 参考视频计入每项结果的秒数：各段时长合计后向上取整，与服务端 `referenceSeconds` 一致
pub(super) fn billed_seconds(lengths: impl IntoIterator<Item = f64>) -> i64 {
    (lengths.into_iter().sum::<f64>() - 1e-6).ceil().max(0.) as i64
}

impl Canvas {
    pub(super) fn can_edit_ranges(&self, edit: &Edit) -> bool {
        !self.read_only && (edit.kind == "draft" || (edit.kind == "generation" && self.owner())) && !self.in_run(&edit.key)
    }

    pub(super) fn movie(&self, value: &Value) -> Option<Movie> {
        self.clip(input(value)?)
    }

    fn clip(&self, input: &Value) -> Option<Movie> {
        let (_, out) = self.input_source(input)?;
        if !out["deletedAt"].is_null() || (out["status"].is_string() && out["status"] != "succeeded") {
            return None;
        }
        let file = [&out["video"], &out["file"], &out["audio"]].into_iter().filter_map(Value::as_str).find(|s| s.starts_with("/api/"))?;
        let id = out["id"].as_str().filter(|s| !s.is_empty())?;
        Some(Movie { id: id.to_owned(), file: file.to_owned() })
    }

    pub(super) fn awaiting_length(&self, value: &Value) -> bool {
        input(value).is_some_and(|input| self.awaiting_clip(input))
    }

    fn awaiting_clip(&self, input: &Value) -> bool {
        self.clip(input).is_some_and(|m| !self.inspector.ranges.lengths.contains_key(&m))
    }

    pub(super) fn media_length(&self, value: &Value) -> Option<f64> {
        self.clip_length(input(value)?)
    }

    fn clip_length(&self, input: &Value) -> Option<f64> {
        let (source, out) = self.input_source(input)?;
        let cached = self.clip(input).and_then(|m| self.inspector.ranges.lengths.get(&m).copied().flatten());
        if cached.is_some() {
            return cached;
        }
        if input["role"] == "video"
            && out["id"] == super::super::super::layout::output(source)["id"]
            && let Some(poster) = self.video_posters.get(source).filter(|p| p.seconds > 0.)
        {
            return Some(poster.seconds);
        }
        if self.awaiting_clip(input) {
            return None;
        }
        self.source_seconds(input)
    }

    // 型号按参考视频的时长计费时，草稿所连的参考视频
    fn timed_videos<'a>(&self, value: &'a Value, cx: &App) -> Vec<&'a Value> {
        let draft = &value["draft"];
        let inputs = &value["inputs"];
        let timed = draft["kind"] == "video"
            && draft["videoEdit"].is_null()
            && self
                .store
                .read(cx)
                .model(string(&draft["model"]))
                .is_some_and(|model| model.capabilities_of(Some(params::mode(draft, inputs))).video_seconds);
        array(inputs).iter().filter(|input| timed && input["role"] == "video").collect()
    }

    pub(super) fn reference_seconds(&self, value: &Value, cx: &App) -> Option<i64> {
        let lengths = self.timed_videos(value, cx).into_iter().map(|input| self.clip_length(input)).collect::<Option<Vec<_>>>()?;
        Some(billed_seconds(lengths))
    }

    // 计费所需的时长还缺少时返回是否正在读取，有一段读不出即为否
    pub(in crate::canvas::inspector) fn reading_length(&self, value: &Value, cx: &App) -> Option<bool> {
        let mut missing = self.timed_videos(value, cx).into_iter().filter(|input| self.clip_length(input).is_none()).peekable();
        missing.peek()?;
        Some(missing.all(|input| self.awaiting_clip(input)))
    }

    fn movie_source(&self, movie: &Movie, cx: &App) -> impl Future<Output = Source> + use<> {
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let id = movie.id.clone();
        let (url, headers) = self.client(cx).file_source(&movie.file);
        async move {
            let local = shotpoet_core::spawn(async move { workspace?.locate(&id, None).await.ok().flatten() }).await.ok().flatten();
            local.map(Source::path).unwrap_or_else(|| Source::url(url, headers))
        }
    }

    pub(in crate::canvas::inspector) fn probe_run_media(&mut self, ids: &[String], cx: &mut Context<Self>) {
        if !self.owner() || self.inspector.ranges.probing.is_some() {
            return;
        }
        let Some(movie) = ids.iter().find_map(|key| {
            let node = self.node(key)?;
            let draft = if node["kind"] == "generation" { &node["generation"] } else { &node["draft"] };
            if !matches!(string(&draft["kind"]), "audio" | "video") {
                return None;
            }
            self.needs_probe(&self.run_fields(node), cx)
        }) else {
            return;
        };
        self.probe_media(movie, cx);
    }

    fn needs_probe(&self, value: &Value, cx: &App) -> Option<Movie> {
        let draft = &value["draft"];
        let inputs = if draft["videoEdit"].is_object() || matches!(string(&draft["audio"]["operation"]), "dub" | "separate") {
            input(value).into_iter().collect()
        } else {
            self.timed_videos(value, cx)
        };
        let state = &self.inspector.ranges;
        inputs.into_iter().find_map(|input| {
            let movie = self.clip(input)?;
            (!state.lengths.contains_key(&movie)
                && state.current.as_ref().is_none_or(|s| s.movie != movie)
                && self.clip_length(input).is_none())
            .then_some(movie)
        })
    }

    fn probe_media(&mut self, movie: Movie, cx: &mut Context<Self>) {
        let source = self.movie_source(&movie, cx);
        self.inspector.ranges.probing = Some(cx.spawn(async move |this, cx| {
            let length =
                shotpoet_player::probe_async(source.await).await.ok().map(|info| info.duration).filter(|n| n.is_finite() && *n > 0.);
            let _ = this.update(cx, |this, cx| {
                this.inspector.ranges.probing = None;
                this.inspector.ranges.lengths.entry(movie).or_insert(length);
                cx.notify();
            });
        }));
    }

    pub(in crate::canvas::inspector) fn bind_video_ranges(&mut self, cx: &mut Context<Self>) {
        if self.owner()
            && self.inspector.ranges.probing.is_none()
            && let Some(edit) = self.inspector.active.as_ref().filter(|e| e.value["draft"]["videoEdit"].is_null())
            && let Some(movie) = self.needs_probe(&self.launch_fields(edit), cx)
        {
            self.probe_media(movie, cx);
        }
        let Some(edit) = self.inspector.active.as_ref().filter(|e| self.can_edit_ranges(e) && e.value["draft"]["videoEdit"].is_object())
        else {
            self.inspector.ranges.current = None;
            return;
        };
        let Some(movie) = self.movie(&self.launch_fields(edit)) else {
            self.inspector.ranges.current = None;
            return;
        };
        let editor = edit.editor.entity_id();
        let spec = &edit.value["draft"]["videoEdit"];
        // 队友切换了原片版本时，未保存的点位只属于此前显示的首帧
        if spec["operation"] == "erase"
            && !array(&spec["points"]).is_empty()
            && spec["points"] != edit.base["draft"]["videoEdit"]["points"]
            && edit.save_error.is_none()
            && self
                .inspector
                .ranges
                .current
                .as_ref()
                .is_some_and(|view| view.editor == editor && view.movie.id != movie.id && view.spec["points"] == spec["points"])
        {
            self.inspector.ranges.current = None;
            if let Some(edit) = self.inspector.active.as_mut() {
                remove(&mut edit.value["draft"]["videoEdit"], "points");
            }
            self.schedule_save(cx);
            return;
        }
        let model = &edit.value["draft"]["model"];
        let first = spec["at"].as_f64().or_else(|| spec["segments"][0]["start"].as_f64());
        if let Some(view) = self.inspector.ranges.current.as_mut().filter(|v| v.movie == movie && v.editor == editor) {
            let moved = view.spec["segments"] != spec["segments"] || view.spec["at"] != spec["at"];
            if view.spec["operation"] != spec["operation"] {
                view.frame_task = None;
                view.preview = None;
                view.preview_failed = false;
                view.keep = false;
            }
            if view.model != *model || view.spec != *spec || edit.save_error.is_some() {
                view.drag = None;
                view.spec = spec.clone();
                view.model = model.clone();
            }
            if spec["operation"] == "erase" {
                if view.decoder.is_some() && view.frame_task.is_none() && view.preview.is_none() && !view.preview_failed {
                    self.preview_range(0.001, cx);
                }
            } else if let Some(time) = first
                && view.decoder.is_some()
                && view.strip_task.is_none()
                && view.frames.is_empty()
            {
                self.load_video_strip(time, cx);
            } else if moved && let Some(time) = first {
                self.preview_range(time, cx);
            }
            return;
        }
        let source = self.movie_source(&movie, cx);
        let expected = movie.clone();
        let loading = cx.spawn(async move |this, cx| {
            let source = source.await;
            let decoder = shotpoet_player::spawn(move || Decoder::open(source)).await.ok();
            let length = decoder.as_ref().map(|d| d.info().duration).filter(|n| n.is_finite() && *n > 0.);
            let _ = this.update(cx, |this, cx| {
                let ranges = &mut this.inspector.ranges;
                let Some(view) = ranges.current.as_mut().filter(|s| s.editor == editor && s.movie == expected) else { return };
                view.loading = None;
                view.decoder = decoder;
                let key = view.movie.clone();
                if length.is_some() || !ranges.lengths.contains_key(&key) {
                    ranges.lengths.insert(key, length);
                }
                cx.notify();
            });
        });
        self.inspector.ranges.current = Some(Strip {
            movie,
            editor,
            spec: spec.clone(),
            model: model.clone(),
            loading: Some(loading),
            decoder: None,
            strip_task: None,
            frame_task: None,
            frames: vec![],
            preview: None,
            preview_aspect: 16. / 9.,
            preview_failed: false,
            keep: false,
            preview_time: first.unwrap_or(0.),
            bounds: BoundsCell::default(),
            handles: (0..segments::LIMIT * 2).map(|_| cx.focus_handle().tab_stop(true)).collect(),
            drag: None,
        });
    }

    fn load_video_strip(&mut self, time: f64, cx: &mut Context<Self>) {
        let Some(view) = self.inspector.ranges.current.as_mut() else { return };
        let Some(decoder) = view.decoder.clone() else { return };
        self.preview_range(time, cx);
        let Some(view) = self.inspector.ranges.current.as_mut() else { return };
        view.strip_task = Some(cx.spawn(async move |this, cx| {
            let result =
                shotpoet_player::spawn(move || decoder.filmstrip(10, 72).map(|frames| frames.iter().map(render_image).collect())).await;
            if let Ok(frames) = result {
                let _ = this.update(cx, |this, cx| {
                    if let Some(view) = this.inspector.ranges.current.as_mut() {
                        view.frames = frames;
                        cx.notify();
                    }
                });
            }
        }));
    }

    pub(super) fn preview_range(&mut self, time: f64, cx: &mut Context<Self>) {
        let Some(view) = self.inspector.ranges.current.as_mut() else { return };
        view.preview_time = time;
        let Some(decoder) = view.decoder.as_ref() else { return };
        let end = (decoder.info().duration - 0.001).max(0.);
        let editor = view.editor;
        let movie = view.movie.clone();
        let edge = if view.spec["operation"] == "erase" { 640 } else { 320 };
        let frame = decoder.request(time.min(end), Size::MaxEdge(edge));
        view.frame_task = Some(cx.spawn(async move |this, cx| {
            let preview = frame.await.ok().map(|frame| (frame.width.max(1) as f32 / frame.height.max(1) as f32, render_image(&frame)));
            let _ = this.update(cx, |this, cx| {
                let Some(view) =
                    this.inspector.ranges.current.as_mut().filter(|v| v.editor == editor && v.movie == movie && v.preview_time == time)
                else {
                    return;
                };
                view.frame_task = None;
                view.preview_failed = preview.is_none();
                if let Some((aspect, image)) = preview {
                    view.preview_aspect = aspect;
                    view.preview = Some(image);
                }
                cx.notify();
            });
        }));
    }

    pub(super) fn update_range_spec(&mut self, spec: Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        if !self.can_edit_ranges(edit)
            || self.selected.len() != 1
            || self.selected[0] != edit.key
            || edit.save_error.is_some()
            || !self.node(&edit.key).is_some_and(|n| edit.matches(n))
            || edit.value["draft"]["videoEdit"] == spec
        {
            return;
        }
        if let Some(view) = self.inspector.ranges.current.as_ref()
            && (view.editor != edit.editor.entity_id()
                || view.spec != edit.value["draft"]["videoEdit"]
                || self.movie(&self.launch_fields(edit)).as_ref() != Some(&view.movie))
        {
            return;
        }
        let mut value = edit.value.clone();
        value["draft"]["videoEdit"] = spec;
        self.normalize_draft(&mut value, cx);
        if let Some(view) = self.inspector.ranges.current.as_mut() {
            view.spec = value["draft"]["videoEdit"].clone();
        }
        self.set_parameters(value, false, false, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::billed_seconds;

    #[test]
    fn reference_seconds_round_up_once() {
        for (lengths, seconds) in [(&[2.4, 3.3][..], 6), (&[2.5, 2.5], 5), (&[5.0000004], 5), (&[5.04], 6), (&[0.2], 1), (&[], 0)] {
            assert_eq!(billed_seconds(lengths.iter().copied()), seconds, "{lengths:?}");
        }
    }
}
