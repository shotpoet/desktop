//! 连续生成按选中的草稿报价，服务端按依赖关系调度

use super::super::layout::key;
use super::*;
use crate::ui::{dialog, number::integer};

#[derive(Default)]
pub(super) struct RunState {
    latest: Value,
    loading: bool,
    again: bool,
    timer: Option<Task<()>>,
    closed: String,
}

impl Canvas {
    pub(in crate::canvas) fn in_run(&self, id: &str) -> bool {
        let run = &self.inspector.run.latest;
        run["status"] == "running"
            && array(&run["members"]).iter().any(|m| m["node"] == id && matches!(string(&m["status"]), "waiting" | "launching"))
    }

    pub(in crate::canvas) fn refresh_run(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        let path = self.endpoint("run");
        let run = &mut self.inspector.run;
        if run.loading {
            run.again = true;
            return;
        }
        run.loading = true;
        run.again = false;
        run.timer = None;
        let client = self.store.read(cx).client.clone();
        cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move { client.get::<Value>(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                let run = &mut this.inspector.run;
                run.loading = false;
                let mut changed = false;
                if let Ok(Ok(reply)) = reply
                    && run.latest != reply["run"]
                {
                    changed = run.latest["status"] == "running";
                    run.latest = reply["run"].clone();
                    cx.notify();
                }
                if run.again {
                    this.refresh_run(cx);
                } else if run.latest["status"] == "running" {
                    run.timer = Some(cx.spawn(async |this, cx| {
                        cx.background_executor().timer(Duration::from_secs(2)).await;
                        let _ = this.update(cx, |this, cx| this.refresh_run(cx));
                    }));
                }
                if changed {
                    this.refresh(cx);
                }
            });
        })
        .detach();
    }

    pub(in crate::canvas) fn run_control(&self, cx: &Context<Self>) -> AnyElement {
        let run = &self.inspector.run.latest;
        if self.read_only || run.is_null() || key(run) == self.inspector.run.closed {
            return div().into_any_element();
        }
        let members = array(&run["members"]);
        let row = div().h_flex().items_center().gap(px(6.)).t_caption().text_color(cx.theme().secondary);
        if run["status"] == "running" {
            let launched = members.iter().filter(|m| m["status"] == "launched").count();
            let path = format!("/api/canvas/runs/{}/stop", key(run));
            return row
                .child(t_with("canvas.run.progress", &[("launched", launched.to_string()), ("total", members.len().to_string())]))
                .child(
                    button::outline("stop-canvas-run", t("canvas.run.stop"))
                        .small()
                        .disabled(self.busy)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(Method::POST, path.clone(), Value::Null, cx))),
                )
                .into_any_element();
        }
        let remaining: Vec<_> = members
            .iter()
            .filter(|m| matches!(string(&m["status"]), "failed" | "skipped") && m["reason"] != "stopped")
            .filter_map(|m| self.node(string(&m["node"])))
            .filter(|n| n["kind"] == "draft")
            .map(|n| key(n).to_owned())
            .collect();
        if remaining.is_empty() {
            return div().into_any_element();
        }
        row.child(button::outline("retry-canvas-run", t("canvas.run.reconfirm")).small().disabled(self.busy).on_click(cx.listener(
            move |this, _, _, cx| {
                this.select(remaining.clone(), cx);
                this.request_run(cx);
            },
        )))
        .child(
            div()
                .id("hide-canvas-run")
                .p(px(4.))
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(cx.theme().surface_hover))
                .child(icon("close", 14, cx.theme().secondary))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector.run.closed = key(&this.inspector.run.latest).to_owned();
                    cx.notify();
                })),
        )
        .into_any_element()
    }

    pub(in crate::canvas) fn request_run(&mut self, cx: &mut Context<Self>) {
        let ids =
            self.selected.iter().filter(|id| self.node(id).is_some_and(|n| n["kind"] == "draft" && n["bypass"] != true)).cloned().collect();
        self.confirm_run(ids, self.endpoint("runs"), cx);
    }

    pub(in crate::canvas) fn request_agent_run(&mut self, ids: Vec<String>, card: String, cx: &mut Context<Self>) {
        self.confirm_run(ids, format!("/api/agent/runs/{card}/start"), cx);
    }

    fn confirm_run(&mut self, ids: Vec<String>, path: String, cx: &mut Context<Self>) {
        if self.read_only || self.busy {
            return;
        }
        if self.inspector.run.latest["status"] == "running" {
            toast::error(cx, t("canvas.run.active"));
            return;
        }
        if ids.is_empty() {
            return;
        }
        if ids.len() > 100 {
            toast::error(cx, t_with("canvas.run.tooMany", &[("max", "100".to_owned())]));
            return;
        }
        let mut members = Vec::new();
        let mut snapshots = Vec::new();
        let mut total = Some(0i64);
        let mut rates = Vec::new();
        for id in &ids {
            let Some(node) = self.node(id) else { return };
            if running(node) || self.in_run(id) {
                toast::error(cx, t("canvas.run.blocked.running"));
                return;
            }
            let value = fields(node);
            let draft = &value["draft"];
            if array(&draft["prompt"]).iter().any(|part| part["mark"].is_number()) {
                toast::error(cx, t("canvas.run.blocked.marks"));
                return;
            }
            if let Some(problem) = self.blocked_draft(&value, &ids, cx) {
                if draft["audio"].is_object() || draft["videoEdit"].is_object() {
                    let kind = if draft["audio"].is_object() { "audio" } else { "video" };
                    self.fetch_fixed_models(kind, cx);
                }
                toast::error(cx, problem);
                return;
            }
            let Some(unit) = self.draft_price(node, cx) else { return };
            total = total.and_then(|sum| sum.checked_add(self.estimated_credits(&value, cx)?));
            if let Some(label) = self.quote_label(&value, cx) {
                rates.push(format!("{} · {label}", string(&draft["model"])));
            }
            snapshots.push((id.clone(), node["generation"]["key"].clone(), value));
            members.push(json!({"node":id,"maxUnitCredits":unit}));
        }
        let balance = self.store.read(cx).account.credits;
        if total.is_some_and(|amount| amount > balance) {
            toast::error(cx, t("composer.notEnoughCredits"));
            return;
        }
        let price = if let Some(total) = total {
            format!("{}  {} {}", t("canvas.run.total"), integer(total), t("common.credits"))
        } else {
            rates.sort();
            rates.dedup();
            rates.join("\n")
        };
        let text = format!("{price}\n{}  {} {}", t("canvas.run.balance"), integer(balance), t("common.credits"));
        let target = cx.entity().downgrade();
        let selected = self.selected.clone();
        dialog::confirm(
            cx,
            dialog::Confirm {
                title: t("canvas.run.title").into(),
                text: text.into(),
                ok: t_with("canvas.run.start", &[("count", members.len().to_string())]).into(),
                danger: false,
                on_ok: std::rc::Rc::new(move |_, cx| {
                    let _ = target.update(cx, |this, cx| {
                        if this.read_only || this.busy || this.selected != selected {
                            return;
                        }
                        if snapshots.iter().any(|(id, version, expected)| {
                            this.node(id).is_none_or(|n| {
                                running(n) || n["generation"]["key"] != *version || n["bypass"] == true || fields(n) != *expected
                            })
                        }) {
                            toast::error(cx, t("canvas.run.reason.changed"));
                            return;
                        }
                        this.flush_inspector(cx);
                        this.send(Method::POST, path.clone(), json!({"members":members}), cx);
                    });
                }),
            },
        );
    }
}
