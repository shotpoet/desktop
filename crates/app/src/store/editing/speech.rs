//! 时间线语音识别、字幕轨写入与未完成任务的恢复

use super::*;
use shotpoet_core::agent::Transcription;
use shotpoet_editor::{TRANSCRIBE_POLL_SECONDS, TRANSCRIBE_TIMEOUT_SECONDS};

use jobs::{Jobs, Speech};
use review::Review;

#[derive(Clone, Copy, PartialEq)]
enum Follow {
    Started,
    Restore,
    Confirmed,
}

fn same_edit(left: &Edit, right: &Edit) -> bool {
    left.key == right.key && left.episode == right.episode && left.revision == right.revision && left.timeline == right.timeline
}

impl AppStore {
    pub(super) fn refresh_speech_credits(&mut self, cx: &mut Context<Self>) {
        if self.canvas_board.is_some() {
            cx.emit(CutCharged);
            self.editing.quote = None;
            self.load_quote(cx);
            return;
        }
        let client = self.client.clone();
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.account().await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                if let Ok(Ok(account)) = result {
                    this.account = account;
                }
                this.editing.quote = None;
                this.load_quote(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn pending_transcription(&self) -> Option<&str> {
        let edit = self.current_edit_ref()?;
        self.editing.cuts.pending.get(&edit.key).filter(|key| !self.editing.cuts.written.contains(*key)).map(String::as_str)
    }

    /// 字幕轨需能容纳至少一条字幕，轨道已满或锁定时不提交识别
    fn subtitle_room(&mut self, timeline: &Timeline, cx: &mut Context<Self>) -> bool {
        if timeline.tracks.iter().any(|t| t.subtitles == Some(true) && t.locked == Some(true)) {
            self.notify_editing(t("canvasCuts.subtitleLocked"), false, cx);
            return false;
        }
        let first = shotpoet_editor::Cue { end: 1., ..Default::default() };
        self.timeline_fits(timeline, &shotpoet_editor::with_subtitles(timeline, &[first]), cx)
    }

    pub(crate) fn speech_written(&self) -> bool {
        let cuts = &self.editing.cuts;
        self.current_edit_ref().and_then(|edit| cuts.pending.get(&edit.key)).is_some_and(|key| cuts.written.contains(key))
    }

    pub(crate) fn check_subtitles(&mut self, cx: &mut Context<Self>) -> bool {
        if self.speech_written() {
            self.resume_transcription(cx);
            return false;
        }
        self.current_edit().is_some_and(|edit| self.subtitle_room(&edit.timeline, cx))
    }

    /// 确认时仍须是弹窗上的方案、音轨时长与报价。已有识别结果时只恢复，不重复计费
    pub(crate) fn transcribe(&mut self, expected: &Edit, seconds: f64, rate: i64, pending: Option<&str>, cx: &mut Context<Self>) {
        if self.editing.transcribing {
            return;
        }
        if !self.current_edit_ref().is_some_and(|edit| same_edit(edit, expected)) || self.pending_transcription() != pending {
            self.notify_editing(t("canvasCuts.review"), false, cx);
            return;
        }
        if !self.subtitle_room(&expected.timeline, cx) {
            return;
        }
        if let Some(key) = self.editing.cuts.pending.get(&expected.key)
            && self.editing.cuts.written.contains(key)
        {
            self.mark_applied(expected.key.clone(), key.clone(), cx);
            return;
        }
        let pending = pending.map(str::to_owned);
        let timeline = expected.timeline.clone();
        self.ensure_canvas_edit(
            move |this, edit, cx| {
                if this.editing.transcribing {
                    return;
                }
                if edit.timeline != timeline
                    || this.pending_transcription() != pending.as_deref()
                    || !this.current_edit_ref().is_some_and(|e| same_edit(e, &edit))
                {
                    this.notify_editing(t("canvasCuts.review"), false, cx);
                    return;
                }
                if let Some(key) = pending {
                    this.editing.cuts.paused.remove(&key);
                    this.watch_transcription(edit, key, Follow::Confirmed, cx);
                } else {
                    this.start_transcription(edit, seconds, rate, cx);
                }
            },
            cx,
        );
    }

    fn start_transcription(&mut self, edit: Edit, seconds: f64, rate: i64, cx: &mut Context<Self>) {
        let mut timeline = edit.timeline.clone();
        let layout = self.current_layout(&timeline);
        let total = layout.duration;
        if !shotpoet_editor::can_transcribe(total) {
            self.notify_editing(t("agent.editing.transcribeLength"), false, cx);
            return;
        }
        let canvas = self.canvas_board.is_some();
        let cost = (total * rate as f64 / 60.0 - 1e-9).ceil().max(1.0) as i64;
        if canvas {
            if total != seconds || !self.editing.quote.as_ref().is_some_and(|q| q.available && q.credits_per_minute == rate) {
                self.notify_editing(t("canvasCuts.quoteChanged"), false, cx);
                return;
            }
            if self.local_cuts() || self.editing.cuts.pending.contains_key(&edit.key) {
                self.notify_editing(t("canvasCuts.review"), false, cx);
                return;
            }
        }
        let review = Review::new(self);
        let jobs = Jobs::new(self);
        let Some(materials) = self.materials() else { return };
        let client = self.client.clone();
        let epoch = self.epoch;

        // 与预览和导出共用本机、资源库及云端的文件解析，只读取需要混音的片段
        timeline.tracks.retain(|track| track.kind != TrackKind::Text && !track.muted.unwrap_or(false));
        for track in &mut timeline.tracks {
            track.items.retain(|item| {
                !item.muted.unwrap_or(false)
                    && item.has_source()
                    && self.sources.get(&item.key).is_none_or(|source| source.kind != shotpoet_editor::SourceKind::Image)
            });
        }
        let names: HashMap<_, _> =
            timeline.tracks.iter().flat_map(|track| &track.items).map(|item| (item.key.clone(), self.clip_name(item))).collect();
        self.editing.transcribing = true;
        self.editing.playing = false;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let mixed = shotpoet_core::spawn(async move {
                let files = materials.resolve(&timeline, |_, _| {}).await;
                shotpoet_player::task::spawn(move || mix_speech(&timeline, &layout, &files)).await
            })
            .await
            .unwrap_or(Err(shotpoet_player::Error::Closed));
            let wav = match mixed {
                Ok(wav) => wav,
                Err(error) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.epoch != epoch {
                            return;
                        }
                        this.editing.transcribing = false;
                        let message = match error {
                            shotpoet_player::Error::NoAudio => t("agent.editing.noSpeech"),
                            shotpoet_player::Error::Invalid(key) => {
                                t_with("agent.editing.sourceFailed.sound", &[("name", names.get(&key).cloned().unwrap_or(key))])
                            }
                            _ => t("agent.editing.transcribeFailed"),
                        };
                        this.notify_editing(message, false, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let review = if let Some(review) = review {
                let saved = edit.clone();
                shotpoet_core::spawn(async move { review.check(&saved, Some((rate, cost)), true).await })
                    .await
                    .unwrap_or_else(|_| Err(Error::Server(String::new())))
            } else {
                Ok(())
            };
            let ready = this
                .update(cx, |this, cx| {
                    if this.epoch != epoch {
                        return false;
                    }
                    if let Err(error) = review {
                        this.editing.transcribing = false;
                        this.refresh_speech_credits(cx);
                        this.refresh_canvas_cuts(cx);
                        this.speech_error(error, cx);
                        return false;
                    }
                    if this.client.workspace_gone()
                        || !this.current_edit_ref().is_some_and(|e| same_edit(e, &edit))
                        || this.current_layout(&edit.timeline).duration != seconds
                        || this.editing.cuts.pending.contains_key(&edit.key)
                        || this.editing.cuts.deleting.contains(&edit.key)
                        || this.editing.held.contains_key(&edit.key)
                    {
                        this.editing.transcribing = false;
                        this.notify_editing(t("canvasCuts.review"), false, cx);
                        cx.notify();
                        return false;
                    }
                    true
                })
                .unwrap_or(false);
            if !ready {
                return;
            }
            let key = edit.key.clone();
            let revision = edit.revision;
            let result = shotpoet_core::spawn(async move {
                let started = client.edit_api(canvas).transcribe(&key, wav).await?;
                if let Some(jobs) = jobs {
                    jobs.save_speech(Speech { edit: key, key: started.key.clone(), revision, written: false }).await;
                }
                Ok::<_, Error>(started)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                match result {
                    Ok(Ok(started)) => {
                        if let Some(team) = &mut this.account.workspace {
                            team.credits = started.balance;
                            team.used += started.credits;
                        } else {
                            this.account.credits = started.balance;
                        }
                        if canvas {
                            cx.emit(CutCharged);
                        }
                        this.editing.quote = None;
                        this.load_quote(cx);
                        this.editing.cuts.pending.insert(edit.key.clone(), started.key.clone());
                        this.watch_transcription(edit, started.key, Follow::Started, cx);
                    }
                    error => {
                        this.editing.transcribing = false;
                        if let Ok(Err(error)) = error {
                            this.failure(&error, "agent.editing.transcribeFailed", cx);
                        } else {
                            this.notify_editing(t("agent.editing.transcribeFailed"), false, cx);
                        }
                        this.edit_reload_board(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn speech_error(&mut self, error: Error, cx: &mut Context<Self>) {
        match error {
            Error::Unauthorized => cx.emit(SessionExpired),
            Error::Status { status: 403 | 404 | 409, .. } | Error::WorkspaceGone => self.notify_editing(t("canvasCuts.review"), false, cx),
            Error::Server(message) if !message.is_empty() => self.notify_editing(message, false, cx),
            other => self.failure(&other, "agent.editing.transcribeFailed", cx),
        }
        cx.notify();
    }

    pub(super) fn resume_transcription(&mut self, cx: &mut Context<Self>) {
        if self.editing.transcribing {
            return;
        }
        let Some(edit) = self.current_edit() else { return };
        let Some(key) = self.editing.cuts.pending.get(&edit.key).cloned() else { return };
        if self.editing.cuts.written.contains(&key) {
            self.mark_applied(edit.key, key, cx);
        } else if !self.editing.cuts.paused.contains(&key) && !self.editing.held.contains_key(&edit.key) {
            self.watch_transcription(edit, key, Follow::Restore, cx);
        }
    }

    fn watch_transcription(&mut self, edit: Edit, key: String, follow: Follow, cx: &mut Context<Self>) {
        self.editing.transcribing = true;
        cx.notify();
        let epoch = self.epoch;
        let canvas = self.canvas_board.is_some();
        let client = self.client.clone();
        let review = Review::new(self);
        let jobs = Jobs::new(self);
        let target = edit.key.clone();
        cx.spawn(async move |this, cx| {
            let mut changed = false;
            if follow == Follow::Restore
                && let Some(jobs) = jobs
            {
                let id = target.clone();
                let task = key.clone();
                let receipt = shotpoet_core::spawn(async move { jobs.speech(&id, &task).await }).await.ok().flatten();
                if receipt.as_ref().is_some_and(|row| row.written) {
                    let _ = this.update(cx, |this, cx| {
                        if this.epoch == epoch {
                            this.editing.transcribing = false;
                            this.mark_applied(target, key, cx);
                            cx.notify();
                        }
                    });
                    return;
                }
                changed = receipt.is_none_or(|row| row.revision.is_none() || row.revision != edit.revision);
            }
            let mut result = None;
            for attempt in 0..TRANSCRIBE_TIMEOUT_SECONDS / TRANSCRIBE_POLL_SECONDS {
                if follow == Follow::Started || attempt > 0 {
                    cx.background_executor().timer(Duration::from_secs(TRANSCRIBE_POLL_SECONDS)).await;
                }
                if !this.update(cx, |this, _| this.epoch == epoch).unwrap_or(false) {
                    return;
                }
                let poll = client.clone();
                let job = key.clone();
                let reply = shotpoet_core::spawn(async move { poll.edit_api(canvas).transcription(&job).await }).await;
                match reply {
                    Ok(Ok(found)) if !found.key.is_empty() && found.key != key => break,
                    Ok(Ok(found)) if found.status != "pending" => {
                        result = Some(found);
                        break;
                    }
                    Ok(Err(Error::Unauthorized | Error::Status { status: 403 | 404, .. })) => break,
                    _ => {}
                }
            }
            // 云方案上的任务被其他成员替换或已确认时，旧结果不得写入
            let plan = if result.as_ref().is_some_and(|r| r.status == "done")
                && let Some(review) = review
            {
                let id = target.clone();
                Some(
                    shotpoet_core::spawn(async move { review.plan(&id).await }).await.unwrap_or_else(|_| Err(Error::Server(String::new()))),
                )
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.transcribing = false;
                cx.notify();
                if this.client.workspace_gone() || this.editing.cuts.pending.get(&target).is_some_and(|job| job != &key) {
                    return;
                }
                if let Some(plan) = plan {
                    let plan = match plan {
                        Ok(value) => value,
                        Err(error) => {
                            this.speech_error(error, cx);
                            return;
                        }
                    };
                    if plan.transcription.as_ref().is_none_or(|job| job.key != key) {
                        this.editing.cuts.pending.remove(&target);
                        this.refresh_canvas_cuts(cx);
                        return;
                    }
                    changed |= !same_edit(&plan.edit, &edit);
                }
                match result {
                    Some(found) if found.status == "failed" => {
                        this.editing.cuts.pending.remove(&target);
                        this.notify_editing(t("agent.editing.transcribeRefunded"), false, cx);
                        this.refresh_speech_credits(cx);
                        this.edit_reload_board(cx);
                    }
                    Some(found) if found.status == "done" && found.segments.is_empty() => {
                        this.notify_editing(t("agent.editing.noSpeech"), false, cx);
                        this.mark_applied(target, key, cx);
                    }
                    Some(found) if found.status == "done" => {
                        let current = this.board.as_ref().and_then(|board| board.edits.iter().find(|e| e.key == target));
                        if canvas
                            && (changed
                                || current.is_none_or(|e| !same_edit(e, &edit))
                                || this.editing.held.contains_key(&target)
                                || this.editing.cuts.deleting.contains(&target))
                        {
                            this.editing.cuts.paused.insert(key);
                            this.notify_editing(t("canvasCuts.speechChanged"), false, cx);
                            this.refresh_canvas_cuts(cx);
                            return;
                        }
                        if !this.subtitle_room(&edit.timeline, cx) {
                            this.editing.cuts.paused.insert(key);
                            return;
                        }
                        this.write_transcription(target, key, found, follow, cx);
                    }
                    _ => this.notify_editing(t("agent.editing.transcribeFailed"), false, cx),
                }
            });
        })
        .detach();
    }

    fn write_transcription(&mut self, target: String, key: String, found: Transcription, follow: Follow, cx: &mut Context<Self>) {
        let Some(edit) = self.board.as_ref().and_then(|board| board.edits.iter().find(|edit| edit.key == target)).cloned() else { return };
        let latest = edit.timeline;
        let ai_generated = self.client.is_com();
        let total = found.segments.len();
        let occupied: usize = latest.tracks.iter().filter(|track| track.subtitles != Some(true)).map(|track| track.items.len()).sum();
        let count = total.min(canvas::MAX_ITEMS.saturating_sub(occupied).max(1));
        let cues: Vec<_> = found
            .segments
            .into_iter()
            .take(count)
            .map(|segment| shotpoet_editor::Cue {
                start: segment.start,
                end: segment.end.max(segment.start + 0.3),
                text: segment.text,
                ai_generated,
            })
            .collect();
        let next = shotpoet_editor::with_subtitles(&latest, &cues);
        if !self.timeline_fits(&latest, &next, cx) {
            return;
        }
        let history = self.editing.histories.entry(target.clone()).or_insert_with(|| History::new(edit.revision));
        history.past.push(latest);
        if history.past.len() > HISTORY_LIMIT {
            history.past.remove(0);
        }
        history.future.clear();
        history.tag = None;
        self.apply_timeline(&target, next, cx);
        self.editing.transcribing = true;
        let saver = self.editing.savers.entry(target.clone()).or_default();
        let callbacks = if self.canvas_board.is_some() { &mut saver.receipts } else { &mut saver.waiters };
        callbacks.push(Box::new(move |this, saved, cx| {
            this.editing.transcribing = false;
            if let Some(saved) = saved {
                this.mark_applied(saved.key, key, cx);
                let message = match (follow, count < total) {
                    (Follow::Started, true) => "agent.editing.transcribedPartly",
                    (Follow::Started, false) => "agent.editing.transcribed",
                    _ => "canvasCuts.speechWritten",
                };
                this.notify_editing(
                    t_with(message, &[("count", count.to_string()), ("total", total.to_string()), ("credits", found.credits.to_string())]),
                    true,
                    cx,
                );
            }
            cx.notify();
        }));
        self.flush(&target, cx);
    }

    fn mark_applied(&mut self, target: String, key: String, cx: &mut Context<Self>) {
        if !self.editing.cuts.marking.insert(key.clone()) {
            return;
        }
        let epoch = self.epoch;
        let client = self.client.clone();
        let canvas = self.canvas_board.is_some();
        self.editing.cuts.written.insert(key.clone());
        let jobs = Jobs::new(self);
        let id = target.clone();
        let job = key.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if let Some(jobs) = jobs.clone() {
                    jobs.save_speech(Speech { edit: id.clone(), key: job.clone(), revision: None, written: true }).await;
                }
                client.edit_api(canvas).mark_transcription_applied(&job).await?;
                if let Some(jobs) = jobs {
                    jobs.forget_speech(id, job).await;
                }
                Ok::<_, Error>(())
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                let cuts = &mut this.editing.cuts;
                cuts.marking.remove(&key);
                if let Ok(Ok(())) = result {
                    if cuts.pending.get(&target) == Some(&key) {
                        cuts.pending.remove(&target);
                    }
                    cuts.written.remove(&key);
                }
                cx.notify();
            });
        })
        .detach();
    }
}

/// 整条时间线的声音按片段的位置、速度与音量混合，编码为 16 kHz 单声道 WAV
fn mix_speech(timeline: &Timeline, layout: &Layout, files: &HashMap<String, std::path::PathBuf>) -> shotpoet_player::Result<Vec<u8>> {
    use shotpoet_editor::TRANSCRIBE_RATE as RATE;
    use shotpoet_player::{AudioReader, Error, Source};

    let mut mix = vec![0.0f32; (layout.duration * f64::from(RATE)).ceil() as usize];

    for item in timeline.tracks.iter().flat_map(|track| &track.items) {
        let Some(place) = layout.placements.get(&item.key) else { continue };
        let unreadable = || Error::Invalid(item.key.clone());
        let path = files.get(&item.key).ok_or_else(unreadable)?;
        // 变速曲线按原速读出，再按曲线取样
        let curved = shotpoet_editor::curve_of(item).is_some();
        let speed = if curved { 1.0 } else { shotpoet_editor::speed_of(item) };
        let mut reader = match AudioReader::open(&Source::path(path), RATE, 1, speed) {
            Ok(reader) => reader,
            Err(Error::NoAudio) => continue,
            Err(_) => return Err(unreadable()),
        };

        reader.seek(item.source_in.unwrap_or(0.0)).map_err(|_| unreadable())?;

        let offset = (place.start * f64::from(RATE)) as usize;
        let want = (place.length * f64::from(RATE)) as usize;
        let consumed = |local: f64| shotpoet_editor::source_elapsed(item, local, place.length) * f64::from(RATE);
        let count = if curved { consumed(place.length) as usize } else { want };
        let mut samples = Vec::with_capacity(count);
        reader.read(count, &mut samples).map_err(|_| unreadable())?;

        if curved {
            samples = (0..want).map_while(|index| samples.get(consumed(index as f64 / f64::from(RATE)) as usize).copied()).collect();
        }

        for (index, sample) in samples.iter().enumerate() {
            let local = index as f64 / f64::from(RATE);
            let gain = shotpoet_editor::volume_at(item, local, place.length) as f32;
            if let Some(slot) = mix.get_mut(offset + index) {
                *slot += sample * gain;
            }
        }
    }

    if mix.iter().all(|sample| *sample == 0.0) {
        return Err(shotpoet_player::Error::NoAudio);
    }
    Ok(shotpoet_editor::encode_wav(&mix))
}
