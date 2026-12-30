//! 画布方案保存失败时保留本机时间线，另存或放弃前不写回发生冲突的方案

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SaveIssue {
    Changed,
    Missing,
    Rejected,
    Retrying,
    MissingFiles,
    Incomplete,
}

impl AppStore {
    // 保存时服务端会剔除已从资源库删除的素材，响应缺少片段时保留本机的完整时间线
    pub(in crate::store::editing) fn cut_lost_media(&self, id: &str, saved: &Timeline) -> bool {
        let Some((draft, _)) = self.editing.held.get(id) else { return false };
        let present: HashSet<_> = saved.tracks.iter().flat_map(|t| &t.items).map(|item| item.key.as_str()).collect();
        draft.tracks.iter().flat_map(|t| &t.items).any(|item| item.upload.is_some() && !present.contains(item.key.as_str()))
    }

    pub(in crate::store::editing) fn block_cut_save(&mut self, id: &str, issue: SaveIssue, cx: &mut Context<Self>) {
        let state = &mut self.editing;
        let saver = state.savers.entry(id.to_owned()).or_default();
        saver.generation += 1;
        saver.failures = 0;
        saver.dirty = false;
        saver.in_flight = false;
        if matches!(issue, SaveIssue::Changed | SaveIssue::Missing) {
            saver.client_key = None;
        }
        state.cuts.blocked.insert(id.to_owned(), issue);
        saver.waiters.append(&mut saver.receipts);
        for done in std::mem::take(&mut saver.waiters) {
            done(self, None, cx);
        }
        if self.current_edit_ref().is_some_and(|edit| edit_id(edit) == id) {
            self.editing.playing = false;
        }
        cx.notify();
    }

    pub(crate) fn missing_cut_files(&self, timeline: &Timeline) -> bool {
        self.board.as_ref().is_some_and(|board| {
            timeline.tracks.iter().flat_map(|track| &track.items).any(|item| item.upload.is_some() && board.source_of(item).is_none())
        })
    }

    pub(crate) fn resume_cut_saves(&mut self, cx: &mut Context<Self>) {
        let restored: Vec<_> = self
            .editing
            .cuts
            .blocked
            .iter()
            .filter(|&(id, issue)| {
                *issue == SaveIssue::MissingFiles && self.editing.held.get(id).is_some_and(|(t, _)| !self.missing_cut_files(t))
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in restored {
            self.editing.cuts.blocked.remove(&id);
            self.schedule_save(&id, cx);
        }
    }

    pub(crate) fn cut_issue(&self) -> Option<(String, SaveIssue, bool)> {
        let state = &self.editing;
        let issue = |id: &str| {
            let saver = state.savers.get(id)?;
            let reason = state.cuts.blocked.get(id).copied().or_else(|| (saver.failures > 0).then_some(SaveIssue::Retrying))?;
            Some((id.to_owned(), reason, saver.in_flight))
        };
        let id = self.current_edit_ref().map(edit_id)?;
        issue(&id).or_else(|| state.held.keys().find_map(|id| issue(id)))
    }

    pub(crate) fn retry_cut(&mut self, id: &str, cx: &mut Context<Self>) {
        if matches!(self.editing.cuts.blocked.get(id), Some(SaveIssue::Rejected | SaveIssue::Incomplete)) {
            self.editing.cuts.blocked.remove(id);
        }
        self.flush(id, cx);
        cx.notify();
    }

    pub(crate) fn discard_cut_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.cut_issue().is_some_and(|(target, _, busy)| !busy && target == id) {
            return;
        }
        let Some(board) = self.board.as_mut() else { return };
        let state = &mut self.editing;
        state.held.remove(id);
        state.histories.remove(id);
        state.savers.remove(id);
        state.cuts.blocked.remove(id);
        if let Some(saved) = state.cuts.saved.remove(id)
            && let Some(edit) = board.edits.iter_mut().find(|e| edit_id(e) == id)
        {
            *edit = saved;
        } else {
            board.edits.retain(|e| edit_id(e) != id);
        }
        state.cuts_ready = !board.edits.is_empty();
        self.editing_reset_view(cx);
        self.rebuild_sources();
        self.prefetch_clip_images(cx);
        self.edit_reload_board(cx);
    }

    pub(crate) fn copy_cut_draft(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(board) = self.canvas_board.clone() else { return };
        let Some(edit) = self.current_edit().filter(|edit| edit_id(edit) == id) else { return };
        if !matches!(self.editing.cuts.blocked.get(id), Some(SaveIssue::Changed | SaveIssue::Missing)) {
            return;
        }
        if !self.local_cuts() && self.missing_cut_files(&edit.timeline) {
            self.find_cut_files(true, cx);
            self.notify_editing(t("canvasCuts.missingFiles"), false, cx);
            return;
        }
        let Some(saver) = self.editing.savers.get_mut(id) else { return };
        if saver.in_flight {
            return;
        }
        saver.in_flight = true;
        saver.dirty = false;
        let recover = saver.client_key.is_some();
        let client_key = saver.client_key.get_or_insert_with(shotpoet_core::api::canvas::new_key).clone();
        let name = self.cut_copy_name(&edit);
        let seconds = self.canvas_seconds(&edit.timeline);
        let client = self.client.clone();
        let epoch = self.epoch;
        let file = self.editing.cuts.file.clone();
        let id = id.to_owned();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                if let Some(file) = file {
                    return file.save(Edit { key: client_key, name, revision: None, ..edit }).await;
                }
                if recover {
                    return client.recover_canvas_edit(&board, &client_key, &name, &edit.timeline, seconds).await;
                }
                let create = EditCreate { episode: String::new(), name, timeline: Some(edit.timeline), client_key };
                client.edit_api(true).with_seconds(seconds).create_edit(&board, &create).await.map_err(SaveEditError::Api)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                match result {
                    Ok(Ok(plan)) if !this.editing.held.contains_key(&plan.edit.key) => {
                        let copy_id = edit_id(&plan.edit);
                        let original = this.editing.cuts.saved.remove(&id);
                        this.editing.cuts.blocked.remove(&id);
                        this.finish_save(&id, Ok(plan), cx);
                        if let Some(original) = original
                            && !original.key.is_empty()
                            && let Some(board) = &mut this.board
                        {
                            board.edits.push(original);
                        }
                        this.edit_reload_board(cx);
                        if !this.editing.cuts.blocked.contains_key(&copy_id) {
                            this.notify_editing(t("canvasCuts.copied"), true, cx);
                        }
                    }
                    Ok(Err(SaveEditError::Conflict { .. }) | Ok(_)) => {
                        // 已经另存的副本有新修改，保留当前草稿，下次另存使用新的标识
                        if let Some(saver) = this.editing.savers.get_mut(&id) {
                            saver.in_flight = false;
                            saver.client_key = None;
                        }
                        this.edit_reload_board(cx);
                        this.notify_editing(t("canvasCuts.review"), false, cx);
                    }
                    error => {
                        if let Some(saver) = this.editing.savers.get_mut(&id) {
                            saver.in_flight = false;
                            if !recover && let Ok(Err(SaveEditError::Api(error))) = &error {
                                saver.rejected_create(error);
                            }
                        }
                        if let Ok(Err(SaveEditError::Api(error))) = error {
                            this.failure(&error, "agent.editing.createFailed", cx);
                            if matches!(error, Error::Unauthorized) {
                                cx.emit(SessionExpired);
                            }
                        } else {
                            this.notify_editing(t("agent.editing.createFailed"), false, cx);
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }
}
