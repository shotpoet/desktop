//! 从当前工作区的资源或预览结果添加到另一块画布。已有的节点保留目标画布的选用结果

use super::*;
use crate::ui::wash::Wash as _;
use media::Scope;
use shotpoet_core::api::canvas_projects::CanvasProject;

#[derive(Clone)]
struct Source {
    node: Option<String>,
    entry: Value,
    asset: String,
}

pub(super) struct Transfer {
    scope: Scope,
    source: Source,
    search: Entity<InputState>,
    loading: Option<Task<()>>,
    projects: Vec<CanvasProject>,
    retry: Option<CanvasProject>,
    error: Option<String>,
    saving: bool,
}

fn changed() -> Error {
    Error::Server(t("canvas.history.changed"))
}

fn valid_key(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn failed() -> Error {
    Error::Server(t("canvas.addTo.failed"))
}

impl Source {
    fn matches(&self, node: &Value) -> bool {
        if self.entry["kind"] == "asset" {
            let out = &node["upload"]["output"];
            return node["kind"] == "asset" && out["id"] == self.asset && out["deletedAt"].is_null() && out["pending"] != true;
        }
        node["kind"] == "generation" && node["generation"]["key"] == self.entry["generation"]
    }

    fn index(&self, generation: &Value) -> Result<usize, Error> {
        if generation["key"] == self.entry["generation"]
            && let Some(index) = array(&generation["outputs"]).iter().position(|out| out["id"] == self.asset && layout::output_ready(out))
        {
            return Ok(index);
        }
        Err(changed())
    }

    fn current(&self, canvas: &Canvas) -> bool {
        self.node.as_ref().is_none_or(|id| {
            canvas
                .node(id)
                .is_some_and(|node| self.matches(node) && (self.entry["kind"] == "asset" || self.index(&node["generation"]).is_ok()))
        })
    }

    async fn prepare(&self, scope: &Scope, target: Option<&CanvasProject>) -> Result<Value, Error> {
        scope.profile().await?;
        if let Some(target) = target {
            let projects = scope.client.canvas_projects().await?;
            if !projects.iter().any(|item| item.key == target.key && item.board == target.board && item.name == target.name) {
                return Err(changed());
            }
        }
        let mut body = self.entry.clone();
        if let Some(id) = &self.node {
            let snapshot = scope.snapshot().await?;
            let node = snapshot.content.nodes.iter().find(|n| key(n) == id && self.matches(n)).ok_or_else(changed)?;
            if body["kind"] == "generation" {
                body["chosen"] = json!(self.index(&node["generation"])?);
            }
        } else if let Some(id) = body["generation"].as_str() {
            if !valid_key(id) {
                return Err(changed());
            }
            let record = scope.client.get::<Value>(&format!("/api/generations/{id}")).await?;
            body["chosen"] = json!(self.index(&record["generation"])?);
        }
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        Ok(body)
    }

    async fn place(&self, scope: &Scope, target: &CanvasProject, body: &Value) -> Result<&'static str, Error> {
        if !valid_key(&target.board) {
            return Err(changed());
        }
        let path = format!("/api/canvas/boards/{}/nodes", target.board);
        match scope.client.canvas_write(&scope.key, Method::POST, &path, body).await {
            Ok((201, node)) if self.matches(&node) && output(&node)["id"] == self.asset => Ok("canvas.added"),
            Ok((201, _)) => Ok("canvasTransfer.checkResult"),
            Ok((200, node)) if self.matches(&node) => Ok("canvas.alreadyAdded"),
            Ok(_) => Err(failed()),
            Err(e @ (Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 400..=499, .. })) => Err(e),
            Err(error) => {
                // 回执不明时只读复核，保留队友刚放入的同一生成
                let update = scope.client.canvas_delta(&scope.key, &target.board, 0).await;
                if update.is_ok_and(|d| d.content.nodes.iter().any(|node| self.matches(node))) {
                    Ok("canvas.alreadyAdded")
                } else {
                    Err(error)
                }
            }
        }
    }
}

impl Canvas {
    pub(super) fn transfer_saving(&self) -> bool {
        self.transfer.as_ref().is_some_and(|state| state.saving)
    }

    pub(super) fn transfer_output(&mut self, id: &str, index: usize, asset: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node(id) else { return };
        let entry = if node["kind"] == "asset" {
            json!({"kind":"asset", "asset":asset})
        } else {
            json!({"kind":"generation", "generation":node["generation"]["key"], "chosen":index})
        };
        self.open_transfer(Some(id.to_owned()), entry, asset.to_owned(), window, cx);
    }

    pub(super) fn open_transfer(&mut self, node: Option<String>, entry: Value, asset: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_import(cx) || self.transfer.is_some() || asset.is_empty() {
            return;
        }
        let source = Source { node, entry, asset };
        if !source.current(self) {
            return toast::error(cx, t("canvas.history.changed"));
        }
        self.flush_inspector(cx);
        self.dismiss_node_info(cx);
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("canvasTransfer.search")));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        self.focus.focus(window, cx);
        self.transfer = Some(Transfer {
            scope: Scope::new(self, cx),
            source,
            search,
            loading: None,
            projects: vec![],
            retry: None,
            error: None,
            saving: false,
        });
        self.refresh_destinations(cx);
    }

    fn refresh_destinations(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.transfer else { return };
        if state.saving || state.loading.is_some() {
            return;
        }
        let client = state.scope.client.clone();
        state.error = None;
        state.loading = Some(cx.spawn(async move |this, cx| {
            let projects = shotpoet_core::spawn(async move { client.canvas_projects().await }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.transfer.as_ref().is_some_and(|s| s.scope.current(this, cx)) {
                    this.transfer = None;
                    cx.notify();
                    return;
                }
                let state = this.transfer.as_mut().unwrap();
                state.loading = None;
                match projects {
                    Ok(Ok(items)) => {
                        state.projects = items.into_iter().filter(|p| valid_key(&p.board) && p.board != this.board).collect();
                        state.projects.sort_by_key(|p| std::cmp::Reverse(p.updated_at));
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => state.error = Some(t("canvas.projects.loadFailed")),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn send_result(&mut self, destination: Option<CanvasProject>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(state) = &self.transfer else { return };
        if state.saving || state.loading.is_some() || self.closing || !state.scope.current(self, cx) {
            return;
        }
        self.focus.focus(window, cx);
        if !state.source.current(self) {
            self.transfer = None;
            return toast::error(cx, t("canvas.history.changed"));
        }
        let source = state.source.clone();
        let scope = state.scope.clone();
        let state = self.transfer.as_mut().unwrap();
        state.saving = true;
        state.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let prepared = {
                let (scope, source, project) = (scope.clone(), source.clone(), destination.clone());
                shotpoet_core::spawn(async move { source.prepare(&scope, project.as_ref()).await }).await.unwrap_or_else(|_| Err(failed()))
            };
            let ready =
                this.update(cx, |this, cx| this.transfer_saving() && scope.current(this, cx) && source.current(this)).unwrap_or(false);
            let creating = destination.is_none();
            let (project, result) = match prepared {
                Err(error) => (None, Err(error)),
                Ok(_) if !ready => (None, Err(changed())),
                Ok(body) => {
                    let sender = scope.clone();
                    let name = t("agent.projects.untitled");
                    shotpoet_core::spawn(async move {
                        let project = match destination {
                            Some(project) => project,
                            None => match sender.client.create_canvas_project(&name).await {
                                Ok(created) => created,
                                Err(error) => return (None, Err(error)),
                            },
                        };
                        let result = source.place(&sender, &project, &body).await;
                        (Some(project), result)
                    })
                    .await
                    .unwrap_or_else(|_| (None, Err(failed())))
                }
            };
            let _ = this.update(cx, |this, cx| {
                if !scope.current(this, cx) {
                    this.transfer = None;
                    this.cancel_close();
                    cx.notify();
                    return;
                }
                let Some(state) = &mut this.transfer else { return };
                state.saving = false;
                match (project, result) {
                    (Some(project), Ok(key)) => {
                        this.transfer = None;
                        toast::show(cx, t_with(key, &[("name", project.name)]), key != "canvasTransfer.checkResult");
                    }
                    (_, Err(Error::Unauthorized)) => {
                        this.transfer = None;
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    (project, Err(error)) => {
                        let mut text = crate::store::chat::failure_text(&error, &t("canvas.addTo.failed"));
                        if let Some(created) = project.filter(|p| creating || state.retry.as_ref().is_some_and(|r| r.key == p.key)) {
                            text = t_with("canvasTransfer.partial", &[("name", created.name.clone())]);
                            state.retry = Some(created);
                        }
                        state.error = Some(text);
                        this.cancel_close();
                    }
                    _ => unreachable!(),
                }
                cx.notify();
                if this.closing {
                    this.close(cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn dismiss_transfer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.transfer.as_ref().is_some_and(|state| !state.saving && !state.search.read(cx).is_composing()) {
            self.transfer = None;
            self.focus.focus(window, cx);
            cx.notify();
        }
    }

    pub(super) fn transfer_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.transfer.as_ref()?;
        if !state.scope.current(self, cx) || (!state.saving && !state.source.current(self)) {
            self.focus.focus(window, cx);
            self.transfer = None;
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        let p = cx.theme();
        let size = window.viewport_size();
        let loading = state.loading.is_some();
        let busy = loading || state.saving;
        let workspace = self.store.read(cx).account.workspace.as_ref().map(|w| w.name.clone()).unwrap_or_else(|| t("team.personal"));
        let searchable = state.projects.len() > 5;
        let query = if searchable { state.search.read(cx).value().trim().to_lowercase() } else { String::new() };
        let height = (f32::from(size.height) - 315.).clamp(70., 340.);
        let mut list =
            div().id("transfer-targets").v_flex().gap(px(2.)).max_h(px(height)).when(searchable, |d| d.h(px(height))).overflow_y_scroll();
        let mut found = false;
        for (i, project) in state.projects.iter().enumerate() {
            if !query.is_empty() && !project.name.to_lowercase().contains(&query) && !project.slug.to_lowercase().contains(&query) {
                continue;
            }
            found = true;
            let dest = project.clone();
            let label = t_with("canvas.projects.nodes", &[("count", project.nodes.to_string())]);
            list = list.child(
                div()
                    .id(("transfer-project", i))
                    .h_flex()
                    .items_center()
                    .h(px(48.))
                    .gap(px(10.))
                    .px(px(10.))
                    .flex_none()
                    .rounded(px(10.))
                    .when(!busy, |el| el.wash(p.alpha1))
                    .child(icon("nav-canvas", 18, p.secondary))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .child(div().t_body().truncate().child(project.name.clone()))
                            .child(div().t_caption().text_color(p.secondary).truncate().child(project.slug.clone())),
                    )
                    .child(div().t_small().text_color(p.secondary).child(label))
                    .when(!busy, |row| {
                        row.cursor_pointer()
                            .on_click(cx.listener(move |this, _, window, cx| this.send_result(Some(dest.clone()), window, cx)))
                    }),
            );
        }
        if !found && !query.is_empty() {
            list = list.child(div().t_body().text_color(p.secondary).child(t("canvasTransfer.empty")));
        }
        let retry = state.retry.clone();
        let create = if retry.is_some() { "common.retry" } else { "canvasTransfer.create" };
        let panel = div()
            .id("canvas-transfer")
            .w(px(454f32.min(f32::from(size.width) - 32.)))
            .v_flex()
            .p(px(24.))
            .gap(px(14.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().t_title().flex_none().child(t("canvas.addTo.title")))
                    .child(div().flex_1())
                    .child(div().t_small().min_w_0().truncate().text_color(p.secondary).child(workspace)),
            )
            .when(searchable, |d| {
                d.child(
                    div()
                        .relative()
                        .child(ui::field::input(&state.search, window, cx))
                        .when(state.saving, |d| d.child(div().absolute().inset_0().occlude())),
                )
            })
            .when(found || searchable, |d| d.child(list))
            .when(busy, |d| {
                d.child(div().t_small().text_color(p.secondary).child(t(if loading {
                    "canvas.addTo.loading"
                } else {
                    "canvasTransfer.adding"
                })))
            })
            .when_some(state.error.clone(), |d, error| d.child(div().t_small().text_color(p.warning).child(error)))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .when(state.error.is_some(), |d| {
                        d.child(
                            button::outline("reload-destinations", t("canvasTransfer.refresh"))
                                .disabled(busy)
                                .on_click(cx.listener(|this, _, _, cx| this.refresh_destinations(cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        button::outline("cancel-transfer", t("common.cancel"))
                            .disabled(state.saving)
                            .on_click(cx.listener(|this, _, window, cx| this.dismiss_transfer(window, cx))),
                    )
                    .child(
                        button::dark("transfer-create", t(create))
                            .busy(busy)
                            .on_click(cx.listener(move |this, _, window, cx| this.send_result(retry.clone(), window, cx))),
                    ),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.dismiss_transfer(window, cx);
                    cx.stop_propagation();
                }
            }));
        let target = cx.weak_entity();
        Some(ui::dialog::modal(window, p, panel, move |window, cx| {
            let _ = target.update(cx, |this, cx| {
                if this.transfer.as_ref().is_some_and(|state| !state.saving) {
                    ui::dialog::leave_in(window, cx, Self::dismiss_transfer);
                }
            });
        }))
    }
}
