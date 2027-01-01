//! 连续生成按选中的草稿报价，服务端按依赖关系调度

mod follow;
mod prices;
mod queue;

use super::super::{edit::title, layout::key, sync::Completion};
use super::*;
use crate::ui::wash::Wash as _;
use crate::ui::{dialog, number::integer};

#[derive(Default)]
pub(super) struct RunState {
    latest: Value,
    loading: Option<Task<()>>,
    waiting: HashSet<String>,
    settled: HashSet<String>,
    failures: u8,
    again: bool,
    timer: Option<Task<()>>,
    queue: queue::Queue,
    price_change_at: i64,
    planning: Option<Plan>,
}

struct Plan {
    ids: Vec<String>,
    card: Option<Value>,
    review: Launch,
}

fn versioned(n: &Value) -> bool {
    n["kind"] == "generation" && n["generation"].is_object() && !tool(n)
}

impl Canvas {
    pub(in crate::canvas) fn ancestors(&self, id: &str) -> Vec<String> {
        self.board_order(self.upstream_drafts(vec![id]))
    }

    fn board_order(&self, mut members: HashSet<String>) -> Vec<String> {
        self.nodes.iter().filter_map(|node| members.take(key(node))).collect()
    }

    fn upstream_drafts<'a>(&'a self, mut stack: Vec<&'a str>) -> HashSet<String> {
        let mut found = HashSet::new();
        while let Some(id) = stack.pop() {
            let Some(node) = self.node(id).filter(|n| n["kind"] == "draft" && n["bypass"] != true) else { continue };
            if found.insert(id.to_owned()) {
                stack.extend(array(&node["inputs"]).iter().filter_map(|i| self.input_source(i)).map(|(n, _)| key(n)));
            }
        }
        found
    }

    pub(in crate::canvas) fn descendants(&self, stack: Vec<String>, versions: bool) -> Vec<String> {
        self.collect_descendants(stack, versions, true)
    }

    fn collect_descendants(&self, mut stack: Vec<String>, versions: bool, visible_only: bool) -> Vec<String> {
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        let mut ready = HashSet::new();
        for n in &self.nodes {
            if versions && (!versioned(n) || (visible_only && !self.boxes.contains_key(key(n)))) {
                continue;
            }
            if versions || (n["kind"] == "draft" && n["bypass"] != true) {
                ready.insert(key(n));
            }
            for i in array(&n["inputs"]) {
                children.entry(string(&i["node"])).or_default().push(key(n));
            }
        }
        let mut found = HashSet::new();
        while let Some(id) = stack.pop() {
            if let Some(next) = children.remove(id.as_str()) {
                stack.extend(next.into_iter().map(str::to_owned));
            }
            if ready.contains(id.as_str()) {
                found.insert(id);
            }
        }
        self.board_order(found)
    }

    pub(in crate::canvas) fn request_run(&mut self, cx: &mut Context<Self>) {
        let ids =
            self.selected.iter().filter(|id| self.node(id).is_some_and(|n| n["kind"] == "draft" && n["bypass"] != true)).cloned().collect();
        self.plan_nodes(ids, cx);
    }

    pub(in crate::canvas) fn plan_nodes(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        let mut members = self.upstream_drafts(ids.iter().map(String::as_str).collect());
        members.extend(ids.into_iter().filter(|id| self.node(id).is_some_and(versioned)));
        self.confirm_run(self.board_order(members), None, cx);
    }

    pub(in crate::canvas) fn request_agent_run(&mut self, ids: Vec<String>, card: Value, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || !self.current_run_card(&card) {
            toast::error(cx, t("canvasAgent.activity.changed"));
            return;
        }
        self.confirm_run(ids, Some(card), cx);
    }

    fn confirm_run(&mut self, ids: Vec<String>, card: Option<Value>, cx: &mut Context<Self>) {
        if !self.owner() || ids.is_empty() {
            return;
        }
        self.panel = None;
        self.inspector.ranges.retry();
        let review = Launch::capture(self, ids.iter().map(String::as_str));
        self.inspector.run.planning = Some(Plan { ids, card, review });
        self.store.update(cx, |s, cx| s.load_profile(cx));
        cx.notify();
    }

    pub(in crate::canvas) fn planning(&self) -> bool {
        self.owner() && self.inspector.run.planning.is_some()
    }

    pub(in crate::canvas) fn dismiss_run(&mut self, cx: &mut Context<Self>) {
        self.inspector.run.planning = None;
        cx.notify();
    }

    pub(super) fn credit_issue<'a>(&self, values: impl IntoIterator<Item = &'a Value>, cx: &App) -> Option<String> {
        use shotpoet_core::api::models::pricing_key;
        let store = self.store.read(cx);
        let balance = store.generation_balance();
        let mut idle = store.acct.profile.as_ref().map(|profile| profile.free_credits_by_category.clone()).unwrap_or_default();
        let mut total = 0i64;
        for value in values {
            let Some(estimate) = self.estimated_credits(value, cx) else { continue };
            total = total.saturating_add(estimate);
            let draft = &value["draft"];
            if let Some(model) = store.model(string(&draft["model"])) {
                let tier = pricing_key(string(&draft["resolution"]), string(&draft["quality"]));
                for category in model.free_categories_of(&tier) {
                    if let Some(remaining) = idle.get_mut(category) {
                        *remaining = remaining.saturating_sub(estimate).max(0);
                    }
                }
            }
        }
        if total > balance {
            return Some(t("composer.notEnoughCredits"));
        }
        let unavailable = idle.values().fold(0i64, |n, v| n.saturating_add(*v));
        if total > balance.saturating_sub(unavailable).max(0) {
            return Some(t("canvas.run.freeShort"));
        }
        crate::canvas::media::member_limit(store.account.workspace.as_ref(), total)
    }
}

#[derive(PartialEq)]
struct PlanRow {
    id: String,
    name: String,
    value: Value,
    version: Value,
    unit: Option<i64>,
    amount: Option<i64>,
    blocked: Option<String>,
    reading: bool,
}

impl Canvas {
    fn plan_rows(&self, ids: &[String], cx: &App) -> Vec<PlanRow> {
        let scope: HashSet<_> = ids.iter().map(String::as_str).collect();
        let mut rows = Vec::new();
        let mut seen = HashSet::new();
        let mut blocked_ids = HashSet::new();
        for root in self.nodes.iter().filter(|node| scope.contains(key(node))) {
            let mut pending = vec![(root, false)];
            while let Some((node, visited)) = pending.pop() {
                let id = key(node);
                let inputs = array(&node["inputs"]);
                if !visited {
                    if !seen.insert(id) {
                        continue;
                    }
                    pending.push((node, true));
                    pending.extend(
                        inputs
                            .iter()
                            .rev()
                            .filter_map(|input| self.input_source(input))
                            .filter(|(n, _)| scope.contains(key(n)))
                            .map(|(n, _)| (n, false)),
                    );
                    continue;
                }
                if !matches!(string(&node["kind"]), "draft" | "generation") || node["bypass"] == true || tool(node) {
                    blocked_ids.insert(id);
                    continue;
                }
                let value = self.run_fields(node);
                let blocked =
                    if array(&value["inputs"]).iter().any(|i| self.input_source(i).is_none_or(|(n, _)| blocked_ids.contains(key(n)))) {
                        Some(t("canvas.run.blocked.source"))
                    } else {
                        self.run_blocked(node, &value, ids, cx)
                    };
                if blocked.is_some() {
                    blocked_ids.insert(id);
                }
                let text = array(&value["draft"]["prompt"]).iter().filter_map(Value::as_str).collect::<String>();
                let name = if text.trim().is_empty() || !string(&node["name"]).is_empty() { title(node) } else { text.replace('\n', " ") };
                rows.push(PlanRow {
                    id: id.to_owned(),
                    name,
                    version: node["generation"]["key"].clone(),
                    unit: self.price_of(&value, cx),
                    amount: self.estimated_credits(&value, cx),
                    reading: blocked.is_none() && self.reading_length(&value, cx).is_some(),
                    value,
                    blocked,
                });
            }
        }
        rows
    }

    fn plan_issue(&self, rows: &[PlanRow], cx: &App) -> Option<String> {
        if self
            .inspector
            .run
            .planning
            .as_ref()
            .and_then(|p| p.card.as_ref())
            .is_some_and(|card| !self.agent_enabled(cx) || !self.current_run_card(card))
        {
            return Some(t("canvasAgent.activity.changed"));
        }
        if let Some(notice) = self.store.read(cx).generation_notice() {
            return Some(notice);
        }
        let ready = rows.iter().filter(|row| row.blocked.is_none());
        if self.inspector.run.latest["status"] == "running" {
            return Some(t("canvas.run.active"));
        }
        if ready.clone().count() > 100 {
            return Some(t_with("canvas.run.tooMany", &[("max", "100".into())]));
        }
        let reading = ready.clone().any(|row| row.reading);
        self.credit_issue(ready.map(|row| &row.value), cx).or_else(|| reading.then(|| t("canvas.run.reading")))
    }

    fn start_plan(&mut self, shown: &[PlanRow], cx: &mut Context<Self>) {
        let Some(Plan { ids, card, review }) = &self.inspector.run.planning else { return };
        if !self.owner() || self.busy || self.loading {
            return;
        }
        let rows = self.plan_rows(ids, cx);
        if shown != rows || *review != Launch::capture(self, ids.iter().map(String::as_str)) || self.plan_issue(&rows, cx).is_some() {
            self.dismiss_run(cx);
            toast::error(cx, t("canvas.run.reason.changed"));
            return;
        }
        let ready = rows.iter().filter(|row| row.blocked.is_none());
        let members: Vec<_> = ready.clone().map(|row| json!({"node":row.id,"maxUnitCredits":row.unit})).collect();
        if !members.is_empty() {
            let path = card.as_ref().map_or_else(|| self.endpoint("runs"), |c| format!("/api/agent/runs/{}/start", key(c)));
            let review = Launch::capture(self, ready.map(|row| row.id.as_str()));
            let completion = card.clone().map(Completion::AgentRun);
            self.dismiss_run(cx);
            self.flush_inspector(cx);
            self.send_launch(path, json!({"members":members}), review, completion, cx);
        }
    }

    pub(in crate::canvas) fn run_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.owner() {
            return None;
        }
        let ids = self.inspector.run.planning.as_ref()?.ids.clone();
        if !self.focus.is_focused(window) {
            self.focus.focus(window, cx);
        }
        self.probe_run_media(&ids, cx);
        let rows = self.plan_rows(&ids, cx);
        for (kind, needs) in [("audio", self.inspector.audio.is_none()), ("videoEdit", self.inspector.video.is_none())] {
            if needs && rows.iter().any(|row| row.value["draft"][kind].is_object()) {
                self.fetch_fixed_models(cx);
                break;
            }
        }
        let p = cx.theme();
        let balance = self.store.read(cx).generation_balance();
        let size = window.viewport_size();
        let mut list = div().id("run-rows").max_h(px((f32::from(size.height) - 284.).max(72.))).min_h_0().overflow_y_scroll().v_flex();
        for field in ["audio", "videoEdit"] {
            let mut drafts = rows.iter().map(|row| &row.value["draft"]).filter(|draft| draft[field].is_object()).peekable();
            if drafts.peek().is_some() {
                let missing = drafts.any(|draft| self.fixed_missing(draft));
                if let Some(retry) = self.fixed_retry(field == "audio", missing, cx) {
                    list = list.child(div().v_flex().flex_none().pb(px(6.)).child(retry));
                }
            }
        }
        let mut total = Some(0i64);
        let mut count = 0;
        for (idx, row) in rows.iter().enumerate() {
            let draft = &row.value["draft"];
            let mut info = [string(&draft["model"]), string(&draft["resolution"]), string(&draft["quality"]), string(&draft["ratio"])]
                .into_iter()
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>()
                .join(" · ");
            if let Some(seconds) = draft["duration"].as_i64().filter(|i| *i > 0) {
                info.push_str(&format!(" · {}", t_with("composer.seconds", &[("seconds", seconds.to_string())])));
            }
            if let Some(outputs) = draft["outputs"].as_i64().filter(|i| *i > 1) {
                info.push_str(&format!(" × {outputs}"));
            }
            let id = row.id.clone();
            let (detail, price, color) = if let Some(reason) = &row.blocked {
                (reason.clone(), t("canvas.run.blocked.label"), p.warning)
            } else {
                total = total.and_then(|sum| sum.checked_add(row.amount?));
                count += 1;
                let price = if row.reading { Some(t("canvas.run.reading")) } else { self.quote_label(&row.value, cx) };
                (info, price.unwrap_or_default(), p.secondary)
            };
            list = list.child(
                div()
                    .id(("plan-row", idx))
                    .h_flex()
                    .flex_none()
                    .items_center()
                    .rounded(px(10.))
                    .gap(px(12.))
                    .p(px(10.))
                    .when(self.boxes.contains_key(&id), |row| {
                        row.cursor_pointer().wash(p.surface_hover).on_click(cx.listener(move |this, _, window, cx| {
                            this.dismiss_run(cx);
                            this.reveal(id.clone(), window, cx);
                        }))
                    })
                    .child(div().t_small().text_color(p.tertiary).child((idx + 1).to_string()))
                    .child(
                        div()
                            .v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap(px(4.))
                            .child(div().t_body_strong().truncate().child(row.name.clone()))
                            .child(div().t_small().text_color(color).child(detail)),
                    )
                    .child(div().t_small().text_color(color).child(price)),
            );
        }
        if rows.is_empty() {
            list = list.child(div().t_body().text_color(p.secondary).child(t("canvas.run.removedNode")));
        }
        let issue = self.plan_issue(&rows, cx);
        let waiting = issue.is_some();
        let disabled = issue.is_some() || self.busy || self.loading || self.inspector.catalog.pending.is_some();
        let panel = div()
            .v_flex()
            .w(px(560f32.min(f32::from(size.width) - 32.)))
            .p(px(28.))
            .gap(px(16.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(div().t_title().child(t("canvas.run.title")))
            .child(list)
            .child(
                div()
                    .h_flex()
                    .justify_between()
                    .border_t_1()
                    .border_color(p.border)
                    .pt(px(12.))
                    .t_body_strong()
                    .child(format!("{}  {} {}", t("canvas.run.balance"), integer(balance), t("common.credits")))
                    .children(total.map(|total| format!("{}  {} {}", t("canvas.run.total"), integer(total), t("common.credits")))),
            )
            .children(issue.map(|text| div().t_small().text_color(p.warning).child(text)))
            .child(
                div()
                    .h_flex()
                    .gap(px(8.))
                    .justify_end()
                    .child(button::outline("cancel-plan", t(if count == 0 { "common.close" } else { "common.cancel" })).on_click(
                        cx.listener(|_, _, window, cx| {
                            dialog::leave_in(window, cx, |this, window, cx| {
                                this.dismiss_run(cx);
                                this.focus.focus(window, cx);
                            });
                        }),
                    ))
                    .when(count > 0, |panel| {
                        panel.child(
                            button::dark("confirm-plan", t_with("canvas.run.start", &[("count", count.to_string())]))
                                .disabled(disabled)
                                .busy(waiting)
                                .on_click(cx.listener(move |this, _, _, cx| this.start_plan(&rows, cx))),
                        )
                    }),
            );
        let target = cx.entity().downgrade();
        Some(dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |_, cx| {
                dialog::leave_in(window, cx, |this, window, cx| {
                    this.dismiss_run(cx);
                    this.focus.focus(window, cx);
                });
            });
        }))
    }
}
