//! 精修提交前后都要核对原件，卡片指定的结果可以与节点当前展示的结果不同

use super::*;
use crate::canvas::media::Scope;
use shotpoet_core::api::{account::Profile, library::UploadFile};

struct Order {
    node: String,
    index: Option<u64>,
    original: Value,
    bill: Bill,
    paint: Option<(Entity<repaint::Repaint>, repaint::Prepare)>,
}

struct Check {
    quote: Value,
    profile: Profile,
    snapshot: Result<Snapshot, Error>,
    files: Vec<UploadFile>,
}

fn stamp(node: &Value, index: Option<u64>) -> Option<Value> {
    let out = selected(node, index)?;
    Some(json!([
        node["kind"],
        node["frame"],
        node["generation"]["key"],
        node["chosen"],
        out["id"],
        out["file"],
        out["image"],
        out["video"],
        out["width"],
        out["height"],
        out["fps"]
    ]))
}

fn changed() -> Error {
    Error::Server(t("canvas.history.changed"))
}

impl Order {
    fn valid(&self, canvas: &Canvas, snapshot: &Snapshot) -> bool {
        let same = |n: &Value| stamp(n, self.index).as_ref() == Some(&self.original);
        canvas.selected.as_slice() == std::slice::from_ref(&self.node)
            && canvas.node(&self.node).is_some_and(same)
            && canvas.media_source(snapshot, &self.node).is_some_and(same)
    }

    fn current(&self, canvas: &Canvas, cx: &App) -> bool {
        if let Some((paint, mask)) = &self.paint {
            return matches!(canvas.studio.editor(), Some(Editor::Paint(e)) if e == *paint)
                && paint.read(cx).submission(cx).is_some_and(|s| s.body == self.bill.body && s.prepare == *mask);
        }
        canvas.studio.review.as_ref().is_some_and(|review| {
            review.valid(canvas)
                && !review.prompt.read(cx).is_composing()
                && review.bill(&canvas.studio.quote, cx).as_ref() == Ok(&self.bill)
        })
    }
}

impl Scope {
    async fn refinement_check(&self, mask: Option<(repaint::Prepare, Arc<Image>)>) -> Result<Check, Error> {
        let files = if let Some((prepare, image)) = mask {
            tokio::task::spawn_blocking(move || prepare.files(&image.bytes))
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or_else(|| Error::Server(t("canvas.picture.failed")))?
        } else {
            vec![]
        };
        let profile = self.profile().await?;
        let quote = self.client.get::<Value>("/api/refinement").await?;
        if !quote["credits"].is_object() {
            return Err(Error::Server(t("canvasRefine.noQuote")));
        }
        Ok(Check { quote, profile, snapshot: self.snapshot().await, files })
    }
}

impl Canvas {
    pub(in crate::canvas::photo) fn refine(&mut self, paint: Entity<repaint::Repaint>, event: &repaint::Submit, cx: &mut Context<Self>) {
        if self.studio.saving {
            return;
        }
        let target = self.studio.active.as_ref().filter(|target| {
            self.owner() && self.photo_output(target).is_some() && matches!(self.studio.editor(), Some(Editor::Paint(e)) if e == paint)
        });
        let Some(target) = target else {
            paint.update(cx, |s, cx| s.reset_busy(cx));
            return toast::error(cx, t("canvas.history.changed"));
        };
        let total = event.body["maxUnitCredits"].as_i64().unwrap_or_default();
        let bill = Bill { body: event.body.clone(), total };
        let index = self.studio.pin.as_ref().map(|p| p.index);
        self.send_refinement(target.node.clone(), index, bill, Some((paint, event.prepare.clone())), cx);
    }

    pub(super) fn send_refinement(
        &mut self,
        node: String,
        index: Option<u64>,
        bill: Bill,
        paint: Option<(Entity<repaint::Repaint>, repaint::Prepare)>,
        cx: &mut Context<Self>,
    ) {
        let original = self.node(&node).filter(|_| !self.in_run(&node)).and_then(|n| stamp(n, index));
        let mask = paint.as_ref().and_then(|(_, mask)| Some((mask.clone(), self.studio.image.clone()?)));
        let Some(original) = original.filter(|_| !self.busy && !self.failed && !self.closing && paint.is_some() == mask.is_some()) else {
            if let Some((paint, _)) = paint {
                paint.update(cx, |s, cx| s.reset_busy(cx));
            }
            return toast::error(cx, t("canvas.history.changed"));
        };
        let order = Order { node, index, original, bill, paint };
        let epoch = self.access_epoch;
        let scope = Scope::new(self, cx);
        self.studio.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let first = scope.clone();
            let check = shotpoet_core::spawn(async move { first.refinement_check(mask).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(t("canvasRefine.noQuote"))));
            let Ok(Some((body, files))) = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return None;
                }
                let checked = check.and_then(|check| this.prepare_refinement(&order, &scope, check, cx));
                match checked {
                    Ok(submission) => Some(submission),
                    Err(error) => {
                        this.refinement_failed(&order, error, cx);
                        None
                    }
                }
            }) else {
                return;
            };
            let send = scope.clone();
            let result = shotpoet_core::spawn(async move {
                let reply = if files.is_empty() {
                    send.client.post::<_, Value>("/api/refinements", &body).await?
                } else {
                    send.client.canvas_refine(&body, &files).await?
                };
                Ok((reply, send.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvasRefine.retrySubmit"))));
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                this.studio.saving = false;
                if !scope.current(this, cx) {
                    return this.refinement_failed(&order, Error::WorkspaceGone, cx);
                }
                match result {
                    Ok((reply, snapshot)) => this.finish_refinement(&order, &reply, snapshot, cx),
                    Err(error) => this.refinement_failed(&order, error, cx),
                }
            });
        })
        .detach();
    }

    fn prepare_refinement(
        &mut self,
        order: &Order,
        scope: &Scope,
        check: Check,
        cx: &mut Context<Self>,
    ) -> Result<(Value, Vec<UploadFile>), Error> {
        let snapshot = self.check_media_access(check.snapshot, cx)?;
        if !scope.current(self, cx) || !self.studio.saving || self.busy || self.closing || self.failed || !order.valid(self, &snapshot) {
            self.load(true, cx);
            return Err(changed());
        }
        self.apply_refinement_quote(check.quote, cx);
        if !order.current(self, cx) {
            return Err(Error::Server(t("canvasRefine.changed")));
        }
        Scope::check_funds(&check.profile, order.bill.total)?;
        let mask = order.paint.as_ref().map(|(_, mask)| mask);
        let mut body = order.bill.body.clone();
        let request = self
            .studio
            .sent
            .as_ref()
            .filter(|(before, previous, _)| *before == body && previous.as_ref() == mask)
            .map(|(_, _, id)| id.clone())
            .unwrap_or_else(|| format!("{}-{}", self.client_key, new_key()));
        self.studio.sent = Some((body.clone(), mask.cloned(), request.clone()));
        body["requestId"] = json!(request);
        Ok((body, check.files))
    }

    fn refinement_failed(&mut self, order: &Order, error: Error, cx: &mut Context<Self>) {
        self.studio.saving = false;
        self.cancel_close();
        cx.notify();
        if matches!(error, Error::Unauthorized) {
            self.store.update(cx, |_, cx| cx.emit(SessionExpired));
            return;
        }
        if !self.owner() || self.denied {
            return;
        }
        if matches!(error, Error::WorkspaceGone) {
            return self.deny_access(cx);
        }
        let message = match error {
            Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. } => t("canvasRefine.retrySubmit"),
            _ => crate::store::chat::failure_text(&error, &t("canvas.picture.failed")),
        };
        if let Some((paint, _)) = &order.paint {
            paint.update(cx, |s, cx| s.reset_busy(cx));
            toast::error(cx, message);
        } else if let Some(review) = &mut self.studio.review {
            review.error = Some(message);
        }
        self.store.update(cx, |s, cx| s.load_profile(cx));
    }

    fn finish_refinement(&mut self, order: &Order, reply: &Value, snapshot: Result<Snapshot, Error>, cx: &mut Context<Self>) {
        let verified = self.check_media_access(snapshot, cx);
        if (!self.owner() || self.denied)
            && let Err(error) = verified
        {
            return self.refinement_failed(order, error, cx);
        }
        if !self.record_media_result(reply, cx) {
            return self.refinement_failed(order, Error::Server(t("canvasRefine.retrySubmit")), cx);
        }
        let generation = &reply["generation"];
        let exists = self.nodes.iter().any(|n| n["generation"]["key"] == generation["key"])
            || verified.as_ref().is_ok_and(|s| s.content.nodes.iter().any(|n| n["generation"]["key"] == generation["key"]));
        let valid = verified.as_ref().is_ok_and(|s| order.valid(self, s)) && order.current(self, cx);
        if let Some((paint, _)) = &order.paint {
            paint.update(cx, |s, cx| s.reset_busy(cx));
        }
        self.close_photo(exists || valid, cx);
        if exists {
            self.studio.sent = None;
            self.load(true, cx);
        } else if valid {
            self.studio.sent = None;
            self.place_refinement(generation, &order.node, cx);
        } else {
            toast::error(cx, t("canvasRefine.detached"));
            self.load(true, cx);
        }
        cx.notify();
    }
}
