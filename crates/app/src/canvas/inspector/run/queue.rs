//! 来源更新和连续生成队列。只在本机记录已关闭的结果

use super::*;
use crate::canvas::{edit::custom_title, surface::named_tool};
use crate::i18n::translate_server;
use crate::ui::wash::Wash as _;
use crate::ui::{popup, tooltip};

#[derive(Default)]
pub(super) struct Queue {
    target: BoundsCell,
    open: bool,
    closed: bool,
}

fn closed_file() -> std::path::PathBuf {
    shotpoet_core::paths::data_dir().join("canvas-runs-closed.json")
}

fn read_closed() -> Vec<String> {
    std::fs::read(closed_file()).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default()
}

impl Queue {
    pub(super) fn reset(&mut self, id: &str) {
        self.open = false;
        self.closed = !id.is_empty() && read_closed().iter().any(|v| v == id);
    }

    fn close(&mut self, id: &str) {
        self.open = false;
        self.closed = true;
        let mut closed = read_closed();
        closed.retain(|v| v != id);
        closed.push(id.to_owned());
        let file = closed_file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(file, json!(&closed[closed.len().saturating_sub(50)..]).to_string());
    }
}

fn unlaunched(member: &Value) -> bool {
    matches!(string(&member["status"]), "skipped" | "failed")
}

fn member_text(member: &Value) -> String {
    let state = match string(&member["status"]) {
        "waiting" if member["reason"] == "limited" => "canvas.run.state.limited",
        "waiting" => "canvas.run.state.waiting",
        "launching" => "canvas.run.state.launching",
        _ => match string(&member["reason"]) {
            "price_changed" => "canvas.run.reason.priceChanged",
            "changed" => "canvas.run.reason.changed",
            "error" => "canvas.run.reason.error",
            "source_failed" => "canvas.run.reason.sourceFailed",
            "source_skipped" => "canvas.run.reason.sourceSkipped",
            "source_draft" => "canvas.run.reason.sourceDraft",
            "stopped" => "canvas.run.reason.stopped",
            "removed" => "canvas.run.reason.removed",
            "rejected" if !string(&member["message"]).is_empty() => {
                return t_with("canvas.run.reason.rejected", &[("message", translate_server(string(&member["message"])))]);
            }
            _ if member["status"] == "skipped" => "canvas.run.state.skipped",
            _ => "canvas.run.state.failed",
        },
    };
    t(state)
}

fn member_title(node: &Value) -> String {
    if let Some(name) = custom_title(node) {
        return name.to_owned();
    }
    let parts = &node["generation"]["prompt"];
    let prompt = prompt::content(if parts.is_null() { &node["draft"]["prompt"] } else { parts });
    let text = prompt.text().trim();
    if text.is_empty() { t("canvas.labels.draft") } else { text.replace('\n', " ") }
}

impl RunState {
    pub(super) fn shown(&self) -> Option<&Value> {
        let run = &self.latest;
        let active = run["status"] == "running";
        let unfinished = || array(&run["members"]).iter().any(|m| unlaunched(m) && m["reason"] != "stopped");
        (!key(run).is_empty() && (active || (!self.queue.closed && unfinished()))).then_some(run)
    }
}

impl Canvas {
    pub(in crate::canvas) fn member_status(&self, id: &str) -> Option<String> {
        if !self.owner() {
            return None;
        }
        let run = self.inspector.run.shown()?;
        let member = array(&run["members"]).iter().find(|m| m["node"] == id && m["status"] != "launched")?;
        Some(t_with("canvas.run.inQueue", &[("state", member_text(member))]))
    }

    fn stale_nodes(&self, visible_only: bool) -> Vec<String> {
        self.nodes
            .iter()
            .filter(|n| (!visible_only || self.boxes.contains_key(key(n))) && !self.stale_sources(n).is_empty())
            .map(|n| key(n).to_owned())
            .collect()
    }

    fn retry_members(&self, run: &Value) -> Vec<String> {
        let stale = self.collect_descendants(self.stale_nodes(false), true, false).into_iter().collect::<HashSet<_>>();
        array(&run["members"])
            .iter()
            .filter(|m| unlaunched(m))
            .filter_map(|m| self.node(string(&m["node"])))
            .filter(|n| (n["kind"] == "draft" && n["bypass"] != true) || stale.contains(key(n)))
            .map(|n| key(n).to_owned())
            .collect()
    }

    fn stale_control(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let count = self.stale_nodes(true).len();
        if count == 0 {
            return None;
        }
        let p = cx.theme();
        let label = t_with("canvas.stale.count", &[("count", count.to_string())]);
        let badge = div()
            .absolute()
            .top_0()
            .right_0()
            .min_w(px(14.))
            .h(px(14.))
            .px(px(3.))
            .rounded_full()
            .bg(p.warning)
            .text_color(p.inverse)
            .text_center()
            .t_tag()
            .tabular()
            .child(count.to_string());
        Some(
            named_tool("refresh-updated-results", "sync", label, false, p)
                .relative()
                .child(badge)
                .on_click(cx.listener(|this, _, _, cx| {
                    let ids = this.descendants(this.stale_nodes(true), true);
                    this.plan_nodes(ids, cx);
                }))
                .into_any_element(),
        )
    }

    pub(in crate::canvas) fn run_control(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stale = self.stale_control(cx);
        let Some(run) = self.inspector.run.shown() else { return stale };
        let p = cx.theme();
        let members = array(&run["members"]);
        let launched = members.iter().filter(|m| m["status"] == "launched").count();
        let total = members.len();
        let warning = members.iter().any(unlaunched);
        let label = t_with("canvas.run.progress", &[("launched", launched.to_string()), ("total", total.to_string())]);
        let queue = &self.inspector.run.queue;
        let id = key(run).to_owned();
        let toggle = div()
            .id("canvas-run-progress")
            .relative()
            .h(px(34.))
            .min_w(px(44.))
            .px(px(6.))
            .flex_none()
            .h_flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .cursor_pointer()
            .when(queue.open, |el| el.bg(p.alpha2))
            .wash(p.surface_hover)
            .t_caption()
            .tabular()
            .text_color(if warning { p.warning } else { p.primary })
            .child(format!("{launched}/{total}"))
            .child(queue.target.track())
            .tooltip(tooltip::text(label.clone()))
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.current_run(&id).is_some() {
                    this.inspector.run.queue.open = true;
                    cx.notify();
                }
            }));

        let mut row = div().h_flex().flex_none().gap(px(6.)).items_center().children(stale).child(toggle);
        if run["status"] == "running" {
            let id = key(run).to_owned();
            row = row.child(button::outline("stop-canvas-run", t("canvas.run.stop")).small().disabled(self.busy).on_click(cx.listener(
                move |this, _, _, cx| {
                    if !this.busy && this.current_run(&id).is_some_and(|run| run["status"] == "running") {
                        this.send(Method::POST, format!("/api/canvas/runs/{id}/stop"), Value::Null, cx);
                    }
                },
            )));
        }
        if queue.open {
            let target = queue.target.get();
            let height = (window.viewport_size().height - target.bottom() - px(28.)).clamp(px(90.), px(480.));
            let menu = self.run_menu(run, label, height, cx);
            let this = cx.weak_entity();
            row = row.child(popup::popup(window, cx, target, Place::new(Side::Below, Align::End, 12.).menu(), menu, move |window, cx| {
                let _ = this.update(cx, |this, cx| this.dismiss_queue(window, cx));
            }));
        }
        Some(row.into_any_element())
    }

    fn current_run(&self, id: &str) -> Option<&Value> {
        self.inspector.run.shown().filter(|run| self.owner() && key(run) == id)
    }

    fn dismiss_queue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.run.queue.open = false;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn run_menu(&self, run: &Value, label: String, height: Pixels, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut list = div()
            .id("canvas-run-list")
            .w(px(320.))
            .max_h(height)
            .overflow_y_scroll()
            .v_flex()
            .p(px(6.))
            .rounded(px(16.))
            .shadow(p.popover())
            .bg(p.surface)
            .child(div().p(px(8.)).flex_none().t_caption().text_color(p.tertiary).truncate().child(label));
        for member in array(&run["members"]).iter().filter(|m| m["status"] != "launched") {
            list = list.child(self.run_member(key(run), member, cx));
        }
        if run["status"] != "running" {
            let retry = key(run).to_owned();
            let close = retry.clone();
            let prices = self.run_prices(cx);
            let refresh = prices.outdated();
            let action = if prices.loading {
                "canvas.run.refreshingPrices"
            } else if refresh {
                "canvas.run.refreshPrices"
            } else {
                "canvas.run.retry"
            };
            let disabled = self.busy || prices.loading || self.retry_members(run).is_empty();
            list = list
                .child(div().my(px(5.)).flex_none().h(px(1.)).bg(p.border))
                .child(queue_action("retry-canvas-run", t(action), disabled, p).when(!disabled, |el| {
                    el.on_click(cx.listener(move |this, _, window, cx| {
                        let Some(run) = this.current_run(&retry).filter(|r| r["status"] != "running" && !this.busy) else { return };
                        let prices = this.run_prices(cx);
                        if prices.loading || prices.outdated() != refresh {
                            return;
                        }
                        if refresh {
                            return this.refresh_run_prices(prices, cx);
                        }
                        let ids = this.retry_members(run);
                        this.dismiss_queue(window, cx);
                        this.plan_nodes(ids, cx);
                    }))
                }))
                .child(queue_action("hide-canvas-run", t("common.close"), false, p).on_click(cx.listener(move |this, _, window, cx| {
                    if this.current_run(&close).is_some_and(|run| run["status"] != "running") {
                        this.inspector.run.queue.close(&close);
                        this.dismiss_queue(window, cx);
                    }
                })));
        }
        list.into_any_element()
    }

    fn run_member(&self, run: &str, member: &Value, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let run = run.to_owned();
        let id = string(&member["node"]).to_owned();
        let node = self.node(&id);
        let title = node.map_or_else(|| t("canvas.run.removedNode"), member_title);
        let mut state = member_text(member);
        let visible = node.is_some() && self.boxes.contains_key(&id);
        if node.is_some() && !visible {
            state.push_str(&format!(" · {}", t("canvas.comments.hidden")));
        }
        let issue = unlaunched(member);
        div()
            .id(SharedString::from(format!("run-member-{run}-{id}")))
            .flex_none()
            .px(px(8.))
            .rounded(px(10.))
            .when(issue || !visible, |el| el.v_flex().py(px(6.)).gap(px(2.)))
            .when(!issue && visible, |el| el.h_flex().h(px(34.)).items_center().gap(px(8.)))
            .when(visible, |el| el.wash(p.surface_hover))
            .child(
                div()
                    .min_w_0()
                    .when(!issue && visible, |el| el.flex_1())
                    .t_body()
                    .truncate()
                    .text_color(if visible { p.primary } else { p.tertiary })
                    .child(title),
            )
            .child(div().flex_none().t_caption().text_color(if issue { p.warning } else { p.tertiary }).child(state))
            .when(visible, |el| {
                el.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                    let Some(current) = this.current_run(&run) else { return };
                    if this.boxes.contains_key(&id)
                        && array(&current["members"]).iter().any(|m| m["node"] == id && m["status"] != "launched")
                    {
                        this.inspector.run.queue.open = false;
                        this.reveal(id.clone(), window, cx);
                    }
                }))
            })
            .into_any_element()
    }
}

fn queue_action(id: &'static str, label: String, disabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .px(px(8.))
        .py(px(6.))
        .rounded(px(10.))
        .t_body()
        .truncate()
        .when(!disabled, |el| el.cursor_pointer().wash(p.surface_hover))
        .text_color(if disabled { p.tertiary } else { p.primary })
        .tooltip(tooltip::text(label.clone()))
        .child(label)
}
