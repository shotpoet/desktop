//! 画布剪辑方案的读取、保存与粗剪

use super::*;
use shotpoet_core::api::library::{MediaKind, Upload};
use shotpoet_editor::{SourceKind, source_span};

mod recovery;
pub(crate) use recovery::SaveIssue;

pub(super) const MAX_ITEMS: usize = 1000;
const MAX_TRACKS: usize = 10;

#[derive(Default)]
pub(super) struct Cuts {
    read: u64,
    reading: bool,
    finding: bool,
    searched: HashSet<String>,
    pub(super) file: Option<local::LocalFile>,
    pub(super) pending: HashMap<String, String>,
    pub(super) written: HashSet<String>,
    pub(super) saved: HashMap<String, Edit>,
    pub(super) blocked: HashMap<String, SaveIssue>,
    pub(super) deleting: HashSet<String>,
}

fn item_count(timeline: &Timeline) -> usize {
    timeline.tracks.iter().map(|track| track.items.len()).sum()
}

// 远端改名与删除请求不接受版本号，提交前重读方案
pub(super) async fn check_cut_version(client: &Client, board: &str, key: &str, revision: Option<i64>) -> Result<(), Error> {
    let edits = client.canvas_edits(board).await?;
    if edits.iter().any(|plan| plan.edit.key == key && plan.edit.revision == revision) {
        Ok(())
    } else {
        Err(Error::Status { status: 409, message: t("canvasCuts.review") })
    }
}

impl AppStore {
    pub(super) fn timeline_fits(&mut self, previous: &Timeline, next: &Timeline, cx: &mut Context<Self>) -> bool {
        if self.canvas_board.is_none() {
            return true;
        }

        let (key, limit) = if next.tracks.len() > MAX_TRACKS.max(previous.tracks.len()) {
            ("agent.editing.trackLimit", MAX_TRACKS)
        } else if item_count(next) > MAX_ITEMS.max(item_count(previous)) {
            ("agent.editing.clipLimit", MAX_ITEMS)
        } else {
            return true;
        };

        self.notify_editing(t_with(key, &[("count", limit.to_string())]), false, cx);
        false
    }

    fn cut_versions(&self) -> Vec<(String, Option<i64>)> {
        self.board.iter().flat_map(|board| &board.edits).map(|edit| (edit_id(edit), edit.revision)).collect()
    }

    pub(crate) fn refresh_canvas_cuts(&mut self, cx: &mut Context<Self>) {
        if !self.editing.cuts.reading {
            self.edit_reload_board(cx);
        }
    }

    pub(super) fn load_canvas_cuts(&mut self, board: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let file = self.editing.cuts.file.clone();
        let epoch = self.epoch;
        self.editing.cuts.read += 1;
        self.editing.cuts.reading = true;
        let read = self.editing.cuts.read;
        self.editing.cuts_failed = false;
        let before = self.cut_versions();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result =
                shotpoet_core::spawn(
                    async move { if let Some(file) = file { file.list().await } else { client.canvas_edits(&board).await } },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || this.editing.cuts.read != read {
                    return;
                }
                this.editing.cuts.reading = false;
                let Ok(Ok(plans)) = result else {
                    this.editing.cuts_failed = true;
                    if matches!(result, Ok(Err(Error::Unauthorized))) {
                        cx.emit(SessionExpired);
                    }
                    cx.notify();
                    return;
                };
                // 请求期间本地保存或删除了方案时，读取的结果可能已过期
                if before != this.cut_versions() {
                    this.edit_reload_board(cx);
                    return;
                }

                let previous = this.current_edit_ref().map(edit_id);
                let Some(board) = this.board.as_mut() else { return };
                let state = &mut this.editing;
                state.cuts.pending.clear();
                let mut edits = Vec::with_capacity(plans.len());
                for plan in plans {
                    if let Some(job) = plan.transcription {
                        state.cuts.pending.insert(plan.edit.key.clone(), job.key);
                    }
                    if state.held.contains_key(&edit_id(&plan.edit)) {
                        state.cuts.saved.insert(edit_id(&plan.edit), plan.edit.clone());
                    }
                    edits.push(plan.edit);
                }
                // 其他成员新建或删除了方案时，本机仍在保存的方案继续留在列表中
                for local in &board.edits {
                    let id = edit_id(local);
                    if state.held.contains_key(&id) && !edits.iter().any(|edit| edit_id(edit) == id) {
                        if !local.key.is_empty() {
                            state.cuts.saved.remove(&id);
                        }
                        edits.push(local.clone());
                    }
                }
                if edits.is_empty() {
                    edits.push(Edit {
                        key: String::new(),
                        name: String::new(),
                        episode: String::new(),
                        revision: None,
                        timeline: empty_timeline(),
                    });
                }
                if let Some(id) = previous.as_ref()
                    && edits.iter().any(|edit| edit_id(edit) == *id)
                {
                    state.chosen.insert(String::new(), id.clone());
                }
                board.edits = edits;
                state.cuts_ready = true;
                this.restore_held_edits();
                this.rebuild_sources();
                this.find_cut_files(false, cx);
                this.load_audios(cx);
                this.prefetch_clip_images(cx);
                this.place_pending_material(cx);
                if previous.is_some() && previous != this.current_edit_ref().map(edit_id) {
                    this.editing_reset_view(cx);
                }
                this.resume_transcription(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn current_edit_needs_save(&self) -> bool {
        self.current_edit_ref().is_some_and(|edit| edit.key.is_empty() || self.editing.held.contains_key(&edit_id(edit)))
    }

    pub(crate) fn find_cut_files(&mut self, retry: bool, cx: &mut Context<Self>) {
        if self.canvas_board.is_none() || self.editing.cuts.finding {
            return;
        }
        let Some(board) = self.board.as_ref() else { return };
        let loaded: HashSet<_> = board.uploads.iter().map(|upload| upload.output.id.as_str()).collect();
        let cuts = &mut self.editing.cuts;
        let wanted: HashSet<_> = board
            .edits
            .iter()
            .flat_map(|edit| &edit.timeline.tracks)
            .flat_map(|track| &track.items)
            .filter_map(|item| item.upload.as_ref())
            .filter(|id| !loaded.contains(id.as_str()) && (retry || !cuts.searched.contains(*id)))
            .cloned()
            .collect();
        if wanted.is_empty() {
            return;
        }
        cuts.finding = true;
        cuts.searched.extend(wanted.iter().cloned());
        self.editing.audios_loaded = false;
        self.load_audios(cx);
        let client = self.client.clone();
        let epoch = self.epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let mut records = client.get::<serde_json::Value>("/api/generations").await?;
                if let Some(rows) = records.as_array_mut() {
                    rows.retain(|record| {
                        record["outputs"]
                            .as_array()
                            .is_some_and(|files| files.iter().any(|out| out["id"].as_str().is_some_and(|id| wanted.contains(id))))
                    });
                }
                Ok::<_, Error>(records)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.cuts.finding = false;
                match result {
                    Ok(Ok(records)) => this.merge_cut_records(&records, cx),
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    _ => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 保存后继续当前方案上的操作，切换到其他方案时取消尚未开始的操作
    pub fn ensure_canvas_edit(&mut self, done: impl FnOnce(&mut Self, Edit, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        let Some(edit) = self.current_edit() else {
            let message = if self.canvas_board.is_some() { "canvas.cut.loadFailed" } else { "agent.editing.saveFailed" };
            self.notify_editing(t(message), false, cx);
            return;
        };
        let id = edit_id(&edit);
        if self.editing.cuts.blocked.contains_key(&id) || self.editing.cuts.deleting.contains(&id) {
            self.notify_editing(t("canvasCuts.resolveFirst"), false, cx);
            return;
        }
        if !edit.key.is_empty() && !self.editing.held.contains_key(&id) {
            done(self, edit, cx);
            return;
        }
        self.editing.held.entry(id.clone()).or_insert((edit.timeline, edit.revision));
        let saver = self.editing.savers.entry(id.clone()).or_default();
        saver.waiters.push(Box::new(move |this, saved, cx| {
            if let Some(saved) = saved
                && this.current_edit().is_some_and(|current| current.key == saved.key)
            {
                done(this, saved, cx);
            }
        }));
        self.flush(&id, cx);
    }

    pub(super) fn retry_canvas_save(&mut self, id: &str, error: &Error, cx: &mut Context<Self>) -> bool {
        if self.canvas_board.is_none() {
            return false;
        }
        let retry_after = match error {
            Error::Server(_) if self.local_cuts() => None,
            Error::Network(_) | Error::Status { status: 408 | 500..=599, .. } => None,
            Error::RateLimited { retry_after, .. } => *retry_after,
            _ => return false,
        };
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        saver.failures = (saver.failures + 1).min(5);
        let seconds = retry_after.unwrap_or(1 << saver.failures).clamp(1, 300);
        if saver.failures == 1 {
            self.failure(error, "agent.editing.saveFailed", cx);
        }
        self.save_after(id, Duration::from_secs(seconds), cx);
        cx.notify();
        true
    }

    /// 可用主轨片段数、视频素材的取用总秒数与最长一条原视频的秒数
    pub fn rough_footage(&self) -> (usize, f64, f64) {
        let Some(edit) = self.current_edit_ref() else { return (0, 0.0, 0.0) };
        let mut clips = 0;
        let mut seconds = 0.0;
        let mut longest = 0.0_f64;
        for item in edit.timeline.main_track().into_iter().flat_map(|track| &track.items) {
            let Some(source) = item.upload.as_ref().and_then(|_| self.sources.get(&item.key)) else { continue };
            clips += 1;
            if source.kind == SourceKind::Video {
                let (start, end) = source_span(item, Some(source));
                seconds += end - start;
                longest = longest.max(source.duration);
            }
        }
        (clips, seconds, longest)
    }

    pub fn rough_cut(&mut self, prompt: String, seconds: u32, dialogue: bool, cx: &mut Context<Self>) {
        if self.local_cuts() || self.canvas_board.is_none() || self.editing.roughing || self.rough_footage().0 == 0 {
            return;
        }
        self.ensure_canvas_edit(
            move |this, saved, cx| {
                if this.editing.roughing {
                    return;
                }
                this.editing.roughing = true;
                this.editing.playing = false;
                cx.notify();

                let mut name = t_with("canvas.cut.roughName", &[("name", saved.name)]);
                if name.encode_utf16().count() > 80 {
                    name.clear();
                }

                let epoch = this.epoch;
                let client = this.client.clone();
                let key = saved.key.clone();
                cx.spawn(async move |this, cx| {
                    let result = shotpoet_core::spawn(async move { client.rough_cut(&key, &name, &prompt, seconds, dialogue).await }).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.epoch != epoch {
                            return;
                        }
                        this.editing.roughing = false;
                        if dialogue {
                            this.refresh_speech_credits(cx);
                        }
                        match result {
                            Ok(Ok(plan)) => {
                                let open = this.current_edit().is_some_and(|edit| edit.key == saved.key);
                                let key = plan.edit.key.clone();
                                let name = plan.edit.name.clone();
                                if let Some(board) = this.board.as_mut() {
                                    board.edits.retain(|edit| edit.key != key);
                                    board.edits.push(plan.edit);
                                }
                                this.rebuild_sources();
                                this.prefetch_clip_images(cx);
                                if open {
                                    this.choose_edit(&key, cx);
                                }
                                this.notify_editing(t_with("canvas.cut.roughDone", &[("name", name)]), true, cx);
                            }
                            Ok(Err(error)) => this.failure(&error, "canvas.cut.roughFailed", cx),
                            Err(_) => this.notify_editing(t("canvas.cut.roughFailed"), false, cx),
                        }
                        cx.notify();
                    });
                })
                .detach();
            },
            cx,
        );
    }

    pub(super) fn add_canvas_uploads(&mut self, uploads: &[Upload]) {
        if self.canvas_board.is_none() {
            return;
        }
        let Some(board) = self.board.as_mut() else { return };
        let mut ids: HashSet<_> = board.uploads.iter().map(|upload| upload.output.id.clone()).collect();
        for upload in uploads {
            let output = &upload.output;
            if !ids.insert(output.id.clone()) {
                continue;
            }
            let kind = match output.kind {
                MediaKind::Audio => "audio",
                MediaKind::Image => "image",
                MediaKind::Video => "video",
            };
            board.uploads.push(shotpoet_core::agent::Upload {
                title: upload.title.clone(),
                output: shotpoet_core::agent::Output {
                    id: output.id.clone(),
                    kind: kind.into(),
                    status: output.status.clone(),
                    image: output.image.clone(),
                    file: output.file.clone(),
                    video: output.video.clone(),
                    storage_bytes: output.storage_bytes,
                    width: output.width,
                    height: output.height,
                    duration: output.duration as f64,
                    location: output.location.clone(),
                    ..Default::default()
                },
            });
        }
        self.rebuild_sources();
    }
}
