//! 画布剪辑方案的读取、保存与粗剪

use super::*;
use shotpoet_core::api::library::{MediaKind, Upload};
use shotpoet_editor::{DEFAULT_SECONDS, SourceKind, item_length, round3, source_span};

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

    /// 整批画面接在主轨后，配音从本批画面的起点依次排开。主轨锁定时两类片段都从播放头开始
    pub(crate) fn append_canvas_clips(&mut self, queue: Vec<Material>, cx: &mut Context<Self>) {
        let (Some(board), Some(edit)) = (&self.board, self.current_edit_ref()) else { return };
        let mut timeline = edit.timeline.clone();
        let layout = self.current_layout(&timeline);
        let main = timeline.tracks.iter().position(|track| track.is_main() && track.locked != Some(true));
        let (visuals, audios): (Vec<_>, Vec<_>) = queue.into_iter().partition(|m| m.kind != MaterialKind::Audio);
        let mut selected = Vec::with_capacity(visuals.len() + audios.len());
        let mut audio_start = self.editing.playhead;
        if let Some(index) = main.filter(|_| !visuals.is_empty()) {
            audio_start = timeline.tracks[index]
                .items
                .last()
                .and_then(|item| layout.placements.get(&item.key))
                .map_or(0., |place| place.start + place.length);
        }
        for (batch, mut start) in [(visuals, self.editing.playhead), (audios, audio_start)] {
            for material in batch {
                let mut item = material.item;
                item.key = new_key();
                selected.push(item.key.clone());
                let kind = material.kind.track_kind();
                if let Some(index) = main.filter(|_| kind == TrackKind::Video) {
                    timeline.tracks[index].items.push(item);
                    continue;
                }
                item.start = Some(round3(start));
                let length = item_length(&item, board.source_of(&item).as_ref());
                let length = if length > 0. {
                    length
                } else if material.seconds > 0. {
                    material.seconds
                } else {
                    DEFAULT_SECONDS
                };
                place_in(&mut timeline.tracks, kind, item, length, &layout);
                start += length;
            }
        }
        if !selected.is_empty() && self.try_change(timeline, None, cx) {
            self.select_items(selected, cx);
        }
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

    /// 等本机保存完成，核对当前账户、识别报价和云端方案。取消对话框时不发起粗剪
    pub(crate) fn review_rough_cut(
        &mut self,
        offer: Option<(i64, i64)>,
        cx: &mut Context<Self>,
    ) -> impl Future<Output = Result<Edit, Error>> + 'static + use<> {
        let client = self.client.clone();
        let board = self.canvas_board.clone();
        let email = self.account.email.clone();
        let workspace = self.account.workspace.as_ref().map(|w| w.key.clone());
        let (send, receive) = futures::channel::oneshot::channel();
        self.ensure_canvas_edit(
            move |_, edit, _| {
                let _ = send.send(edit);
            },
            cx,
        );
        async move {
            let saved = receive.await.map_err(|_| Error::Server(t("canvasCuts.resolveFirst")))?;
            let board = board.ok_or(Error::WorkspaceGone)?;
            shotpoet_core::spawn(async move {
                let profile = client.profile().await?;
                let team = profile.workspace.as_ref();
                if client.is_canvas_guest() || profile.email != email || team.map(|w| &w.key) != workspace.as_ref() {
                    client.suspend_workspace();
                    return Err(Error::WorkspaceGone);
                }
                if let Some((rate, cost)) = offer {
                    let quote = client.edit_api(true).transcription_quote().await?;
                    if !quote.available || rate != quote.credits_per_minute {
                        return Err(Error::Server(t("canvasCuts.quoteChanged")));
                    }
                    if team.map_or(profile.credits, |w| w.credits) < cost {
                        return Err(Error::Server(t("common.notEnoughCredits")));
                    }
                    if team.is_some_and(|w| w.cap.is_some_and(|cap| cap.saturating_sub(w.used) < cost)) {
                        return Err(Error::Server(t("agent.cards.memberLimited")));
                    }
                    if quote.usable < cost {
                        return Err(Error::Server(t("agent.editing.transcribeLimited")));
                    }
                }
                let plans = client.canvas_edits(&board).await?;
                if !plans.iter().any(|p| p.edit.key == saved.key && p.edit.revision == saved.revision && p.edit.timeline == saved.timeline)
                {
                    return Err(Error::Status { status: 409, message: t("canvasCuts.review") });
                }
                Ok(saved)
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvas.cut.roughFailed"))))
        }
    }

    pub(crate) fn rough_cut(&mut self, saved: Edit, prompt: String, seconds: u32, dialogue: bool, cx: &mut Context<Self>) -> bool {
        if self.local_cuts()
            || self.canvas_board.is_none()
            || self.editing.roughing
            || self.client.workspace_gone()
            || self.editing.cuts.deleting.contains(&saved.key)
            || self.editing.held.contains_key(&saved.key)
            || !self.current_edit_ref().is_some_and(|e| e.key == saved.key && e.revision == saved.revision && e.timeline == saved.timeline)
        {
            self.notify_editing(t("canvasCuts.review"), false, cx);
            return false;
        }
        self.editing.roughing = true;
        self.editing.playing = false;
        cx.notify();
        let mut name = t_with("canvas.cut.roughName", &[("name", saved.name)]);
        if name.encode_utf16().count() > 80 {
            name.clear();
        }
        let epoch = self.epoch;
        let client = self.client.clone();
        let key = saved.key.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.rough_cut(&key, &name, &prompt, seconds, dialogue).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.roughing = false;
                if this.client.workspace_gone() {
                    cx.notify();
                    return;
                }
                if dialogue {
                    this.refresh_speech_credits(cx);
                }
                match result {
                    Ok(Ok(plan)) => {
                        let open = this.current_edit_ref().is_some_and(|edit| edit.key == saved.key && edit.timeline == saved.timeline);
                        let key = plan.edit.key.clone();
                        let name = plan.edit.name.clone();
                        if let Some(board) = this.board.as_mut()
                            && !board.edits.iter().any(|edit| edit.key == key)
                        {
                            board.edits.push(plan.edit);
                        }
                        if open {
                            this.choose_edit(&key, cx);
                        }
                        this.notify_editing(t_with("canvas.cut.roughDone", &[("name", name)]), true, cx);
                    }
                    Ok(Err(Error::Unauthorized)) => cx.emit(SessionExpired),
                    Ok(Err(error)) => this.failure(&error, "canvas.cut.roughFailed", cx),
                    Err(_) => this.notify_editing(t("canvas.cut.roughFailed"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
        true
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
