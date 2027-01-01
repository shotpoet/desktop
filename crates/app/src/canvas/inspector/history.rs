//! 生成节点的版本历史。旧版本按需读取，切换前从画布同步队友的修改

use super::*;
use crate::i18n::local_short_time;
use crate::store::{SessionExpired, assets::thumb};
use crate::ui::wash::Wash as _;
use crate::ui::{dialog, popup};
use futures::{StreamExt as _, stream};
use shotpoet_core::api::Error;

#[derive(Default)]
pub(super) struct History {
    records: HashMap<String, Record>,
    open: Option<Review>,
    toolbar: BoundsCell,
    sidebar: BoundsCell,
    // 从节点角标打开历史时，等检查器换到该节点后再读取
    waiting: Option<(String, BoundsCell)>,
    pub(super) recovery: BoundsCell,
}

struct Review {
    key: String,
    editor: EntityId,
    current: String,
    chosen: Value,
    text: Option<String>,
    script: Option<Value>,
    versions: Vec<String>,
    links: Launch,
    failed: HashSet<String>,
    action: Action,
    anchor: Option<BoundsCell>,
    focus: FocusHandle,
    loading: Option<Task<()>>,
}

impl Review {
    fn same_content(&self, value: &Value) -> bool {
        self.text.as_ref().is_none_or(|text| string(&value["text"]) == text)
            && self.script.as_ref().is_none_or(|script| &value["script"] == script)
    }
}

enum Action {
    Browse,
    Switch(String),
    ConfirmDelete,
    Delete,
}

struct Record {
    model: String,
    time: String,
    credits: Option<(i64, i64)>,
    author: Option<String>,
    cover: Option<String>,
    icon: &'static str,
    pending: bool,
    failed: bool,
}

fn number(index: usize) -> String {
    t_with("canvas.history.version", &[("number", (index + 1).to_string())])
}

impl Record {
    fn read(generation: &Value) -> Self {
        let outputs = array(&generation["outputs"]);
        let mut pending = false;
        let mut ready = false;
        let mut cover = None;
        for output in outputs {
            if !output["deletedAt"].is_null() || !string(&output["error"]).is_empty() || output["status"] == "failed" {
                continue;
            }
            if output["status"] == "succeeded" || output["image"].is_string() || output["audio"].is_string() {
                ready = true;
                let image = output["image"].as_str().or_else(|| (output["kind"] == "image").then(|| string(&output["file"])));
                if let Some(path) = image.filter(|path| path.starts_with("/api/files/")) {
                    cover.get_or_insert_with(|| path.to_owned());
                }
            } else {
                pending = true;
            }
        }
        let created = &generation["createdAt"];
        let time = chrono::DateTime::parse_from_rfc3339(string(created))
            .ok()
            .map(|d| d.to_utc())
            .or_else(|| created.as_i64().and_then(chrono::DateTime::from_timestamp_millis))
            .map(|d| local_short_time(d.with_timezone(&chrono::Local)))
            .unwrap_or_default();
        let member = &generation["member"];
        let author = member["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|name| if member["self"] == true { format!("{name}{}", t("account.team.you")) } else { name.to_owned() });
        Self {
            model: string(&generation["model"]).to_owned(),
            time,
            credits: info::generation_credits(generation),
            author,
            cover,
            icon: match string(&generation["kind"]) {
                "video" => "type-video",
                "audio" => "music",
                _ => "type-image",
            },
            pending,
            failed: !pending && !ready,
        }
    }
}

impl Canvas {
    pub(in crate::canvas) fn history_anchor(&self) -> BoundsCell {
        self.inspector.history.toolbar.clone()
    }

    pub(in crate::canvas) fn show_node_history(&mut self, key: &str, anchor: BoundsCell, cx: &mut Context<Self>) {
        self.select(vec![key.to_owned()], cx);
        self.inspector.history.waiting = Some((key.to_owned(), anchor));
        cx.notify();
    }

    /// 检查器绑定所选节点后调用，打开等待中的版本历史
    pub(super) fn open_waiting_history(&mut self, cx: &mut Context<Self>) {
        if let Some((key, anchor)) = self.inspector.history.waiting.take() {
            self.open_node_history(&key, anchor, cx);
        }
    }

    pub(super) fn node_history_button(&self, node: &Value, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let current = version_key(node);
        let position = array(&node["versions"]).iter().position(|id| id == current);
        let label = position.map(number).unwrap_or_else(|| "—".to_owned());
        let key = string(&node["key"]).to_owned();
        let anchor = self.inspector.history.sidebar.clone();
        div()
            .h_flex()
            .w_full()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().truncate().t_small().text_color(p.secondary).child(t("canvas.history.title")))
            .child(
                div().relative().flex_none().child(anchor.track()).child(
                    button::outline("show-node-history", label)
                        .icon("history")
                        .small()
                        .disabled(!self.owner() || position.is_none())
                        .on_click(cx.listener(move |this, _, _, cx| this.open_node_history(&key, anchor.clone(), cx))),
                ),
            )
            .into_any_element()
    }

    fn version_review(&self, key: &str, action: Action, cx: &mut Context<Self>) -> Option<Review> {
        if !self.owner() || self.selected.len() != 1 || self.selected[0] != key || self.closing || self.inspector.sheet.is_some() {
            return None;
        }
        let node = self.node(key)?;
        let edit = self.inspector.active.as_ref().filter(|edit| edit.matches(node) && !edit.composing(cx))?;
        let current = version_key(node);
        let versions: Vec<_> = array(&node["versions"]).iter().map(|v| string(v).to_owned()).collect();
        if current.is_empty() || versions.len() < 2 || !versions.iter().any(|s| s == current) {
            return None;
        }
        Some(Review {
            key: key.to_owned(),
            editor: edit.editor.entity_id(),
            current: current.to_owned(),
            chosen: node["chosen"].clone(),
            text: matches!(edit.kind.as_str(), "text" | "script").then(|| string(&edit.value["text"]).to_owned()),
            script: (edit.kind == "script").then(|| edit.value["script"].clone()),
            versions,
            links: Launch::version_links(&self.nodes, key),
            failed: HashSet::new(),
            action,
            anchor: None,
            focus: cx.focus_handle(),
            loading: None,
        })
    }

    pub(in crate::canvas) fn can_delete_node_version(&self, node: &Value, cx: &App) -> bool {
        self.owner()
            && !self.busy
            && !self.failed
            && !self.closing
            && !self.in_run(string(&node["key"]))
            && !self.working(string(&node["key"]))
            && !running(node)
            && node["generation"]["sending"] != true
            && self.inspector.sheet.is_none()
            && self
                .inspector
                .active
                .as_ref()
                .is_some_and(|edit| edit.matches(node) && !edit.modified() && edit.save_error.is_none() && !edit.composing(cx))
    }

    pub(in crate::canvas) fn confirm_node_version_deletion(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.selected.first() else { return };
        let Some(review) = self.version_review(key, Action::ConfirmDelete, cx) else { return };
        self.flush_inspector(cx);
        self.inspector.history.open = Some(review);
        cx.notify();
    }

    pub(in crate::canvas) fn open_node_history(&mut self, key: &str, anchor: BoundsCell, cx: &mut Context<Self>) {
        let Some(mut review) = self.version_review(key, Action::Browse, cx) else { return };
        review.anchor = Some(anchor);
        if review.text.is_some() {
            self.flush_inspector(cx);
            self.inspector.history.open = Some(review);
            cx.notify();
            return;
        }
        let Some(node) = self.node(key).filter(|n| n["kind"] == "generation") else { return };
        let record = Record::read(&node["generation"]);
        self.flush_inspector(cx);
        let history = &mut self.inspector.history;
        history.records.retain(|id, item| !item.pending && review.versions.contains(id));
        history.records.insert(review.current.clone(), record);
        let covers = history.records.values().filter_map(|record| record.cover.as_deref()).map(|path| thumb(path, 320)).collect();
        self.store.update(cx, |s, cx| s.ensure_images(covers, cx));
        let mut ids = Vec::new();
        for id in review.versions.iter().rev() {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')) {
                review.failed.insert(id.clone());
            } else if !history.records.contains_key(id) {
                ids.push(id.clone());
            }
        }
        if !ids.is_empty() {
            let client = self.client(cx);
            review.loading = Some(cx.spawn(async move |this, cx| {
                let mut replies = stream::iter(ids)
                    .map(|id| {
                        let client = client.clone();
                        async move {
                            let path = format!("/api/generations/{id}");
                            let reply = shotpoet_core::spawn(async move { client.get::<Value>(&path).await }).await;
                            (id, reply)
                        }
                    })
                    .buffer_unordered(4);
                while let Some((id, result)) = replies.next().await {
                    let received = this.update(cx, |this, cx| {
                        if !this.owner() || this.closing {
                            return false;
                        }
                        let history = &mut this.inspector.history;
                        let Some(review) = &mut history.open else { return false };
                        match result {
                            Ok(Ok(reply)) if reply["generation"]["key"] == id && reply["generation"]["outputs"].is_array() => {
                                let item = Record::read(&reply["generation"]);
                                if let Some(path) = &item.cover {
                                    this.store.update(cx, |s, cx| s.ensure_images(vec![thumb(path, 320)], cx));
                                }
                                if let Some(author) = &item.author {
                                    this.inspector.authors.insert(id.clone(), Some(author.clone()));
                                }
                                history.records.insert(id, item);
                            }
                            Ok(Err(Error::Unauthorized)) => {
                                this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                                return false;
                            }
                            _ => {
                                review.failed.insert(id);
                            }
                        }
                        cx.notify();
                        true
                    });
                    if !matches!(received, Ok(true)) {
                        return;
                    }
                }
            }));
        }
        self.inspector.history.open = Some(review);
        cx.notify();
    }

    fn close_node_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.history.open = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn history_target(&self, review: &Review) -> bool {
        self.owner()
            && !self.closing
            && self.selected.len() == 1
            && self.selected[0] == review.key
            && self.node(&review.key).is_some_and(|node| {
                let versions = array(&node["versions"]);
                version_key(node) == review.current
                    && node["chosen"] == review.chosen
                    && versions.len() == review.versions.len()
                    && versions.iter().zip(&review.versions).all(|(a, b)| a == b)
                    && self.inspector.active.as_ref().is_some_and(|edit| {
                        edit.editor.entity_id() == review.editor
                            && edit.matches(node)
                            && self.inspector.sheet.is_none()
                            && review.same_content(&edit.value)
                            && (edit.saving > 0 || self.busy || self.loading || review.same_content(node))
                    })
            })
    }

    fn can_change_version(&self, review: &Review, cx: &App) -> bool {
        !self.busy
            && !self.failed
            && !self.in_run(&review.key)
            && !self.working(&review.key)
            && self.node(&review.key).is_some_and(|n| !running(n))
            && self.inspector.active.as_ref().is_some_and(|edit| {
                edit.saving == 0
                    && !edit.dirty()
                    && edit.save_error.is_none()
                    && !edit.composing(cx)
                    && (!matches!(review.action, Action::ConfirmDelete | Action::Delete) || !edit.modified())
            })
    }

    fn version_links_current(&self, review: &Review, cx: &App) -> bool {
        review.links == Launch::version_links(&self.nodes, &review.key)
            && !review.links.queued(self)
            && !self.inspector.held.iter().any(|edit| {
                edit.key != review.key
                    && review.links.includes(&edit.key)
                    && self.node(&edit.key).is_some_and(|node| edit.matches(node))
                    && (edit.dirty() || edit.save_error.is_some() || edit.saving > 0 || edit.composing(cx))
            })
    }

    fn request_version(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let history = &self.inspector.history;
        let Some(review) = &history.open else { return };
        let valid = match (&review.action, &action) {
            (Action::Browse, Action::Switch(id)) => {
                if &review.current == id {
                    self.close_node_history(window, cx);
                    return;
                }
                review.versions.contains(id) && (review.text.is_some() || history.records.contains_key(id))
            }
            (Action::ConfirmDelete, Action::Delete) => true,
            _ => return,
        };
        if !valid || !self.history_target(review) || !self.can_change_version(review, cx) {
            self.close_node_history(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return;
        }
        if !self.version_links_current(review, cx) {
            self.close_node_history(window, cx);
            return toast::error(cx, t("canvasVersions.checkDrafts"));
        }
        self.inspector.history.open.as_mut().unwrap().action = action;
        self.load(true, cx);
        cx.notify();
    }

    fn history_row(&self, review: &Review, index: usize, enabled: bool, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let store = self.store.read(cx);
        let id = &review.versions[index];
        let item = self.inspector.history.records.get(id);
        let current = review.current == *id;
        let selected = matches!(&review.action, Action::Switch(v) if v == id);
        if review.text.is_some() {
            let target = id.clone();
            return div()
                .id(("node-history-version", index))
                .h_flex()
                .h(px(40.))
                .px(px(12.))
                .gap(px(10.))
                .items_center()
                .flex_none()
                .rounded(px(10.))
                .when(matches!(review.action, Action::Browse) && (current || enabled), |el| el.wash(p.surface_hover))
                .child(icon(if review.script.is_some() { "agent-script" } else { "text" }, 16, p.secondary))
                .child(div().flex_1().min_w_0().truncate().t_body().child(number(index)))
                .when(current, |r| r.bg(p.alpha1).child(icon("check", 16, p.accent)))
                .when(selected, |r| r.child(div().t_caption().text_color(p.secondary).child(t("canvasVersions.checking"))))
                .when(matches!(review.action, Action::Browse) && (current || enabled), |row| {
                    row.cursor_pointer().on_click(cx.listener(move |this, _, window, cx| {
                        this.request_version(Action::Switch(target.clone()), window, cx);
                    }))
                })
                .into_any_element();
        }
        let retry = review.failed.contains(id);
        let cover = item.and_then(|r| r.cover.as_ref()).and_then(|path| store.image(&thumb(path, 320)).or_else(|| store.image(path)));
        let author = store
            .account
            .workspace
            .as_ref()
            .and_then(|_| item.and_then(|r| r.author.as_deref()).or_else(|| self.inspector.authors.get(id)?.as_deref()));
        let unsaved = self
            .inspector
            .active
            .iter()
            .chain(&self.inspector.held)
            .any(|edit| edit.key == review.key && edit.version == *id && edit.modified());
        let mut description = Vec::new();
        if let Some(record) = item {
            let model = store
                .model(&record.model)
                .map(|m| m.name.as_str())
                .or_else(|| {
                    self.inspector
                        .audio
                        .iter()
                        .chain(&self.inspector.video)
                        .flatten()
                        .find(|m| m["id"] == record.model)
                        .map(|m| string(&m["name"]))
                })
                .unwrap_or(&record.model);
            if record.failed {
                description.push(t("canvas.list.status.failed"));
            } else if record.pending {
                description.push(t("canvas.list.status.running"));
            }
            if !model.is_empty() {
                description.push(model.to_owned());
            }
            if !record.time.is_empty() {
                description.push(record.time.clone());
            }
        } else {
            description.push(t(if retry { "canvas.addTo.loadFailed" } else { "canvas.addTo.loading" }));
        }
        let warning = retry || item.is_some_and(|r| r.failed);
        let credits = item.filter(|record| self.owner() && !record.pending).and_then(|r| r.credits);
        let glyph = item.map_or("history", |r| r.icon);
        let target = id.clone();
        let key = review.key.clone();
        let anchor = review.anchor.clone().unwrap_or_default();
        div()
            .id(("node-history-version", index))
            .h_flex()
            .h(px(if credits.is_some() { 80. } else { 64. }))
            .px(px(8.))
            .gap(px(12.))
            .flex_none()
            .rounded(px(12.))
            .items_center()
            .when(current, |row| row.bg(p.alpha1))
            .when(matches!(review.action, Action::Browse) && (current || (enabled && item.is_some())), |row| {
                row.cursor_pointer().wash(p.surface_hover).on_click(cx.listener(move |this, _, window, cx| {
                    this.request_version(Action::Switch(target.clone()), window, cx);
                }))
            })
            .child(
                div()
                    .flex_none()
                    .size(px(48.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(p.background)
                    .when(cover.is_none(), |d| d.child(icon(glyph, 18, p.secondary)))
                    .children(cover.map(|im| img(im).size_full().object_fit(ObjectFit::Cover))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .v_flex()
                    .gap(px(3.))
                    .child(
                        div()
                            .h_flex()
                            .gap(px(8.))
                            .items_center()
                            .child(div().t_body_strong().flex_none().child(number(index)))
                            .when(unsaved, |d| d.child(div().t_caption().text_color(p.warning).child(t("canvasVersions.draft"))))
                            .children(
                                author.map(|name| div().min_w_0().truncate().t_small().text_color(p.secondary).child(name.to_owned())),
                            ),
                    )
                    .child(
                        div()
                            .truncate()
                            .t_caption()
                            .text_color(if warning { p.warning } else { p.secondary })
                            .child(description.join(" · ")),
                    )
                    .children(credits.map(|(charged, refunded)| {
                        div().t_caption().text_color(p.secondary).child(Self::credit_summary(charged, refunded))
                    })),
            )
            .when(current, |row| row.child(icon("check", 16, p.accent)))
            .when(selected, |row| row.child(div().t_caption().text_color(p.secondary).child(t("canvasVersions.checking"))))
            .when(retry && matches!(review.action, Action::Browse), |row| {
                row.child(button::outline(("retry-history", index), t("common.retry")).small().on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.open_node_history(&key, anchor.clone(), cx);
                    },
                )))
            })
            .into_any_element()
    }

    pub(in crate::canvas) fn node_history_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let review = self.inspector.history.open.as_ref()?;
        if !self.history_target(review) {
            self.close_node_history(window, cx);
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        let enabled = self.can_change_version(review, cx);
        let request = match &review.action {
            Action::Switch(id) => Some((Method::PUT, json!({"generation":id}))),
            Action::Delete => Some((Method::DELETE, Value::Null)),
            _ => None,
        };
        if let Some((method, body)) = request
            && !self.loading
            && !self.refresh_pending
            && !self.busy
        {
            let current = self.version_links_current(review, cx);
            self.close_node_history(window, cx);
            if !current {
                toast::error(cx, t("canvasVersions.checkDrafts"));
            } else if enabled {
                self.save_and_send(method, "version", body, cx);
            } else {
                toast::error(cx, t(if self.failed { "canvas.node.versionFailed" } else { "canvas.history.changed" }));
            }
            return None;
        }
        let p = cx.theme();
        let size = window.viewport_size();
        let anchor = review.anchor.as_ref().map(BoundsCell::get).filter(|bounds| {
            bounds.size.width > px(0.)
                && bounds.size.height > px(0.)
                && bounds.right() > px(0.)
                && bounds.left() < size.width
                && bounds.bottom() > px(0.)
                && bounds.top() < size.height
        });
        let width = if anchor.is_some() { 336f32 } else { 440. };
        let panel = div()
            .id("node-history-dialog")
            .track_focus(&review.focus)
            .w(px(width.min(f32::from(size.width) - 32.)))
            .v_flex()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(if anchor.is_some() { p.popover() } else { p.dialog() });
        let panel = if matches!(review.action, Action::ConfirmDelete | Action::Delete) {
            let index = review.versions.iter().position(|v| v == &review.current)?;
            let title = t_with("canvasVersions.remove", &[("number", (index + 1).to_string())]);
            let message = if review.script.is_some() {
                "canvasVersions.removeScript"
            } else if review.text.is_some() {
                "canvasVersions.removeText"
            } else {
                "canvasInspector.removeVersion"
            };
            panel
                .p(px(28.))
                .gap(px(14.))
                .child(div().t_title().child(title))
                .child(div().t_body().text_color(p.secondary).child(t(message)))
                .when(matches!(review.action, Action::Delete), |d| {
                    d.child(div().t_caption().text_color(p.secondary).child(t("canvasVersions.checking")))
                })
                .child(
                    div()
                        .h_flex()
                        .gap(px(8.))
                        .justify_end()
                        .child(
                            button::outline("keep-node-version", t("common.cancel"))
                                .on_click(cx.listener(|this, _, window, cx| this.close_node_history(window, cx))),
                        )
                        .child(
                            button::danger("remove-node-version", t("common.delete"))
                                .busy(!enabled || matches!(review.action, Action::Delete))
                                .on_click(cx.listener(|this, _, window, cx| this.request_version(Action::Delete, window, cx))),
                        ),
                )
        } else {
            panel
                .when(anchor.is_some(), |d| d.p(px(8.)).gap(px(6.)).rounded(px(16.)))
                .child(
                    div()
                        .h_flex()
                        .gap(px(8.))
                        .px(px(8.))
                        .items_center()
                        .child(div().flex_1().t_body_strong().child(t("canvas.history.title")))
                        .child(
                            button::outline("close-node-history", t("common.close"))
                                .small()
                                .on_click(cx.listener(|this, _, window, cx| this.close_node_history(window, cx))),
                        ),
                )
                .child(
                    div()
                        .id("node-history-list")
                        .max_h(px(430f32.min(f32::from(size.height) - 116.)))
                        .v_flex()
                        .overflow_y_scroll()
                        .children((0..review.versions.len()).rev().map(|i| self.history_row(review, i, enabled, cx))),
                )
        };
        let panel = panel.on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            if event.keystroke.key == "escape" {
                this.close_node_history(window, cx);
            }
            cx.stop_propagation();
        }));
        let target = cx.weak_entity();
        let dismiss = move |window: &mut Window, cx: &mut App| {
            let _ = target.update(cx, |this, cx| this.close_node_history(window, cx));
        };
        let view = if let Some(anchor) = anchor {
            popup::popup(window, cx, anchor, Place::new(Side::Below, Align::End, 8.), panel, dismiss)
        } else {
            dialog::modal(window, p, panel, dismiss)
        };
        if !review.focus.is_focused(window) {
            review.focus.focus(window, cx);
        }
        Some(view)
    }
}
