//! 取消以当前生成版本为准。画布快照不含发起人和所属项目，只有生成详情可以授权

use super::controls::label;
use super::*;
use crate::canvas::{layout::key, media::Scope, panels::row};
use crate::store::SessionExpired;
use shotpoet_core::api::Error;

pub(super) fn generation_key(record: &Value) -> Option<&str> {
    record["key"].as_str().filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
}

pub(super) fn member_name(record: &Value) -> Option<String> {
    let member = &record["member"];
    let name = member["name"].as_str()?.trim();
    (!name.is_empty()).then(|| if member["self"] == true { format!("{name}{}", t("account.team.you")) } else { name.to_owned() })
}

fn pending(output: &Value) -> bool {
    matches!(string(&output["status"]), "pending" | "running" | "queued")
}

fn waiting(output: &Value) -> bool {
    pending(output)
        && output["deletedAt"].is_null()
        && string(&output["error"]).is_empty()
        && string(&output["image"]).is_empty()
        && (output["kind"] != "audio" || string(&output["file"]).is_empty())
        && matches!(string(&output["stage"]), "preparing" | "moderating" | "queued")
}

fn waiting_generation(record: &Value) -> bool {
    record["agent"].is_null()
        && record["sending"] != true
        && record["member"]["self"] != false
        && array(&record["outputs"]).iter().any(waiting)
}

fn cancellable(record: &Value, team: bool) -> bool {
    waiting_generation(record) && (record["member"]["self"] == true || (!team && record["member"].is_null()))
}

pub(super) fn generation_error(node: &Value) -> Option<String> {
    let outputs = array(&node["generation"]["outputs"]);
    let error = outputs.iter().find_map(|o| o["error"].as_str().filter(|text| !text.is_empty()))?;
    let mut message = crate::i18n::translate_server(error);
    let refund = outputs.iter().filter_map(|o| o["refundedCredits"].as_i64().filter(|n| *n > 0)).fold(0i64, i64::saturating_add);
    if refund > 0 {
        let credits = t_with("common.creditsRefunded", &[("count", refund.to_string()), ("amount", crate::ui::number::integer(refund))]);
        message.push_str(&format!(" · {credits}"));
    }
    Some(message)
}

#[derive(Clone)]
struct Cancel {
    node: String,
    version: String,
}

impl Cancel {
    fn matches(&self, node: &Value) -> bool {
        key(node) == self.node
            && node["kind"] == "generation"
            && node["generation"]["key"] == self.version
            && waiting_generation(&node["generation"])
    }

    fn current(&self, canvas: &Canvas, cx: &App) -> bool {
        canvas.can_import(cx)
            && !canvas.failed
            && !canvas.in_run(&self.node)
            && canvas.selected.len() == 1
            && canvas.selected[0] == self.node
            && canvas.node(&self.node).is_some_and(|node| self.matches(node))
            && canvas.inspector.cancellable.contains(&self.version)
    }
}

impl Canvas {
    pub(in crate::canvas) fn remember_generation(&mut self, record: &Value, cx: &mut Context<Self>) {
        let Some(id) = generation_key(record) else { return };
        let team = self.store.read(cx).account.workspace.is_some();
        let mut changed = if cancellable(record, team) {
            self.inspector.cancellable.insert(id.to_owned())
        } else {
            self.inspector.cancellable.remove(id)
        };
        if team {
            let name = member_name(record);
            if self.inspector.authors.get(id) != Some(&name) {
                self.inspector.authors.insert(id.to_owned(), name);
                changed = true;
            }
        }
        if changed {
            cx.notify();
        }
    }

    pub(in crate::canvas) fn forget_cancellation(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.inspector.cancellable.remove(id) {
            cx.notify();
        }
    }

    fn cancellation(&self, node: &Value, cx: &App) -> Option<Cancel> {
        let version = generation_key(&node["generation"])?;
        let cancel = Cancel { node: key(node).to_owned(), version: version.to_owned() };
        cancel.current(self, cx).then_some(cancel)
    }

    pub(in crate::canvas) fn cancel_action(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Option<Stateful<Div>> {
        if self.busy || self.fetching {
            return None;
        }
        let cancel = self.cancellation(node, cx)?;
        Some(
            row("cancel-generation", "close", t("agent.assets.cancelGeneration"), p)
                .on_click(cx.listener(move |this, _, _, cx| this.cancel_generation(cancel.clone(), cx))),
        )
    }

    pub(in crate::canvas) fn generation_stage(&self, node: &Value, output: &Value) -> &'static str {
        if self.inspector.cancelling.as_deref() == Some(key(&node["generation"])) && waiting(output) {
            return "canvasGeneration.cancelling";
        }
        match string(&output["stage"]) {
            "preparing" => "canvasGeneration.preparing",
            "moderating" => "canvasGeneration.moderating",
            "queued" => "canvasGeneration.queued",
            "revising" => "canvasGeneration.revising",
            "retrying" => "canvasGeneration.retrying",
            "saving" => "canvasGeneration.saving",
            "merging" => "canvasGeneration.merging",
            _ if node["kind"] == "generation" => "agent.assets.generating",
            _ => "canvas.list.status.running",
        }
    }

    pub(super) fn generation_progress(&self, mut footer: Div, node: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let record = &node["generation"];
        let outputs = array(&record["outputs"]);
        let output = outputs.iter().find(|o| waiting(o)).or_else(|| outputs.iter().find(|o| pending(o))).unwrap_or(&Value::Null);
        footer = footer.child(label(t(self.generation_stage(node, output)), p));
        if self.inspector.cancelling.as_deref() == Some(key(record)) {
            return footer;
        }
        if let Some(cancel) = self.cancellation(node, cx) {
            if outputs.iter().any(|o| pending(o) && !waiting(o)) {
                footer = footer.child(label(t("canvasGeneration.partial"), p));
            }
            footer = footer.child(
                button::outline("canvas-cancel-generation", t("agent.assets.cancelGeneration"))
                    .disabled(self.busy || self.fetching)
                    .on_click(cx.listener(move |this, _, _, cx| this.cancel_generation(cancel.clone(), cx))),
            );
        }
        footer
    }

    fn cancel_generation(&mut self, cancel: Cancel, cx: &mut Context<Self>) {
        self.panel = None;
        if self.busy || self.fetching || !cancel.current(self, cx) {
            cx.notify();
            return;
        }
        self.busy = true;
        self.revision += 1;
        self.watch = None;
        self.inspector.cancelling = Some(cancel.version.clone());
        let scope = Scope::new(self, cx);
        let epoch = self.access_epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let path = format!("/api/generations/{}", cancel.version);
            let check = scope.clone();
            let detail = path.clone();
            let review = shotpoet_core::spawn(async move {
                let team = check.profile().await?.workspace.is_some();
                let latest = check.client.get::<Value>(&detail).await?;
                Ok::<_, Error>((latest, team, check.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let Ok(ready) = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return false;
                }
                let review = review.and_then(|(latest, team, snapshot)| {
                    let snapshot = this.check_media_access(snapshot, cx)?;
                    let record = &latest["generation"];
                    if !scope.current(this, cx)
                        || !cancel.current(this, cx)
                        || key(record) != cancel.version
                        || !cancellable(record, team)
                        || !snapshot.content.nodes.iter().any(|node| cancel.matches(node))
                    {
                        return Err(Error::Server(t("canvasGeneration.changed")));
                    }
                    Ok(())
                });
                if let Err(error) = review {
                    if epoch == this.access_epoch {
                        this.cancel_finished(Err(error), cx);
                    } else if matches!(error, Error::Unauthorized) {
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    return false;
                }
                true
            }) else {
                return;
            };
            if !ready {
                return;
            }
            let result = shotpoet_core::spawn(async move { scope.client.call::<Value>(Method::POST, &format!("{path}/cancel")).await })
                .await
                .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                if epoch == this.access_epoch {
                    this.cancel_finished(result.map(|_| ()), cx);
                }
            });
        })
        .detach();
    }

    fn cancel_finished(&mut self, result: Result<(), Error>, cx: &mut Context<Self>) {
        if let Some(id) = self.inspector.cancelling.take() {
            self.inspector.cancellable.remove(&id);
        }
        if let Err(error) = result {
            self.cancel_close();
            let message = match error {
                Error::Unauthorized | Error::WorkspaceGone => {
                    self.deny_access(cx);
                    if matches!(error, Error::Unauthorized) {
                        self.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    return;
                }
                Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. } => t("canvasGeneration.unconfirmed"),
                Error::Status { message, .. } if message == "The generation has already started and can't be cancelled" => {
                    t("canvasGeneration.changed")
                }
                _ if !error.to_string().is_empty() => crate::i18n::translate_server(&error.to_string()),
                _ => t("agent.assets.cancelFailed"),
            };
            toast::error(cx, message);
        }
        self.refresh_after_cancel(cx);
    }
}
