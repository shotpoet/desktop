//! 时间线语音识别、字幕轨写入与未完成任务的恢复

use super::*;
use shotpoet_core::agent::Transcription;
use shotpoet_editor::{TRANSCRIBE_POLL_SECONDS, TRANSCRIBE_TIMEOUT_SECONDS};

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

    /// 同一方案先完成保存再发起识别，恢复中的任务不重复提交
    pub fn transcribe(&mut self, cx: &mut Context<Self>) {
        if self.editing.transcribing {
            return;
        }
        self.resume_transcription(cx);
        if self.editing.transcribing {
            return;
        }
        self.ensure_canvas_edit(
            |this, edit, cx| {
                if !this.editing.transcribing {
                    this.start_transcription(edit, cx);
                }
            },
            cx,
        );
    }

    fn start_transcription(&mut self, edit: Edit, cx: &mut Context<Self>) {
        let mut timeline = edit.timeline;
        let layout = self.current_layout(&timeline);
        let total = layout.duration;
        if !shotpoet_editor::can_transcribe(total) {
            self.notify_editing(t("agent.editing.transcribeLength"), false, cx);
            return;
        }

        let canvas = self.canvas_board.is_some();
        if canvas && let Some(quote) = &self.editing.quote {
            let cost = (total * quote.credits_per_minute as f64 / 60.0 - 1e-9).ceil().max(1.0) as i64;
            let team = self.account.workspace.as_ref();
            let short = if team.map_or(self.account.credits, |w| w.credits) < cost {
                Some("common.notEnoughCredits")
            } else if team.is_some_and(|w| w.cap.is_some_and(|cap| cap.saturating_sub(w.used) < cost)) {
                Some("agent.cards.memberLimited")
            } else if quote.usable < cost {
                Some("agent.editing.transcribeLimited")
            } else {
                None
            };
            if let Some(reason) = short {
                self.notify_editing(t(reason), false, cx);
                return;
            }
        }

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
        let names: HashMap<_, _> = timeline
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .map(|item| {
                let title = self
                    .board
                    .as_ref()
                    .and_then(|board| board.upload_title(item))
                    .or(item.upload.as_deref())
                    .or(item.media.as_deref())
                    .unwrap_or(&item.key);
                (item.key.clone(), title.to_owned())
            })
            .collect();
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
            if !this.update(cx, |this, _| this.epoch == epoch).unwrap_or(false) {
                return;
            }
            let key = edit.key.clone();
            let result = shotpoet_core::spawn(async move { client.edit_api(canvas).transcribe(&key, wav).await }).await;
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
                        this.watch_transcription(edit.key, started.key, false, cx);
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

    pub(super) fn resume_transcription(&mut self, cx: &mut Context<Self>) {
        if self.editing.transcribing {
            return;
        }
        let Some(target) = self.current_edit().map(|edit| edit.key) else { return };
        let Some(key) = self.editing.cuts.pending.get(&target).cloned() else { return };
        if self.editing.cuts.written.contains(&key) {
            self.mark_applied(target, key, cx);
            return;
        }
        self.watch_transcription(target, key, true, cx);
    }

    fn watch_transcription(&mut self, target: String, key: String, resumed: bool, cx: &mut Context<Self>) {
        self.editing.transcribing = true;
        cx.notify();
        let epoch = self.epoch;
        let canvas = self.canvas_board.is_some();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let mut result = None;
            for attempt in 0..TRANSCRIBE_TIMEOUT_SECONDS / TRANSCRIBE_POLL_SECONDS {
                if !resumed || attempt > 0 {
                    cx.background_executor().timer(Duration::from_secs(TRANSCRIBE_POLL_SECONDS)).await;
                }
                if !this.update(cx, |this, _| this.epoch == epoch).unwrap_or(false) {
                    return;
                }
                let poll = client.clone();
                let job = key.clone();
                let reply = shotpoet_core::spawn(async move { poll.edit_api(canvas).transcription(&job).await }).await;
                match reply {
                    Ok(Ok(found)) if found.status != "pending" => {
                        result = Some(found);
                        break;
                    }
                    Ok(Err(Error::Unauthorized | Error::Status { status: 403 | 404, .. })) => break,
                    _ => {}
                }
            }
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.transcribing = false;
                match result {
                    Some(found) if found.status == "failed" => {
                        this.editing.cuts.pending.remove(&target);
                        this.notify_editing(t("agent.editing.transcribeRefunded"), false, cx);
                        this.refresh_speech_credits(cx);
                        this.edit_reload_board(cx);
                    }
                    Some(found) if found.segments.is_empty() => {
                        this.notify_editing(t("agent.editing.noSpeech"), false, cx);
                        this.mark_applied(target, key, cx);
                    }
                    Some(found) => this.write_transcription(target, key, found, cx),
                    None => this.notify_editing(t("agent.editing.transcribeFailed"), false, cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn write_transcription(&mut self, target: String, key: String, found: Transcription, cx: &mut Context<Self>) {
        let Some(edit) = self.board.as_ref().and_then(|board| board.edits.iter().find(|edit| edit.key == target)).cloned() else { return };
        let latest = edit.timeline;
        let total = found.segments.len();
        let occupied: usize = latest.tracks.iter().filter(|track| track.subtitles != Some(true)).map(|track| track.items.len()).sum();
        let count = total.min(canvas::MAX_ITEMS.saturating_sub(occupied).max(1));
        let cues: Vec<_> = found
            .segments
            .into_iter()
            .take(count)
            .map(|segment| shotpoet_editor::Cue { start: segment.start, end: segment.end.max(segment.start + 0.3), text: segment.text })
            .collect();
        let next = shotpoet_editor::with_subtitles(&latest, &cues);
        if !self.timeline_fits(&latest, &next, cx) {
            return;
        }
        let history = self.editing.histories.entry(target.clone()).or_insert_with(|| History::new(edit.revision));
        history.past.push(latest);
        history.future.clear();
        history.tag = None;
        self.apply_timeline(&target, next, cx);
        self.editing.transcribing = true;
        let saver = self.editing.savers.entry(target.clone()).or_default();
        saver.waiters.push(Box::new(move |this, saved, cx| {
            this.editing.transcribing = false;
            if let Some(saved) = saved {
                this.mark_applied(saved.key, key, cx);
                let message = if count < total { "agent.editing.transcribedPartly" } else { "agent.editing.transcribed" };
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
        let client = self.client.clone();
        let canvas = self.canvas_board.is_some();
        self.editing.cuts.written.insert(key.clone());
        let job = key.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.edit_api(canvas).mark_transcription_applied(&job).await }).await;
            if let Ok(Ok(())) = result {
                let _ = this.update(cx, |this, _| {
                    let cuts = &mut this.editing.cuts;
                    if cuts.pending.get(&target) == Some(&key) {
                        cuts.pending.remove(&target);
                    }
                    cuts.written.remove(&key);
                });
            }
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
        let mut reader = match AudioReader::open(&Source::path(path), RATE, 1, shotpoet_editor::speed_of(item)) {
            Ok(reader) => reader,
            Err(Error::NoAudio) => continue,
            Err(_) => return Err(unreadable()),
        };

        reader.seek(item.source_in.unwrap_or(0.0)).map_err(|_| unreadable())?;

        let offset = (place.start * f64::from(RATE)) as usize;
        let want = (place.length * f64::from(RATE)) as usize;
        let mut samples = Vec::with_capacity(want);
        reader.read(want, &mut samples).map_err(|_| unreadable())?;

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
