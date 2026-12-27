//! 提交前复核原视频、团队额度与报价，提交后复核下游节点的来源

use super::*;
use shotpoet_core::api::{Client, account::Profile};
use std::sync::Arc;

#[derive(Clone)]
struct Scope {
    client: Arc<Client>,
    key: String,
    slug: String,
    team: Option<String>,
    member: String,
}

struct Review {
    quote: EraseQuote,
    profile: Profile,
    snapshot: Result<Snapshot, Error>,
}

impl Scope {
    async fn snapshot(&self) -> Result<Snapshot, Error> {
        self.client.canvas_snapshot_for(&self.key, &self.slug, self.team.as_deref(), &self.member).await
    }

    async fn review(&self) -> Result<Review, Error> {
        let profile = self.client.profile().await?;
        if profile.workspace.as_ref().map(|workspace| &workspace.key) != self.team.as_ref() || profile.email != self.member {
            self.client.suspend_workspace();
            return Err(Error::WorkspaceGone);
        }
        let quote = self.client.erase_quote().await?;
        let snapshot = self.snapshot().await;
        Ok(Review { quote, profile, snapshot })
    }
}

impl Canvas {
    pub(super) fn confirm_erase(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.eraser.active else { return };
        if self.fetching || self.closing || !editor.valid(self) {
            return;
        }
        let Some(request) = editor.dialog.read(cx).request(cx) else { return };
        let account = &self.store.read(cx).account;
        let scope = Scope {
            client: self.client(cx),
            key: self.client_key.clone(),
            slug: self.slug.clone(),
            team: account.workspace.as_ref().map(|workspace| workspace.key.clone()),
            member: account.email.clone(),
        };
        let epoch = self.access_epoch;
        let preview = scope.clone();
        self.eraser.quoting = None;
        self.fetching = true;
        editor.dialog.update(cx, |dialog, cx| dialog.set_pending(true, None, cx));
        cx.spawn(async move |this, cx| {
            let review =
                shotpoet_core::spawn(async move { preview.review().await }).await.unwrap_or_else(|_| Err(Error::Server(String::new())));
            let Ok(Some(body)) = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return None;
                }
                match review.and_then(|review| this.prepare_erase(request, review, cx)) {
                    Ok(body) => Some(body),
                    Err(error) => {
                        this.erasure_failed(error, cx);
                        None
                    }
                }
            }) else {
                return;
            };
            let result = shotpoet_core::spawn(async move {
                let response = scope.client.post::<_, Value>("/api/subtitle-erasures", &body).await?;
                Ok((response, scope.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return;
                }
                match result {
                    Ok((reply, snapshot)) if reply["generation"]["key"].as_str().is_some_and(|key| !key.is_empty()) => {
                        this.finish_erase(&reply, snapshot, cx);
                    }
                    Ok(_) => this.erasure_failed(Error::Server(String::new()), cx),
                    Err(error) => this.erasure_failed(error, cx),
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn verify_erase_source(&mut self, snapshot: Result<Snapshot, Error>, cx: &mut Context<Self>) -> Result<(), Error> {
        if matches!(snapshot, Err(Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 403 | 404, .. })) {
            self.deny_access(cx);
        }
        let snapshot = snapshot?;
        if !sync::editable(&self.client(cx), &snapshot.content) || !self.owner() {
            self.downgrade(cx);
            self.load(true, cx);
            return Err(Error::Server(t("canvas.history.changed")));
        }
        let content = &snapshot.content;
        let valid = self.eraser.active.as_ref().is_some_and(|editor| {
            editor.valid(self)
                && key(&snapshot.board) == editor.board
                && content.nodes.iter().any(|node| {
                    editor.matches(node)
                        && !content
                            .frames
                            .iter()
                            .any(|frame| node["frame"] == frame["key"] && (frame["locked"] == true || frame["collapsed"] == true))
                })
        });
        if !valid {
            self.load(true, cx);
            return Err(Error::Server(t("canvas.history.changed")));
        }
        Ok(())
    }

    fn prepare_erase(&mut self, request: Request, review: Review, cx: &mut Context<Self>) -> Result<Value, Error> {
        self.verify_erase_source(review.snapshot, cx)?;
        if self.closing || self.busy || self.failed {
            self.refresh(cx);
            return Err(Error::Server(t("canvasErase.retry")));
        }
        let editor = self.eraser.active.as_mut().unwrap();
        self.eraser.quote = Some(review.quote.clone());
        self.eraser.failed = false;
        let rate = editor.dialog.update(cx, |dialog, cx| dialog.update_quote(review.quote, cx));
        if rate != request.rate {
            return Err(Error::Server(t("canvasErase.changed")));
        }
        let team = review.profile.workspace.as_ref();
        if request.credits > team.map_or(review.profile.credits, |team| team.credits) {
            return Err(Error::Server(t("composer.notEnoughCredits")));
        }
        if let Some(remaining) = team.and_then(|team| team.cap.map(|cap| cap.saturating_sub(team.used).max(0)))
            && request.credits > remaining
        {
            return Err(Error::Server(t_with("errors.team.memberCap", &[("count", remaining.to_string())])));
        }
        let mut body = json!({
            "video": editor.video.url,
            "boxes": request.boxes,
            "precise": request.precise,
            "ranges": request.ranges,
        });
        let id = editor
            .sent
            .as_ref()
            .filter(|(previous, _)| previous == &body)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| format!("{}-{}", self.client_key, new_key()));
        editor.sent = Some((body.clone(), id.clone()));
        body["requestId"] = json!(id);
        Ok(body)
    }

    fn erasure_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.fetching = false;
        self.cancel_close();
        if matches!(error, Error::WorkspaceGone) {
            if !self.denied {
                self.deny_access(cx);
            }
            return;
        }
        if matches!(error, Error::Unauthorized) {
            self.store.update(cx, |_, cx| cx.emit(SessionExpired));
            return;
        }
        if let Some(editor) = &self.eraser.active {
            let message = match error {
                Error::Network(_) | Error::Decode(_) => t("canvasErase.retry"),
                _ if !error.to_string().is_empty() => translate_server(&error.to_string()),
                _ => t(if editor.precise { "errors.generation.preciseFailed" } else { "errors.generation.eraseFailed" }),
            };
            editor.dialog.update(cx, |dialog, cx| dialog.set_pending(false, Some(message), cx));
            self.store.update(cx, |store, cx| store.load_profile(cx));
        }
        cx.notify();
    }

    fn finish_erase(&mut self, reply: &Value, snapshot: Result<Snapshot, Error>, cx: &mut Context<Self>) {
        self.fetching = false;
        let generation = &reply["generation"];
        let id = key(generation);
        let present = snapshot.as_ref().is_ok_and(|snapshot| snapshot.content.nodes.iter().any(|node| node["generation"]["key"] == id));
        let verified = self.verify_erase_source(snapshot, cx);
        if matches!(verified, Err(Error::Unauthorized)) {
            self.store.update(cx, |_, cx| cx.emit(SessionExpired));
            return;
        }
        let Some(editor) = self.eraser.active.take() else { return };
        self.store.update(cx, |store, cx| {
            if let Some(local) = &store.local {
                local.saver.canvas_result(&self.name, id);
            }
            store.load_profile(cx);
        });
        if verified.is_err() {
            self.cancel_close();
            toast::error(cx, t("canvasErase.library"));
        } else if present {
            self.refresh(cx);
        } else if !self.nodes.iter().any(|node| node["generation"]["key"] == id) {
            self.place_refinement(generation, &editor.video.node, cx);
        }
        if self.closing {
            self.close(cx);
        }
        cx.notify();
    }
}
