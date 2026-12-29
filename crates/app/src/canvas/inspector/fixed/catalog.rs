//! 音频和视频编辑目录独立重试，目录只属于当前工作区与画布访问权限

use super::*;
use crate::canvas::{media::Scope, sync};
use crate::store::SessionExpired;
use shotpoet_core::api::{Client, Error};
use std::sync::Arc;

#[derive(Default)]
pub(in crate::canvas::inspector) struct Catalog {
    pub(super) preferred_audio: HashMap<String, String>,
    pub(in crate::canvas::inspector) audio_failed: bool,
    video_failed: bool,
    pub(in crate::canvas::inspector) audio_loaded_at: i64,
    pub(in crate::canvas::inspector) video_loaded_at: i64,
    pub(in crate::canvas::inspector) pending: Option<Task<()>>,
}

type Models = Result<Vec<Value>, Error>;

async fn fetch(client: &Client, path: &str, needed: bool) -> Option<Models> {
    if !needed {
        return None;
    }
    Some(client.get::<Vec<Value>>(path).await.map(|mut models| {
        models.retain(|m| !string(&m["id"]).is_empty() && !string(&m["operation"]).is_empty());
        models
    }))
}

fn apply(result: Option<Models>, models: &mut Option<Vec<Value>>, failed: &mut bool, loaded_at: &mut i64, started: i64) {
    if let Some(result) = result {
        *failed = result.is_err();
        if let Ok(items) = result {
            *models = Some(items);
            *loaded_at = started;
        }
    }
}

impl Canvas {
    pub(in crate::canvas) fn fetch_fixed_models(&mut self, cx: &mut Context<Self>) {
        self.load_fixed_models(None, cx);
    }

    pub(in crate::canvas::inspector) fn load_fixed_models(&mut self, retry: Option<(bool, bool)>, cx: &mut Context<Self>) {
        let catalog = &self.inspector.catalog;
        let (audio, video) = retry
            .unwrap_or((self.inspector.audio.is_none() && !catalog.audio_failed, self.inspector.video.is_none() && !catalog.video_failed));
        if (!audio && !video) || catalog.pending.is_some() || self.read_only || self.denied || self.board.is_empty() {
            return;
        }
        let scope = Scope::new(self, cx);
        if scope.client.workspace_gone() || !scope.client.has_session() || self.guest != scope.client.is_canvas_guest() {
            return;
        }
        let guest = self.guest;
        let epoch = self.access_epoch;
        let board = self.board.clone();
        let previous = audio.then(|| self.inspector.audio.clone());
        let started = chrono::Utc::now().timestamp_millis();
        self.inspector.catalog.pending = Some(cx.spawn(async move |this, cx| {
            let lookup = scope.clone();
            let key = board.clone();
            let result = shotpoet_core::spawn(async move {
                let client = &lookup.client;
                if retry.is_some() {
                    if !guest {
                        lookup.profile().await?;
                    }
                    let snapshot = lookup.snapshot().await?;
                    if snapshot.board["key"] != key {
                        return Err(Error::Server(String::new()));
                    }
                    if !sync::editable(client, &snapshot.content) {
                        return Ok(None);
                    }
                }
                Ok(Some(tokio::join!(fetch(client, "/api/audio-models", audio), fetch(client, "/api/video-edit-models", video))))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch || this.board != board || this.guest != guest || !Arc::ptr_eq(&scope.client, &this.client(cx))
                {
                    return;
                }
                this.inspector.catalog.pending = None;
                if this.read_only || this.denied {
                    return;
                }
                if scope.client.workspace_gone() {
                    return this.deny_access(cx);
                }
                if !guest && !scope.current(this, cx) {
                    return;
                }
                let (audio_result, video_result) = match result {
                    Ok(Some(results)) => results,
                    Ok(None) => {
                        this.downgrade(cx);
                        return this.load(true, cx);
                    }
                    Err(Error::Status { status: 403 | 404, .. }) => return this.deny_access(cx),
                    Err(error) if audio => (Some(Err(error)), video.then(|| Err(Error::Server(String::new())))),
                    Err(error) => (None, Some(Err(error))),
                };
                for result in [&audio_result, &video_result] {
                    match result {
                        Some(Err(Error::Unauthorized)) => {
                            this.deny_access(cx);
                            return this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                        Some(Err(Error::WorkspaceGone)) if !guest => return this.deny_access(cx),
                        _ => {}
                    }
                }
                if !scope.client.has_session() {
                    return;
                }
                let inspector = &mut this.inspector;
                if previous.as_ref() == Some(&inspector.audio) {
                    apply(
                        audio_result,
                        &mut inspector.audio,
                        &mut inspector.catalog.audio_failed,
                        &mut inspector.catalog.audio_loaded_at,
                        started,
                    );
                }
                apply(
                    video_result,
                    &mut inspector.video,
                    &mut inspector.catalog.video_failed,
                    &mut inspector.catalog.video_loaded_at,
                    started,
                );
                if inspector.audio.is_none() && inspector.pending_wire.take().is_some() {
                    toast::error(cx, t("canvasFixed.audioFailed"));
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::canvas::inspector) fn fixed_missing(&self, draft: &Value) -> bool {
        if draft["audio"].is_object() {
            return self.inspector.audio.is_some() && self.audio_model(draft).is_none();
        }
        draft["videoEdit"].is_object() && self.inspector.video.is_some() && self.video_edit_model(draft).is_none()
    }

    pub(in crate::canvas) fn fixed_retry(&self, audio: bool, missing: bool, cx: &Context<Self>) -> Option<AnyElement> {
        let catalog = &self.inspector.catalog;
        let failed = if audio { catalog.audio_failed } else { catalog.video_failed };
        if self.read_only || self.denied || (!failed && !missing) {
            return None;
        }
        let text = match (failed, audio) {
            (true, true) => "canvasFixed.audioFailed",
            (true, false) => "canvasFixed.videoFailed",
            (false, true) => "canvasFixed.refreshAudio",
            (false, false) => "canvasFixed.refreshVideo",
        };
        Some(
            button::outline(text, t(text))
                .small()
                .disabled(catalog.pending.is_some())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.load_fixed_models(Some((audio, !audio)), cx);
                }))
                .into_any_element(),
        )
    }
}
