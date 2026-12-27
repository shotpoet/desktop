//! 连续生成的队列和节点分开返回。已发起的成员在对应版本同步前保留占用状态

use super::*;
use crate::canvas::sync::save_retry_delay;
use crate::store::SessionExpired;
use shotpoet_core::api::Error;

#[derive(serde::Deserialize)]
struct Latest {
    run: Value,
}

impl Canvas {
    pub(in crate::canvas) fn in_run(&self, id: &str) -> bool {
        let run = &self.inspector.run.latest;
        self.syncing_result(id)
            || run["status"] == "running"
                && array(&run["members"]).iter().any(|m| m["node"] == id && matches!(string(&m["status"]), "waiting" | "launching"))
    }

    pub(in crate::canvas::inspector) fn syncing_result(&self, id: &str) -> bool {
        self.inspector.run.waiting.contains(id)
    }

    /// 完整重读后以服务器上的当前版本为准，其他成员可能已切换或移除版本
    pub(in crate::canvas) fn settle_run_nodes(&mut self, full: bool) {
        let run = &mut self.inspector.run;
        let mut waiting = HashSet::new();
        for member in array(&run.latest["members"]) {
            let id = string(&member["node"]);
            let version = string(&member["generation"]);
            if member["status"] != "launched" || version.is_empty() || run.settled.contains(id) {
                continue;
            }
            let Some(node) = self.node_index.get(id).and_then(|&i| self.nodes.get(i)) else { continue };
            if node["kind"] == "draft"
                || node["kind"] == "generation"
                    && key(&node["generation"]) != version
                    && !array(&node["versions"]).iter().any(|v| v == version)
                    && !(full && run.waiting.contains(id))
            {
                waiting.insert(id.to_owned());
            } else {
                run.settled.insert(id.to_owned());
            }
        }
        run.waiting = waiting;
    }

    fn apply_run(&mut self, latest: Value, cx: &mut Context<Self>) -> bool {
        let run = &mut self.inspector.run;
        if run.latest == latest {
            return false;
        }
        if key(&run.latest) != key(&latest) {
            run.settled.clear();
            run.waiting.clear();
        }
        let was_waiting = !run.waiting.is_empty();
        run.latest = latest;
        if array(&run.latest["members"]).iter().any(|m| m["reason"] == "price_changed") {
            self.store.update(cx, |s, cx| s.load_models(cx));
        }
        self.settle_run_nodes(false);
        cx.notify();
        !was_waiting && !self.inspector.run.waiting.is_empty()
    }

    pub(in crate::canvas) fn run_written(&mut self, latest: &Value, cx: &mut Context<Self>) {
        if !self.owner() || key(latest).is_empty() {
            return;
        }
        let run = &mut self.inspector.run;
        run.loading = None;
        run.again = false;
        self.full_pending |= self.apply_run(latest.clone(), cx);
        if run_polling(&self.inspector.run) {
            self.poll_run(Duration::from_secs(2), cx);
        }
    }

    fn poll_run(&mut self, delay: Duration, cx: &mut Context<Self>) {
        if self.inspector.run.timer.is_some() {
            return;
        }
        self.inspector.run.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                let run = &mut this.inspector.run;
                run.timer = None;
                if run.waiting.is_empty() || run.failures > 0 {
                    this.refresh_run(cx);
                } else if this.owner() && !this.denied && !this.failed && !this.client(cx).workspace_gone() {
                    this.load(true, cx);
                }
            });
        }));
    }

    pub(in crate::canvas) fn refresh_run(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || self.board.is_empty() || self.denied || self.client(cx).workspace_gone() {
            return;
        }
        let path = self.endpoint("run");
        let run = &mut self.inspector.run;
        if run.loading.is_some() {
            run.again = true;
            return;
        }
        if run.failures > 0 && run.timer.is_some() {
            return;
        }
        let client = self.store.read(cx).client.clone();
        let epoch = self.access_epoch;
        run.again = false;
        run.loading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.get::<Latest>(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch || !this.owner() || this.denied {
                    return;
                }
                let run = &mut this.inspector.run;
                run.loading = None;
                let latest = match result {
                    Ok(Ok(data)) if data.run.is_null() || (!key(&data.run).is_empty() && data.run["members"].is_array()) => data.run,
                    Ok(Err(err @ (Error::Unauthorized | Error::WorkspaceGone))) => {
                        this.deny_access(cx);
                        if matches!(err, Error::Unauthorized) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                        return;
                    }
                    failure => {
                        let delay = match failure {
                            Ok(Ok(_)) | Ok(Err(Error::Decode(_))) | Err(_) => Duration::from_secs(4),
                            Ok(Err(error)) => {
                                let Some(delay) = save_retry_delay(&error, run.failures) else { return };
                                delay
                            }
                        };
                        run.failures = run.failures.saturating_add(1);
                        run.timer = None;
                        this.poll_run(delay, cx);
                        return;
                    }
                };
                run.failures = 0;
                let changed = run.latest["status"] == "running" && run.latest != latest;
                let reload = this.apply_run(latest, cx);
                if this.inspector.run.again {
                    this.refresh_run(cx);
                } else if run_polling(&this.inspector.run) {
                    this.poll_run(Duration::from_secs(2), cx);
                } else {
                    this.inspector.run.timer = None;
                }
                if reload || changed {
                    this.load(reload, cx);
                }
            });
        }));
    }
}

fn run_polling(run: &RunState) -> bool {
    run.latest["status"] == "running" || !run.waiting.is_empty()
}
