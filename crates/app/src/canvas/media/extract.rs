//! 裁剪、切图、视频截取与代码成片共用来源核对。上传成功后由画布写入队列再次检查来源

use super::*;

#[derive(Clone)]
pub(in crate::canvas) struct Placement {
    pub(in crate::canvas) id: String,
    frame: Option<Value>,
    auto: bool,
}

impl Placement {
    pub(in crate::canvas) fn capture(canvas: &Canvas, id: &str) -> Option<Self> {
        let node = canvas.node(id)?;
        let frame = if let Some(id) = node["frame"].as_str().filter(|id| !id.is_empty()) {
            Some(canvas.frames.iter().find(|f| key(f) == id && f["collapsed"] != true)?.clone())
        } else {
            None
        };
        Some(Self { id: id.to_owned(), frame, auto: canvas.auto })
    }

    fn checks(&self, auto: bool, node: &Value, frames: &[Value]) -> bool {
        if auto != self.auto {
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

    pub(in crate::canvas) fn local<'a>(&self, canvas: &'a Canvas) -> Option<&'a Value> {
        let node = canvas.node(&self.id)?;
        (canvas.owner()
            && !canvas.in_run(&self.id)
            && canvas.boxes.contains_key(&self.id)
            && self.checks(canvas.auto, node, &canvas.frames))
        .then_some(node)
    }

    pub(in crate::canvas) fn remote<'a>(&self, snapshot: &'a Snapshot) -> Option<&'a Value> {
        let node = snapshot.content.nodes.iter().find(|n| key(n) == self.id)?;
        self.checks(snapshot.board["mode"] == "auto", node, &snapshot.content.frames).then_some(node)
    }
}

#[derive(Clone)]
pub(in crate::canvas) enum Source {
    Media(Original),
    Motion(inspector::MotionSource),
}

impl From<Original> for Source {
    fn from(original: Original) -> Self {
        Self::Media(original)
    }
}

impl From<inspector::MotionSource> for Source {
    fn from(motion: inspector::MotionSource) -> Self {
        Self::Motion(motion)
    }
}

#[derive(Clone)]
pub(in crate::canvas) struct Derivative {
    source: Source,
    placement: Placement,
}

impl Derivative {
    pub(in crate::canvas) fn capture(canvas: &Canvas, input: impl Into<Source>) -> Option<Self> {
        let source = input.into();
        let id = match &source {
            Source::Media(original) if original.present(canvas) => &original.node,
            Source::Motion(motion) if motion.current(canvas) => &motion.node,
            _ => return None,
        };
        let placement = Placement::capture(canvas, id)?;
        Some(Self { source, placement })
    }

    pub(in crate::canvas) fn current(&self, canvas: &Canvas) -> bool {
        self.placement.local(canvas).is_some_and(|node| match &self.source {
            Source::Media(original) => original.matches(node),
            Source::Motion(motion) => motion.current(canvas),
        })
    }

    /// 用户仍停在原节点上，没有选中其他节点，也没有打开编辑窗口
    pub(in crate::canvas) fn watched(&self, canvas: &Canvas) -> bool {
        canvas.selected.iter().all(|id| *id == self.placement.id)
            && canvas.viewer.is_none()
            && !canvas.studio.active()
            && !canvas.eraser.active()
    }

    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        self.placement.remote(snapshot).is_some_and(|node| match &self.source {
            Source::Media(original) => original.matches(node),
            Source::Motion(motion) => motion.matches(node, snapshot),
        })
    }
}

impl Canvas {
    pub(in crate::canvas) fn derive_media(
        &mut self,
        original: impl Into<Source>,
        op: Op,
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
        let slot = self.slots.take(&source.placement.id, op);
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
                drop(slot);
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
                        let mut frames = vec![];
                        let nodes = match &source.source {
                            Source::Media(original) if original.columns > 0 => {
                                let shape = assets.first().map(|asset| (asset.output.width, asset.output.height));
                                let (nodes, sheet) = this.sheet_nodes(original, &saved, assets, cx);
                                if let (Some(frame), Some((w, h)), false) = (sheet.first(), shape, this.auto) {
                                    let columns: HashSet<_> = saved.iter().map(|cell| cell % original.columns).collect();
                                    let ratio = crate::canvas::manage::grids::near_ratio(w as f32 / h.max(1) as f32);
                                    this.start_grid(key(frame), ratio, columns.len(), saved.len());
                                }
                                frames = sheet;
                                nodes
                            }
                            Source::Media(original) => this.extracted_nodes(original, assets, false, cx),
                            Source::Motion(motion) => {
                                for asset in &assets {
                                    this.save_uploaded(asset, cx);
                                }
                                this.derived_nodes(&motion.node, 0, assets, false, cx)
                            }
                        };
                        if !nodes.is_empty() {
                            this.send_derived(nodes, frames, source, false, cx);
                        }
                    } else {
                        for upload in &assets {
                            this.save_uploaded(upload, cx);
                        }
                        this.cancel_close();
                        toast::error(
                            cx,
                            t(match source.source {
                                Source::Media(_) => "canvas.extract.detached",
                                Source::Motion(_) => "canvasMotion.moved",
                            }),
                        );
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
