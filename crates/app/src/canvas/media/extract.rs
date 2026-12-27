//! 裁剪、切图与视频截取共用原件核对。上传成功后由画布写入队列再次检查来源

use super::*;

#[derive(Clone)]
pub(in crate::canvas) struct Derivative {
    original: Original,
    frame: Option<Value>,
    auto: bool,
}

impl Derivative {
    pub(in crate::canvas) fn capture(canvas: &Canvas, original: Original) -> Option<Self> {
        if !original.present(canvas) {
            return None;
        }
        let node = canvas.node(&original.node)?;
        let frame = if let Some(id) = node["frame"].as_str().filter(|id| !id.is_empty()) {
            Some(canvas.frames.iter().find(|f| key(f) == id && f["collapsed"] != true)?.clone())
        } else {
            None
        };
        Some(Self { original, frame, auto: canvas.auto })
    }

    fn checks(&self, auto: bool, node: Option<&Value>, frames: &[Value]) -> bool {
        let Some(node) = node else { return false };
        if auto != self.auto || !self.original.matches(node) {
            return false;
        }
        let id = node["frame"].as_str().unwrap_or_default();
        let Some(frame) = &self.frame else { return id.is_empty() };
        key(frame) == id
            && frames.iter().any(|current| {
                key(current) == id
                    && current["collapsed"] != true
                    && (current["locked"] == true) == (frame["locked"] == true)
                    && (auto || ["x", "y", "w", "h"].iter().all(|field| current[*field].as_f64() == frame[*field].as_f64()))
            })
    }

    fn current(&self, canvas: &Canvas) -> bool {
        let id = &self.original.node;
        canvas.owner() && !canvas.in_run(id) && canvas.boxes.contains_key(id) && self.checks(canvas.auto, canvas.node(id), &canvas.frames)
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        let node = snapshot.content.nodes.iter().find(|n| key(n) == self.original.node);
        self.checks(snapshot.board["mode"] == "auto", node, &snapshot.content.frames)
    }
}

impl Canvas {
    pub(in crate::canvas) fn derive_media(
        &mut self,
        original: Original,
        work: impl Future<Output = (Vec<(usize, Upload)>, Option<Error>)> + Send + 'static,
        finish: impl FnOnce(&mut Self, bool, &[usize], &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = Derivative::capture(self, original) else {
            finish(self, false, &[], cx);
            return toast::error(cx, t("canvas.history.changed"));
        };
        let scope = Scope::new(self, cx);
        let epoch = self.access_epoch;
        self.fetching = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let verify = scope.clone();
            let snapshot = shotpoet_core::spawn(async move {
                verify.profile().await?;
                verify.snapshot().await
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvas.addTo.failed"))));
            let Ok(check) = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return Err(Error::WorkspaceGone);
                }
                if matches!(snapshot, Err(Error::Unauthorized)) {
                    this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                }
                let snapshot = this.check_media_access(snapshot, cx)?;
                if !scope.current(this, cx) {
                    return Err(Error::WorkspaceGone);
                }
                if !source.current(this) || !source.matches(&snapshot) {
                    this.load(true, cx);
                    return Err(Error::Server(t("canvas.history.changed")));
                }
                Ok(())
            }) else {
                return;
            };
            let (assets, error) = match check {
                Ok(()) => shotpoet_core::spawn(work).await.unwrap_or_else(|_| (vec![], Some(Error::Server(t("canvas.addTo.failed"))))),
                Err(error) => (vec![], Some(error)),
            };
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                this.fetching = false;
                if !scope.current(this, cx) || matches!(error, Some(Error::WorkspaceGone | Error::Unauthorized)) {
                    if matches!(error, Some(Error::Unauthorized)) {
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    return this.deny_access(cx);
                }
                let attached = source.current(this);
                let (saved, assets): (Vec<_>, Vec<_>) = assets.into_iter().unzip();
                finish(this, error.is_none() && !assets.is_empty(), &saved, cx);
                if let Some(error) = error {
                    this.cancel_close();
                    let message = match error {
                        _ if !saved.is_empty() => t_with("canvas.extract.partial", &[("count", saved.len().to_string())]),
                        Error::Status { status: 500.., .. } => t("errors.http.internal"),
                        Error::RateLimited { .. } => t("errors.http.tooManyRequests"),
                        _ => crate::store::chat::failure_text(&error, &t("canvas.addTo.failed")),
                    };
                    toast::error(cx, message);
                }
                if !assets.is_empty() {
                    if attached {
                        let nodes = this.extracted_nodes(&source.original, assets, false, cx);
                        if !nodes.is_empty() {
                            this.send_derived(nodes, source, false, cx);
                        }
                    } else {
                        for upload in &assets {
                            this.save_uploaded(upload, cx);
                        }
                        this.cancel_close();
                        toast::error(cx, t("canvas.extract.detached"));
                    }
                }
                if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
