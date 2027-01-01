//! 当前工作区的模板列表与名称校验

use super::*;
use crate::ui::dialog;
use crate::ui::wash::Wash as _;
use shotpoet_core::api::Client;

const BASE: &str = "/api/canvas/templates";

#[derive(Default)]
pub(in crate::canvas) struct Templates {
    items: Vec<Value>,
    loading: Option<Task<()>>,
    failed: bool,
}

impl Templates {
    pub(in crate::canvas) fn items(&self) -> &[Value] {
        &self.items
    }

    pub(in crate::canvas) fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub(in crate::canvas) fn failed(&self) -> bool {
        self.failed
    }
}

async fn list(client: &Client) -> Result<Vec<Value>, Error> {
    Ok(client.get::<Option<Vec<Value>>>(BASE).await?.unwrap_or_default())
}

pub(in crate::canvas) fn is_template(path: &str) -> bool {
    path == BASE || path.starts_with("/api/canvas/templates/")
}

pub(in crate::canvas) async fn write(client: &Client, id: &str, method: Method, path: &str, body: &Value) -> Result<(u16, Value), Error> {
    if method == Method::POST {
        if !body["name"].as_str().unwrap_or_default().is_empty() {
            return client.canvas_write(id, method, path, body).await;
        }
        let items = list(client).await?;
        let mut number = items.len() + 1;
        let name = loop {
            let name = t_with("canvas.templates.defaultName", &[("number", number.to_string())]);
            if !items.iter().any(|item| item["name"] == name) {
                break name;
            }
            number += 1;
        };
        return client.canvas_write(id, method, path, &json!({"name":name,"content":body["content"]})).await;
    }
    let target = path.rsplit('/').next().unwrap_or_default();
    let Some(item) = list(client).await?.into_iter().find(|item| key(item) == target) else {
        return Err(Error::Status { status: 404, message: String::new() });
    };
    if method == Method::PATCH && item["name"] == body["name"] {
        return Ok((200, item));
    }
    if item["name"] != body["expectName"] {
        return Err(Error::Status { status: 409, message: String::new() });
    }
    let data = if method == Method::DELETE { Value::Null } else { json!({"name":body["name"]}) };
    let result = client.canvas_write(id, method.clone(), path, &data).await;
    // 模板独立于画布快照，丢失回执时按模板标识核对当前工作区的列表
    if matches!(&result, Err(Error::Network(_) | Error::Decode(_) | Error::Server(_) | Error::Status { status: 408 | 500.., .. }))
        && let Ok(items) = list(client).await
    {
        match items.into_iter().find(|item| key(item) == target) {
            Some(item) if method == Method::PATCH && item["name"] == body["name"] => return Ok((200, item)),
            None if method == Method::DELETE => return Ok((204, Value::Null)),
            _ => {}
        }
    }
    result
}

impl Canvas {
    pub(in crate::canvas) fn fetch_templates(&mut self, cx: &mut Context<Self>) {
        if !self.owner() || !matches!(self.panel, Some(Panel::Templates | Panel::Add)) {
            return;
        }
        let client = self.client(cx);
        let state = &mut self.manage.templates;
        state.failed = false;
        state.items.clear();
        state.loading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { list(&client).await }).await;
            let _ = this.update(cx, |this, cx| {
                let state = &mut this.manage.templates;
                state.loading = None;
                match result {
                    Ok(Ok(items)) => {
                        this.guest_notes.names.retain(|(panel, id), name| {
                            *panel != Panel::Templates || !items.iter().any(|item| key(item) == id && item["name"] == *name)
                        });
                        this.guest_notes.open &= this.guest_notes.any();
                        state.items = items;
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => state.failed = true,
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(in crate::canvas) fn template_changed(&mut self, method: &Method, path: &str, reply: &Value, cx: &mut Context<Self>) {
        if *method == Method::POST {
            toast::show(cx, t("canvas.templates.saved"), true);
        }
        if self.panel != Some(Panel::Templates) {
            return;
        }
        let state = &mut self.manage.templates;
        let id = path.rsplit('/').next().unwrap_or_default();
        if state.loading.is_some() || state.failed || (*method != Method::DELETE && key(reply).is_empty()) {
            self.fetch_templates(cx);
        } else if *method == Method::DELETE {
            state.items.retain(|item| key(item) != id);
        } else if *method == Method::POST {
            state.items.insert(0, reply.clone());
        } else if let Some(item) = state.items.iter_mut().find(|item| key(item) == id) {
            *item = reply.clone();
        }
        cx.notify();
    }

    pub(in crate::canvas) fn template_error(&mut self, method: &Method, error: &Error, cx: &mut Context<Self>) {
        if matches!(error, Error::Unauthorized) {
            self.store.update(cx, |_, cx| cx.emit(SessionExpired));
            return;
        }
        let message = match error {
            Error::Status { status: 409, .. } if *method == Method::PATCH => t("canvas.history.renameConflict"),
            Error::Status { status: 404 | 409, .. } => t("canvasCollab.templateChanged"),
            _ if *method == Method::DELETE => t("canvas.templates.deleteFailed"),
            _ if *method == Method::PATCH => t("canvas.templates.renameFailed"),
            _ => t("canvas.templates.saveFailed"),
        };
        toast::error(cx, message);
        self.fetch_templates(cx);
    }

    pub(in crate::canvas) fn template_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut list = div().v_flex().flex_none().gap(px(6.));
        if !self.owner() {
            return list;
        }
        if let Some(team) = &self.store.read(cx).account.workspace {
            list =
                list.child(div().t_caption().text_color(p.tertiary).child(t_with("canvasLink.teamShared", &[("team", team.name.clone())])));
        }
        list = list.child(
            button::outline("import-template", t("canvas.templates.import"))
                .small()
                .icon("upload")
                .on_click(cx.listener(|this, _, _, cx| this.import_template(cx))),
        );
        let state = &self.manage.templates;
        if state.loading.is_some() {
            return list.child(div().t_body().p(px(10.)).child(t("canvas.addTo.loading")));
        }
        if state.failed {
            return list.child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(6.))
                    .p(px(10.))
                    .child(div().flex_1().t_body().child(t("canvas.templates.loadFailed")))
                    .child(
                        button::outline("retry-templates", t("common.retry"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.fetch_templates(cx))),
                    ),
            );
        }
        if state.items.is_empty() {
            return list.child(div().t_body().p(px(10.)).child(t("canvas.templates.empty")));
        }
        for (i, temp) in state.items.iter().enumerate() {
            let id = key(temp).to_owned();
            if let Some(editor) = self.rename_field(Panel::Templates, &id, window, cx) {
                list = list.child(editor);
                continue;
            }
            let name = temp["name"].as_str().unwrap_or_default().to_owned();
            let content = temp["content"].clone();
            let path = format!("/api/canvas/templates/{id}");
            let title = t_with("canvas.templates.deleteTitle", &[("name", name.clone())]);
            let copy = temp.clone();
            let expected = json!({"expectName":name});
            list = list.child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .gap(px(4.))
                    .child(
                        div()
                            .id(("template", i))
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .cursor_pointer()
                            .p(px(6.))
                            .rounded(px(8.))
                            .wash(p.alpha1)
                            .child(div().t_body().truncate().child(name.clone()))
                            .child(
                                div()
                                    .t_small()
                                    .text_color(p.tertiary)
                                    .child(t_with("canvas.templates.nodes", &[("count", array(&content["nodes"]).len().to_string())])),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.insert_pieces(&content, cx))),
                    )
                    .child(
                        tool(("export-template", i), "download", "canvas.templates.export", false, p)
                            .on_click(cx.listener(move |this, _, _, cx| this.export_template(&copy, cx))),
                    )
                    .child(tool(("rename-template", i), "edit", "canvas.templates.rename", false, p).on_click(
                        cx.listener(move |this, _, window, cx| this.start_rename(Panel::Templates, id.clone(), name.clone(), window, cx)),
                    ))
                    .child(tool(("delete-template", i), "delete", "canvas.templates.delete", false, p).on_click(cx.listener(
                        move |_, _, _, cx| {
                            let target = cx.entity().downgrade();
                            let path = path.clone();
                            let expected = expected.clone();
                            dialog::confirm(
                                cx,
                                dialog::Confirm {
                                    title: title.clone().into(),
                                    text: t("canvas.templates.deleteText").into(),
                                    ok: t("common.delete").into(),
                                    danger: true,
                                    on_ok: Rc::new(move |_, cx| {
                                        let _ = target.update(cx, |this, cx| {
                                            if this.owner() {
                                                this.send(Method::DELETE, path.clone(), expected.clone(), cx)
                                            }
                                        });
                                    }),
                                },
                            );
                        },
                    ))),
            );
        }
        list
    }
}
