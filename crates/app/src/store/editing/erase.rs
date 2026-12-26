//! 画布视频片段的字幕擦除，结果写回发起时的方案

use super::*;
use shotpoet_core::agent::{Output, Upload};
use shotpoet_core::api::canvas::erase::{Area, Interval};

impl AppStore {
    pub(super) fn load_erase_quote(&self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(quote)) = shotpoet_core::spawn(async move { client.erase_quote().await }).await {
                let _ = this.update(cx, |this, cx| {
                    this.editing.erase_quote = Some(quote);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn erase_clip(&mut self, edit: String, item: Item, boxes: Vec<Area>, precise: bool, ranges: Vec<Interval>, cx: &mut Context<Self>) {
        if self.canvas_board.is_none() || self.editing.erasing {
            return;
        }
        let Some(board) = &self.board else { return };
        let Some(source) = board.uploads.iter().find(|u| Some(&u.output.id) == item.upload.as_ref()) else { return };
        let Some(video) = source.output.video.clone().or_else(|| source.output.file.clone()).or_else(|| source.output.cloud_file.clone())
        else {
            self.notify_editing(t_with("agent.editing.sourceFailed.video", &[("name", source.title.clone())]), false, cx);
            return;
        };
        let title = source.title.clone();
        let agent = self.client.clone();
        let epoch = self.epoch;
        self.editing.erasing = true;
        self.notify_editing(t("common.erase.replacing"), true, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let client = agent.clone();
            let mut reply = shotpoet_core::spawn(async move { client.erase_subtitles(&video, &boxes, precise, &ranges).await }).await;
            let mut attempts = 0;
            let mut key = String::new();
            let result = loop {
                if !this.update(cx, |this, _| this.epoch == epoch).unwrap_or(false) {
                    return;
                }
                match reply {
                    Ok(Ok(response)) => {
                        attempts = 0;
                        let _ = this.update(cx, |this, cx| {
                            if key.is_empty() && this.canvas_board.is_some() {
                                cx.emit(CutCharged);
                            }
                            if key.is_empty()
                                && let (Some(local), Some(board)) = (&this.local, &this.board)
                            {
                                local.saver.canvas_result(&board.project.name, &response.generation.key);
                            }
                            if let Some(team) = &mut this.account.workspace {
                                team.credits = response.credits;
                            } else {
                                this.account.credits = response.credits;
                            }
                        });
                        key = response.generation.key;
                        let Some(mut output) = response.generation.outputs.into_iter().next() else {
                            break Err(String::new());
                        };
                        if key.is_empty()
                            || output.deleted_at.is_some()
                            || matches!(output.status.as_str(), "failed" | "cancelled")
                            || output.error.as_ref().is_some_and(|message| !message.is_empty())
                        {
                            break Err(output.error.unwrap_or_default());
                        }
                        if output.status == "succeeded" {
                            if output.duration <= 0.0 {
                                output.duration = response.generation.duration;
                            }
                            break Ok(output);
                        }
                    }
                    Ok(Err(Error::Network(_) | Error::Status { status: 500..=599, .. })) if !key.is_empty() && attempts < 5 => {
                        attempts += 1;
                    }
                    Ok(Err(error)) => break Err(error.to_string()),
                    Err(_) => break Err(String::new()),
                }
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let client = agent.clone();
                let id = key.clone();
                reply = shotpoet_core::spawn(async move { client.erasure_status(&id).await }).await;
            };
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.editing.erasing = false;
                match result {
                    Ok(output) => this.replace_erased_clip(&edit, &item, output, title, cx),
                    Err(error) => {
                        this.failure(&error, if precise { "errors.generation.preciseFailed" } else { "errors.generation.eraseFailed" }, cx)
                    }
                }
                this.refresh_speech_credits(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn replace_erased_clip(&mut self, id: &str, source: &Item, mut output: Output, title: String, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_mut() else { return };
        let Some(edit) = board.edits.iter().find(|edit| edit.key == id) else { return };
        let mut timeline = edit.timeline.clone();
        let Some(clip) = timeline
            .tracks
            .iter_mut()
            .flat_map(|track| &mut track.items)
            .find(|item| item.key == source.key && item.upload == source.upload)
        else {
            return;
        };
        clip.upload = Some(output.id.clone());
        clip.media = None;
        clip.board_node = None;
        clip.version = None;
        clip.output_index = None;
        if output.file.is_none() {
            output.file = output.video.clone();
        }
        let history = self.editing.histories.entry(id.to_owned()).or_insert_with(|| History::new(edit.revision));
        history.past.push(edit.timeline.clone());
        if history.past.len() > HISTORY_LIMIT {
            history.past.remove(0);
        }
        history.future.clear();
        history.tag = None;
        board.uploads.retain(|u| u.output.id != output.id);
        board.uploads.push(Upload { title, output });
        self.apply_timeline(id, timeline, cx);
        self.flush(id, cx);
        self.notify_editing(t("common.erase.replaced"), true, cx);
    }
}
