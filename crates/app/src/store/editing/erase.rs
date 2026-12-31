//! 画布时间线的字幕擦除任务。恢复时只查询已受理的生成，写回前核对最新方案和原片

use super::*;
use crate::stages::editing::erase::Request;
use jobs::{Clip, Erase, Jobs};
use review::{Review, changed};
use shotpoet_core::agent::{Output, Upload};
use shotpoet_core::api::canvas::erase::{EraseQuote, Erasure};
use shotpoet_editor::find_item;

impl Clip {
    fn target(&self, edit: &Edit) -> bool {
        let Some((index, item)) = find_item(&edit.timeline, &self.item) else { return false };
        let track = &edit.timeline.tracks[index];
        edit.key == self.edit && track.kind == TrackKind::Video && track.locked != Some(true) && item.upload.as_ref() == Some(&self.from)
    }
}

fn erase_error(precise: bool) -> &'static str {
    if precise { "errors.generation.preciseFailed" } else { "errors.generation.eraseFailed" }
}

impl AppStore {
    pub(super) fn load_erase_quote(&self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(quote)) = shotpoet_core::spawn(async move { client.erase_quote().await }).await {
                let _ = this.update(cx, |this, cx| {
                    if this.epoch == epoch && this.editing.erase_quote.is_none() && !this.client.workspace_gone() {
                        this.editing.erase_quote = Some(quote);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    pub(crate) fn refresh_clip_review(&mut self, cx: &mut Context<Self>) {
        self.refresh_speech_credits(cx);
        self.refresh_canvas_cuts(cx);
    }

    pub(crate) fn clip_video(&self, item: &Item) -> Option<String> {
        let upload = item.upload.as_ref()?;
        let out = &self.board.as_ref()?.uploads.iter().find(|u| &u.output.id == upload)?.output;
        if out.deleted_at.is_some() || out.kind != "video" {
            return None;
        }
        let source = if out.location.as_deref() == Some("local") {
            out.cloud_file.as_ref()?
        } else {
            [&out.video, &out.file, &out.cloud_file].into_iter().find_map(|v| v.as_ref().filter(|s| !s.is_empty()))?
        };
        self.client.media_path(source)?;
        Some(source.clone())
    }

    pub(crate) fn erasing_clip(&self, item: &Item) -> bool {
        let Some(edit) = self.current_edit_ref() else { return false };
        self.editing.cuts.erasing.iter().any(|c| c.edit == edit.key && c.item == item.key && item.upload.as_ref() == Some(&c.from))
    }

    fn erase_target(&self, expected: &Edit, item: &Item, video: &str) -> Option<Clip> {
        let id = &expected.key;
        let saved = self.current_edit_ref()?;
        let cuts = &self.editing.cuts;
        if self.canvas_board.is_none()
            || !cuts.erasures_loaded
            || !self.media_files().active()
            || saved.key != *id
            || expected.revision != saved.revision
            || saved.timeline != expected.timeline
            || self.editing.held.contains_key(id)
            || cuts.deleting.contains(id)
            || cuts.blocked.contains_key(id)
            || self.erasing_clip(item)
            || self.clip_video(item)?.as_str() != video
        {
            return None;
        }
        let clip = Clip { edit: id.clone(), item: item.key.clone(), from: item.upload.clone()? };
        clip.target(saved).then_some(clip)
    }

    pub(crate) fn review_erasure(
        &self,
        edit: &Edit,
        item: &Item,
        video: &str,
        cost: i64,
    ) -> Option<tokio::task::JoinHandle<Result<EraseQuote, Error>>> {
        let clip = self.erase_target(edit, item, video)?;
        let jobs = Jobs::new(self)?;
        let review = Review::new(self)?;
        let client = self.client.clone();
        let saved = edit.clone();
        Some(shotpoet_core::spawn(async move {
            if jobs.erasures().await.iter().any(|task| task.clip == clip) {
                return Err(changed());
            }
            let profile = review.profile().await?;
            Review::funds(&profile, cost)?;
            let quote = client.erase_quote().await?;
            let plan = review.plan(&saved.key).await?;
            if plan.edit.revision != saved.revision || plan.edit.timeline != saved.timeline {
                return Err(changed());
            }
            Ok(quote)
        }))
    }

    pub(crate) fn erase_clip(&mut self, edit: &Edit, item: &Item, video: &str, request: Request, cx: &mut Context<Self>) -> bool {
        let Some(clip) = self.erase_target(edit, item, video) else { return false };
        let Some(jobs) = Jobs::new(self) else { return false };
        let client = self.client.clone();
        let epoch = self.epoch;
        let video = video.to_owned();
        let precise = request.precise;
        self.editing.cuts.erasing.insert(clip.clone());
        self.editing.submitting_erasures += 1;
        self.notify_editing(t("common.erase.replacing"), true, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let target = clip.clone();
            let reply = shotpoet_core::spawn(async move {
                let reply = client.erase_subtitles(&video, &request.boxes, precise, &request.ranges).await?;
                let key = reply.generation.key.clone();
                if key.is_empty() {
                    return Err(Error::Server(String::new()));
                }
                let job = Erase { clip: target, key, precise };
                jobs.save_erasure(job.clone()).await;
                Ok((job, reply))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.submitting_erasures -= 1;
                if !this.media_files().active() {
                    return;
                }
                match reply {
                    Ok((job, reply)) => {
                        if let (Some(local), Some(board)) = (&this.local, &this.board) {
                            local.saver.canvas_result(&board.project.name, &job.key);
                        }
                        this.watch_erasure(job, Some(reply), cx);
                    }
                    Err(error) => {
                        this.editing.cuts.erasing.remove(&clip);
                        this.failure(&error, erase_error(precise), cx);
                    }
                }
                this.refresh_speech_credits(cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    pub(super) fn resume_erasures(&mut self, cx: &mut Context<Self>) {
        let Some(jobs) = Jobs::new(self) else { return };
        if self.editing.cuts.erasures_loaded || self.editing.cuts.loading_erasures {
            return;
        }
        self.editing.cuts.loading_erasures = true;
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let rows = shotpoet_core::spawn(jobs.erasures()).await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || this.client.workspace_gone() {
                    return;
                }
                this.editing.cuts.loading_erasures = false;
                this.editing.cuts.erasures_loaded = true;
                for row in rows {
                    if !this.board.as_ref().is_some_and(|board| board.edits.iter().any(|e| row.clip.target(e))) {
                        this.forget_erasure(row);
                    } else if this.editing.cuts.erasing.insert(row.clip.clone()) {
                        this.watch_erasure(row, None, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn forget_erasure(&mut self, job: Erase) {
        self.editing.cuts.erasing.remove(&job.clip);
        if let Some(jobs) = Jobs::new(self) {
            drop(shotpoet_core::spawn(jobs.forget_erasure(job.key)));
        }
    }

    fn watch_erasure(&mut self, job: Erase, first: Option<Erasure>, cx: &mut Context<Self>) {
        let Some(review) = Review::new(self) else { return };
        let client = self.client.clone();
        let files = self.media_files();
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let mut delay = 0;
            let mut initial = first;
            let result = loop {
                if delay > 0 {
                    cx.background_executor().timer(Duration::from_secs(delay)).await;
                }
                if !files.active()
                    || !this.update(cx, |this, _| this.epoch == epoch && this.editing.cuts.erasing.contains(&job.clip)).unwrap_or(false)
                {
                    return;
                }
                let poll = client.clone();
                let key = job.key.clone();
                let source = job.clip.edit.clone();
                let check = review.clone();
                let start = initial.take();
                let status = shotpoet_core::spawn(async move {
                    let response = match start {
                        Some(response) => response,
                        None => poll.erasure_status(&key).await?,
                    };
                    if response.generation.key != key {
                        return Err(changed());
                    }
                    let Some(mut output) = response.generation.outputs.into_iter().next() else { return Err(Error::Server(String::new())) };
                    if output.deleted_at.is_some()
                        || matches!(output.status.as_str(), "failed" | "cancelled")
                        || output.error.as_ref().is_some_and(|s| !s.is_empty())
                    {
                        return Err(Error::Server(output.error.unwrap_or_default()));
                    }
                    if output.status != "succeeded" {
                        return Ok(None);
                    }
                    let material = crate::store::material_of_output(&output);
                    if output.id.is_empty()
                        || output.kind != "video"
                        || material.is_none_or(|asset| !asset.file.is_empty() && poll.media_path(&asset.file).is_none())
                    {
                        return Err(Error::Server(String::new()));
                    }
                    if output.duration <= 0. {
                        output.duration = response.generation.duration;
                    }
                    let saved = check.plan(&source).await?.edit;
                    Ok(Some((output, saved)))
                })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())));
                delay = match status {
                    Ok(Some(value)) => {
                        // 同一方案的另一个片段正在保存时，等版本号更新后再核对
                        let saving = this
                            .update(cx, |this, _| this.editing.savers.get(&job.clip.edit).is_some_and(|s| s.in_flight))
                            .unwrap_or(false);
                        if !saving {
                            break Ok(value);
                        }
                        1
                    }
                    Ok(None) => 2,
                    Err(Error::RateLimited { retry_after, .. }) => retry_after.unwrap_or(10).clamp(1, 300),
                    Err(Error::Network(_) | Error::Status { status: 500..=599, .. }) => (delay * 2).clamp(2, 30),
                    Err(error) => break Err(error),
                };
            };
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || !files.active() {
                    return;
                }
                match result {
                    Ok((output, saved)) => {
                        if !this.replace_erased_clip(&job, saved, output, cx) {
                            this.forget_erasure(job);
                            this.notify_editing(t("canvasCuts.eraseChanged"), false, cx);
                            this.refresh_canvas_cuts(cx);
                        }
                    }
                    Err(error) => {
                        if matches!(error, Error::Unauthorized) {
                            cx.emit(SessionExpired)
                        }
                        this.failure(&error, erase_error(job.precise), cx);
                        this.forget_erasure(job);
                    }
                }
                this.refresh_speech_credits(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn replace_erased_clip(&mut self, job: &Erase, saved: Edit, mut output: Output, cx: &mut Context<Self>) -> bool {
        let id = &job.clip.edit;
        let Some(board) = self.board.as_mut() else { return false };
        let Some(edit) = board.edits.iter_mut().find(|e| e.key == *id) else { return false };
        if self.editing.cuts.blocked.contains_key(id)
            || self.editing.cuts.deleting.contains(id)
            || !job.clip.target(&saved)
            || !job.clip.target(edit)
        {
            return false;
        }
        if saved.revision > edit.revision {
            if self.editing.held.contains_key(id) {
                return false;
            }
            *edit = saved;
            self.editing.histories.remove(id);
        }
        let mut timeline = edit.timeline.clone();
        let Some(clip) = timeline.tracks.iter_mut().flat_map(|t| &mut t.items).find(|i| i.key == job.clip.item) else { return false };
        clip.upload = Some(output.id.clone());
        clip.media = None;
        clip.board_node = None;
        clip.version = None;
        clip.output_index = None;
        if output.file.is_none() {
            output.file = output.video.clone();
        }
        output.ai_generated = true;
        let history = self.editing.histories.entry(id.clone()).or_insert_with(|| History::new(edit.revision));
        history.past.push(edit.timeline.clone());
        if history.past.len() > HISTORY_LIMIT {
            history.past.remove(0);
        }
        history.future.clear();
        history.tag = None;
        let title = board.uploads.iter().find(|u| u.output.id == job.clip.from).map_or_else(String::new, |u| u.title.clone());
        board.uploads.retain(|u| u.output.id != output.id);
        let replacement = output.id.clone();
        board.uploads.push(Upload { title, output });
        self.apply_timeline(id, timeline, cx);
        let task = job.clone();
        self.editing.savers.entry(id.clone()).or_default().receipts.push(Box::new(move |this, saved, cx| {
            if saved
                .as_ref()
                .and_then(|e| find_item(&e.timeline, &task.clip.item))
                .is_some_and(|(_, item)| item.upload.as_ref() == Some(&replacement))
            {
                this.notify_editing(t("common.erase.replaced"), true, cx);
            }
            this.forget_erasure(task);
            cx.notify();
        }));
        self.flush(id, cx);
        true
    }
}
