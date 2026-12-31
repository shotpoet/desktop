//! 画布剪辑方案的读取、保存与粗剪

use super::*;
use shotpoet_core::api::library::{MediaKind, Upload};
use shotpoet_editor::{DEFAULT_SECONDS, SourceKind, item_length, round3, source_span};

mod recovery;
pub(crate) use recovery::SaveIssue;

pub(super) const MAX_ITEMS: usize = 1000;
const MAX_TRACKS: usize = 10;

/// 从同名粗剪中取最小的空缺序号，保留编号所需的字符
fn rough_name(name: &str, used: &HashSet<&str>) -> String {
    let label = t_with("canvas.cut.roughName", &[("name", String::new()), ("number", String::new())]);
    let label = label.trim();
    let mut base = name.trim_end();
    while !label.is_empty() {
        let stem = base.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end();
        let Some(previous) = stem.strip_suffix(label) else { break };
        base = previous.trim_end();
    }
    if base.is_empty() {
        base = name;
    }
    let mut number = 1;
    loop {
        let suffix = t_with("canvas.cut.roughName", &[("name", String::new()), ("number", number.to_string())]);
        let mut length = suffix.encode_utf16().count();
        let prefix: String = base
            .chars()
            .take_while(|ch| {
                length += ch.len_utf16();
                length <= 80
            })
            .collect();
        let candidate = format!("{}{suffix}", prefix.trim_end());
        if !used.contains(candidate.as_str()) {
            return candidate;
        }
        number += 1;
    }
}

#[derive(Default)]
pub(super) struct Cuts {
    read: u64,
    reading: bool,
    pub(super) opening: Option<String>,
    finding: bool,
    searched: HashSet<String>,
    pub(super) file: Option<local::LocalFile>,
    pub(super) pending: HashMap<String, String>,
    pub(super) written: HashSet<String>,
    pub(super) paused: HashSet<String>,
    pub(super) marking: HashSet<String>,
    pub(super) erasing: HashSet<jobs::Clip>,
    pub(super) loading_erasures: bool,
    pub(super) erasures_loaded: bool,
    pub(super) saved: HashMap<String, Edit>,
    pub(super) blocked: HashMap<String, SaveIssue>,
    pub(super) deleting: HashSet<String>,
}

// 每套方案单独解析素材，转场重叠时间只计算一次
pub(super) fn cut_seconds(board: &Board, timeline: &Timeline) -> Option<f64> {
    let mut sources = HashMap::new();
    for item in timeline.tracks.iter().flat_map(|track| &track.items) {
        let Some(id) = item.upload.as_ref() else { continue };
        let source = board.source_of(item);
        if item.source_out.unwrap_or_default() == 0. && !source.as_ref().is_some_and(|s| s.kind == SourceKind::Image || s.duration > 0.) {
            return None;
        }
        if let Some(source) = source {
            sources.insert(id.as_str(), source);
        }
    }
    Some(layout_timeline(timeline, |item| sources.get(item.upload.as_deref()?)).duration)
}

fn item_count(timeline: &Timeline) -> usize {
    timeline.tracks.iter().map(|track| track.items.len()).sum()
}

// 远端改名与删除请求不接受版本号，提交前重读方案
async fn read_cut(client: &Client, board: &str, key: &str) -> Result<EditPlan, Error> {
    client
        .canvas_edits(board)
        .await?
        .into_iter()
        .find(|plan| plan.edit.key == key)
        .ok_or_else(|| Error::Status { status: 409, message: t("canvasCuts.review") })
}

pub(super) async fn check_cut_version(client: &Client, board: &str, key: &str, revision: Option<i64>) -> Result<(), Error> {
    if read_cut(client, board, key).await?.edit.revision == revision {
        Ok(())
    } else {
        Err(Error::Status { status: 409, message: t("canvasCuts.review") })
    }
}

pub(super) async fn rename_cut(client: &Client, board: &str, edit: &Edit, name: &str) -> Result<EditPlan, Error> {
    let current = read_cut(client, board, &edit.key).await?;
    if current.edit.name == name {
        return Ok(current);
    }
    if current.edit.name != edit.name {
        return Err(Error::Status { status: 409, message: t("canvas.history.renameConflict") });
    }
    if current.edit.revision != edit.revision {
        return Err(Error::Status { status: 409, message: t("canvasCuts.review") });
    }
    let result = client.edit_api(true).rename_edit(&edit.key, name).await;
    if matches!(result, Err(Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500..=599, .. })) {
        if let Ok(saved) = read_cut(client, board, &edit.key).await
            && saved.edit.name == name
        {
            return Ok(saved);
        }
        return Err(Error::Server(t("canvasCollab.renameUnconfirmed")));
    }
    result
}

impl AppStore {
    // 节点标题与剪辑台名称共用同一套保存顺序。改名期间的时间线修改留到收到新版本后再写
    pub(super) fn hold_cut_name(&mut self, id: &str, edit: &Edit) {
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        saver.in_flight = true;
        saver.dirty = false;
        self.editing.cuts.saved.insert(id.to_owned(), edit.clone());
        self.editing.held.insert(id.to_owned(), (edit.timeline.clone(), edit.revision));
    }

    pub(super) fn release_cut_name(&mut self, id: &str, cx: &mut Context<Self>) {
        let saver = self.editing.savers.entry(id.to_owned()).or_default();
        saver.in_flight = false;
        if saver.dirty {
            self.flush(id, cx);
        } else {
            self.editing.held.remove(id);
            self.editing.cuts.saved.remove(id);
            for done in std::mem::take(&mut saver.waiters) {
                done(self, None, cx);
            }
        }
        cx.notify();
    }

    /// 等目标方案已有的修改保存完。未打开的方案没有本机时间线，直接按画布节点核对
    pub(crate) fn queue_cut_name(&mut self, id: &str, cx: &mut Context<Self>) -> Option<futures::channel::oneshot::Receiver<Edit>> {
        let edit = self.board.as_ref()?.edits.iter().find(|edit| edit.key == id)?.clone();
        let (send, ready) = futures::channel::oneshot::channel();
        if self.editing.cuts.blocked.contains_key(id)
            || self.editing.cuts.deleting.contains(id)
            || self.editing.savers.get(id).is_some_and(|saver| saver.failures > 0)
        {
            return Some(ready);
        }
        self.after_cut_saved(
            edit,
            move |this, saved, cx| {
                let id = &saved.key;
                if this.editing.held.contains_key(id) || this.editing.cuts.deleting.contains(id) || send.is_canceled() {
                    return;
                }
                this.hold_cut_name(id, &saved);
                let _ = send.send(saved);
                cx.notify();
            },
            cx,
        );
        Some(ready)
    }

    /// 仅改名时版本递增一次。期间队友也写过的方案按原版本继续核对本机修改
    pub(crate) fn finish_cut_name(&mut self, mut edit: Edit, reply: Option<(&str, i64)>, cx: &mut Context<Self>) {
        let id = edit.key.clone();
        if let Some((name, revision)) = reply
            && edit.revision.and_then(|previous| previous.checked_add(1)) == Some(revision)
        {
            edit.name = name.to_owned();
            edit.revision = Some(revision);
            self.finish_save(&id, Ok(EditPlan { edit, transcription: None }), cx);
        } else {
            self.release_cut_name(&id, cx);
        }
    }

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

    pub(crate) fn open_canvas_cut(&mut self, key: String, cx: &mut Context<Self>) {
        self.editing.cuts.opening = None;
        if self.board.as_ref().is_some_and(|b| b.edits.iter().any(|e| e.key == key)) {
            if self.current_edit_ref().is_none_or(|e| e.key != key) {
                self.choose_edit(&key, cx);
            }
        } else {
            self.editing.cuts.opening = Some(key);
            self.refresh_canvas_cuts(cx);
        }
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
        let opening = self.editing.cuts.opening.clone();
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
                // 读取期间新收到的跳转可能指向队友刚创建的方案
                let late_open = this
                    .editing
                    .cuts
                    .opening
                    .as_ref()
                    .is_some_and(|key| Some(key) != opening.as_ref() && !plans.iter().any(|plan| &plan.edit.key == key));
                if late_open || before != this.cut_versions() {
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
                state.cuts.paused.retain(|key| state.cuts.pending.values().any(|job| job == key));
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
                        created_at: None,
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
                state.cut_name_drafts.retain(|id, name| board.edits.iter().any(|edit| edit_id(edit) == *id && edit.name != *name));
                let missing = state.cuts.opening.take().is_some_and(|id| {
                    if board.edits.iter().any(|e| e.key == id) {
                        state.chosen.insert(String::new(), id);
                        false
                    } else {
                        true
                    }
                });
                state.cuts_ready = true;
                if missing {
                    this.notify_editing(t("canvas.cut.gone"), false, cx);
                }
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
                this.resume_erasures(cx);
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
        self.after_cut_saved(
            edit,
            move |this, saved, cx| {
                if this.current_edit_ref().is_some_and(|current| current.key == saved.key) {
                    done(this, saved, cx);
                }
            },
            cx,
        );
    }

    /// 等指定方案保存完，操作对象不随当前时间线切换
    pub(super) fn after_cut_saved(
        &mut self,
        edit: Edit,
        done: impl FnOnce(&mut Self, Edit, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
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
            if let Some(saved) = saved {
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
        let review = review::Review::new(self);
        let (send, receive) = futures::channel::oneshot::channel();
        self.ensure_canvas_edit(
            move |_, edit, _| {
                let _ = send.send(edit);
            },
            cx,
        );
        async move {
            let saved = receive.await.map_err(|_| Error::Server(t("canvasCuts.resolveFirst")))?;
            let review = review.ok_or(Error::WorkspaceGone)?;
            shotpoet_core::spawn(async move {
                review.check(&saved, offer, false).await?;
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
        let used = self.board.iter().flat_map(|board| &board.edits).map(|edit| edit.name.as_str()).collect();
        let name = rough_name(&saved.name, &used);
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
                    Ok(Ok((plan, origins))) => {
                        let open = this.current_edit_ref().is_some_and(|edit| edit.key == saved.key && edit.timeline == saved.timeline);
                        let key = plan.edit.key.clone();
                        let name = plan.edit.name.clone();
                        let comparison = this.board.as_ref().and_then(|board| rough::Comparison::new(board, &saved, &plan.edit, &origins));
                        if let Some(board) = this.board.as_mut()
                            && !board.edits.iter().any(|edit| edit.key == key)
                        {
                            board.edits.push(plan.edit);
                        }
                        if open {
                            this.choose_edit(&key, cx);
                        }
                        if let Some(comparison) = comparison {
                            this.editing.comparisons.push(comparison);
                            if open && this.rough_comparison().is_some() {
                                cx.emit(rough::Compare);
                            }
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
        let mut ids: std::collections::HashMap<_, _> =
            board.uploads.iter().enumerate().map(|(i, upload)| (upload.output.id.clone(), i)).collect();
        for upload in uploads {
            let output = &upload.output;
            if let Some(&index) = ids.get(&output.id) {
                let saved = &mut board.uploads[index].output;
                if saved.label.is_empty() {
                    saved.label.clone_from(&output.label);
                }
                if saved.title.is_empty() {
                    saved.title.clone_from(&output.title);
                }
                continue;
            }
            ids.insert(output.id.clone(), board.uploads.len());
            let kind = match output.kind {
                MediaKind::Audio => "audio",
                MediaKind::Image => "image",
                MediaKind::Video => "video",
            };
            board.uploads.push(shotpoet_core::agent::Upload {
                title: upload.title.clone(),
                output: shotpoet_core::agent::Output {
                    id: output.id.clone(),
                    title: output.title.clone(),
                    label: output.label.clone(),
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
                    ai_generated: upload.ai_generated == Some(true),
                    ..Default::default()
                },
            });
        }
        self.rebuild_sources();
    }
}
