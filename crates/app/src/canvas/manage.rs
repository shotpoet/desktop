//! 编组、画框、模板的名称与成员管理

use super::surface::{named_tool, tool};
use super::*;
use crate::ui::dialog;

#[derive(Default)]
pub(super) struct Manage {
    pub(super) list: panels::List,
    pub(super) frame: String,
    pub(super) solo: Option<String>,
    pub(super) hide_ungrouped: bool,
    pub(super) rename: Option<(Panel, String, Entity<InputState>)>,
}

impl Canvas {
    pub(super) fn frame_at(&self, r: Rect) -> Option<&str> {
        let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
        self.frames.iter().rev().find_map(|frame| {
            if frame["locked"] == true || frame["collapsed"] == true {
                return None;
            }
            let bounds = self.frame_boxes.get(key(frame))?;
            (x > bounds.x && x < bounds.x + bounds.w && y > bounds.y && y < bounds.y + bounds.h).then(|| key(frame))
        })
    }

    pub(super) fn visible_nodes(&self) -> Vec<&Value> {
        layout::visible(&self.nodes, &self.groups, &self.frames, self.manage.solo.as_deref(), self.manage.hide_ungrouped)
    }

    fn start_rename(&mut self, panel: Panel, id: String, old: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(old.clone()).validate(|value, _| value.chars().count() <= 60));
        self.manage.rename = Some((panel, id.clone(), input.clone()));
        cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur)
                || !this.manage.rename.as_ref().is_some_and(|(_, _, editor)| editor == input)
            {
                return;
            }
            this.manage.rename = None;
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.focus.focus(window, cx);
            }
            cx.notify();
            let value = input.read(cx).value().trim().to_owned();
            if value.is_empty() || value == old || this.read_only {
                return;
            }
            match panel {
                Panel::Groups => this.send(Method::PATCH, format!("/api/canvas/groups/{id}"), json!({"name":value,"expectName":old}), cx),
                Panel::Templates if this.owner() => {
                    this.send(Method::PATCH, format!("/api/canvas/templates/{id}"), json!({"name":value}), cx)
                }
                Panel::Frame => this.change(json!({"frames":[{"key":id,"title":value,"expect":{"title":old}}]}), cx),
                _ => {}
            }
        })
        .detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    fn rename_field(&self, panel: Panel, id: &str, window: &Window, cx: &App) -> Option<AnyElement> {
        self.manage
            .rename
            .as_ref()
            .filter(|(p, key, _)| *p == panel && key == id)
            .map(|(_, _, editor)| ui::field::input(editor, window, cx).into_any_element())
    }

    fn solo_group(&mut self, id: &str, cx: &mut Context<Self>) {
        self.manage.solo = (self.manage.solo.as_deref() != Some(id)).then(|| id.to_owned());
        self.relayout();
        self.fit(false);
        self.viewport_changed(cx);
        cx.notify();
    }

    pub(super) fn group_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut list = div().v_flex().gap(px(4.)).flex_none().child(
            div()
                .h_flex()
                .gap(px(4.))
                .child(
                    button::outline("create-group", t("canvas.menu.newGroup"))
                        .small()
                        .icon("plus")
                        .on_click(cx.listener(|this, _, _, cx| this.group(false, cx))),
                )
                .child(button::outline("show-all-groups", t("canvas.groups.showAll")).small().on_click(cx.listener(|this, _, _, cx| {
                    this.manage.solo = None;
                    this.manage.hide_ungrouped = false;
                    this.relayout();
                    for g in this.groups.clone().iter().filter(|g| g["hidden"] == true) {
                        this.send(Method::PATCH, format!("/api/canvas/groups/{}", key(g)), json!({"hidden":false}), cx);
                    }
                    cx.notify();
                }))),
        );
        if self.groups.is_empty() {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(4.))
                    .t_small()
                    .text_color(p.secondary)
                    .child(t_with("canvas.groups.empty", &[("keys", "⌘ / Ctrl + G".into())])),
            );
        }
        for (i, g) in self.groups.iter().enumerate() {
            let id = key(g).to_owned();
            let name = g["name"].as_str().unwrap_or_default().to_owned();
            let path = format!("/api/canvas/groups/{id}");
            let members = array(&g["members"]);
            let include: Vec<_> = self.selected.iter().filter(|k| self.node(k).is_some_and(|n| n["kind"] != "draft")).collect();
            let mut next = members.to_vec();
            next.extend(include.iter().filter(|k| !members.iter().any(|m| m.as_str() == Some(k.as_str()))).map(|k| json!(k)));
            let add = next.len() - members.len();
            if add == 0 {
                next.retain(|m| !include.iter().any(|k| m.as_str() == Some(k.as_str())));
            }
            let visible: Vec<_> =
                members.iter().filter_map(Value::as_str).filter(|key| self.boxes.contains_key(*key)).map(str::to_owned).collect();
            let shown = g["hidden"] != true;
            let solo = self.manage.solo.as_deref() == Some(&id);
            let rename = self.rename_field(Panel::Groups, &id, window, cx);
            let mut line = div().h_flex().items_center().flex_none().child(
                tool(
                    ("visible-group", i),
                    if shown { "eye" } else { "eye-off" },
                    if shown { "canvas.groups.hide" } else { "canvas.groups.show" },
                    shown,
                    p,
                )
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, _, _, cx| {
                        this.manage.solo = None;
                        this.send(Method::PATCH, path.clone(), json!({"hidden":shown}), cx)
                    }
                })),
            );
            if let Some(editor) = rename {
                list = list.child(line.child(div().flex_1().min_w_0().child(editor)));
                continue;
            }
            line = line
                .child(div().size(px(8.)).rounded_full().bg(live::group_color(g["color"].as_u64().unwrap_or_default() as usize, p)))
                .child(
                    div()
                        .id(("group-members", i))
                        .flex_1()
                        .min_w_0()
                        .mx(px(6.))
                        .h_flex()
                        .gap(px(4.))
                        .items_center()
                        .child(div().flex_1().min_w_0().t_body().truncate().child(name.clone()))
                        .child(div().t_small().text_color(p.tertiary).child(members.len().to_string()))
                        .when(!visible.is_empty(), |row| {
                            row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                                this.select(visible.clone(), cx);
                                this.fit(true);
                                this.viewport_changed(cx);
                            }))
                        }),
                )
                .child(tool(("group-solo", i), "zoom-focus", "canvas.groups.onlyThis", solo, p).on_click(cx.listener({
                    let id = id.clone();
                    move |this, _, _, cx| this.solo_group(&id, cx)
                })));
            if next != members {
                let label = if add == 0 {
                    t("canvas.menu.removeSelected")
                } else {
                    t_with("canvas.menu.addSelected", &[("count", add.to_string())])
                };
                let change = json!({"members":next,"expect":members});
                let url = format!("{path}/members");
                line = line.child(
                    named_tool(("change-group", i), if add == 0 { "minus" } else { "plus" }, label, false, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(Method::PUT, url.clone(), change.clone(), cx))),
                );
            }
            list = list.child(
                line.child(tool(("rename-group", i), "edit", "canvas.groups.rename", false, p).on_click(
                    cx.listener(move |this, _, window, cx| this.start_rename(Panel::Groups, id.clone(), name.clone(), window, cx)),
                ))
                .child(
                    tool(("delete-group", i), "close", "canvas.groups.delete", false, p)
                        .on_click(cx.listener(move |this, _, _, cx| this.send(Method::DELETE, path.clone(), Value::Null, cx))),
                ),
            );
        }
        list.child(
            div()
                .h_flex()
                .items_center()
                .child(
                    tool("show-ungrouped", if self.manage.hide_ungrouped { "eye-off" } else { "eye" }, "canvas.groups.ungrouped", false, p)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.manage.solo = None;
                            this.manage.hide_ungrouped = !this.manage.hide_ungrouped;
                            this.relayout();
                            cx.notify();
                        })),
                )
                .child(div().flex_1().t_body().child(t("canvas.groups.ungrouped")))
                .child(
                    tool(
                        "solo-ungrouped",
                        "zoom-focus",
                        "canvas.groups.onlyUngrouped",
                        self.manage.solo.as_deref() == Some("ungrouped"),
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| this.solo_group("ungrouped", cx))),
                ),
        )
    }

    pub(super) fn frame_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let id = self.manage.frame.clone();
        let mut body = div().v_flex().gap(px(8.)).p(px(8.)).flex_none();
        let Some(frame) = self.frames.iter().find(|frame| key(frame) == id) else { return body };
        let name = frame["title"].as_str().unwrap_or_default().to_owned();
        if let Some(editor) = self.rename_field(Panel::Frame, &id, window, cx) {
            body = body.child(editor);
        } else {
            body = body.child(button::outline("rename-frame", t("canvas.frames.rename")).small().icon("edit").on_click(cx.listener({
                let id = id.clone();
                move |this, _, window, cx| this.start_rename(Panel::Frame, id.clone(), name.clone(), window, cx)
            })));
        }
        let old = frame["color"].as_u64().unwrap_or_default() as usize;
        let mut colors = div().h_flex().gap(px(8.)).items_center().justify_between();
        for i in 0..7 {
            let body = json!({"frames":[{"key":id,"color":i,"expect":{"color":old}}]});
            colors = colors.child(
                div()
                    .id(("frame-color", i))
                    .size(px(25.))
                    .flex()
                    .justify_center()
                    .items_center()
                    .rounded_full()
                    .bg(live::group_color(i, p))
                    .cursor_pointer()
                    .when(i == old, |d| d.child(icon("check", 16, p.on_image)))
                    .tooltip(ui::tooltip::text(t(&format!("canvas.frames.colors.{i}"))))
                    .on_click(cx.listener(move |this, _, _, cx| this.change(body.clone(), cx))),
            );
        }
        body = body.child(colors);
        let items = self.nodes.iter().filter(|n| n["frame"] == id);
        let ids: Vec<_> = items.clone().filter(|n| n["kind"] == "draft" && n["bypass"] != true).map(|n| key(n).to_owned()).collect();
        if self.owner() && !ids.is_empty() {
            body = body.child(
                button::outline("run-frame", t_with("canvas.menu.generateFrame", &[("count", ids.len().to_string())]))
                    .icon("play")
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(ids.clone(), cx))),
            );
        }
        if items.clone().next().is_some() {
            body = body.child(button::outline("copy-frame", t("canvas.menu.copy")).small().icon("copy").on_click(cx.listener({
                let id = id.clone();
                move |this, _, _, cx| this.copy_pieces(Some(&id), cx)
            })));
            if self.owner() {
                let count = self.clips_for(Some(&id)).len();
                if count > 0 {
                    body = body.child(
                        button::outline("cut-frame", t_with("canvas.menu.toTimeline", &[("count", count.to_string())]))
                            .small()
                            .icon("agent-editing")
                            .on_click(cx.listener({
                                let id = id.clone();
                                move |this, _, window, cx| {
                                    let clips = this.clips_for(Some(&id));
                                    this.open_cut(Some(clips), window, cx)
                                }
                            })),
                    );
                }
                if items.clone().any(|n| matches!(n["kind"].as_str(), Some("draft" | "generation" | "script" | "text"))) {
                    body = body.child(button::outline("template-frame", t("canvas.menu.saveTemplate")).small().icon("cube").on_click(
                        cx.listener({
                            let id = id.clone();
                            move |this, _, _, cx| this.save_template(Some(&id), cx)
                        }),
                    ));
                }
            }
        }
        let shown: Vec<_> = items.filter(|n| self.boxes.contains_key(key(n))).map(|n| key(n).to_owned()).collect();
        if !shown.is_empty() {
            if !self.auto && frame["locked"] != true {
                body = body.child(button::outline("tidy-frame", t("canvas.frames.tidy")).small().icon("tidy").on_click(cx.listener({
                    let shown = shown.clone();
                    move |this, _, _, cx| {
                        this.select(shown.clone(), cx);
                        this.tidy("all", cx);
                    }
                })));
            }
            body = body.child(
                button::outline("select-frame", t_with("canvas.menu.selectMembers", &[("count", shown.len().to_string())]))
                    .small()
                    .on_click(cx.listener(move |this, _, _, cx| this.select(shown.clone(), cx))),
            );
        }
        let mut toggles = div().h_flex().gap(px(8.));
        for (field, off, on) in
            [("collapsed", "canvas.frames.collapse", "canvas.frames.expand"), ("locked", "canvas.frames.lock", "canvas.frames.unlock")]
        {
            let enabled = frame[field] == true;
            let edit = json!({"frames":[{"key":id,(field):!enabled,"expect":{(field):enabled}}]});
            toggles = toggles.child(
                div().flex_1().child(
                    button::outline(field, t(if enabled { on } else { off }))
                        .small()
                        .fill()
                        .on_click(cx.listener(move |this, _, _, cx| this.change(edit.clone(), cx))),
                ),
            );
        }
        body.child(toggles).child(button::outline("remove-frame", t("canvas.frames.remove")).small().icon("close").on_click(cx.listener(
            move |this, _, _, cx| {
                this.panel = None;
                this.anchor = None;
                this.send(Method::DELETE, this.endpoint(&format!("frames/{id}")), Value::Null, cx);
            },
        )))
    }

    pub(super) fn template_panel(&self, window: &Window, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut list = div().v_flex().flex_none().gap(px(6.));
        if !self.owner() {
            return list;
        }
        list = list.child(
            button::outline("import-template", t("canvas.templates.import"))
                .small()
                .icon("upload")
                .on_click(cx.listener(|this, _, _, cx| this.import_template(cx))),
        );
        if self.templates.is_empty() {
            list = list.child(div().t_body().p(px(10.)).child(t(if self.fetching {
                "canvas.addTo.loading"
            } else {
                "canvas.templates.empty"
            })));
        }
        for (i, temp) in self.templates.iter().enumerate() {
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
                            .hover(|d| d.bg(p.alpha1))
                            .child(div().t_body().truncate().child(name.clone()))
                            .child(
                                div()
                                    .t_small()
                                    .text_color(p.tertiary)
                                    .child(t_with("canvas.templates.nodes", &[("count", array(&content["nodes"]).len().to_string())])),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| this.insert_pieces(&content, None, cx))),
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
                                                this.send(Method::DELETE, path.clone(), Value::Null, cx)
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

    pub(super) fn template_changed(&mut self, method: &Method, path: &str, reply: &Value, cx: &mut Context<Self>) {
        let id = path.rsplit('/').next().unwrap_or_default();
        if method == Method::DELETE {
            self.templates.retain(|item| key(item) != id);
        } else if method == Method::POST {
            self.templates.insert(0, reply.clone());
            toast::show(cx, t("canvas.templates.saved"), true);
        } else if let Some(template) = self.templates.iter_mut().find(|item| key(item) == id) {
            *template = reply.clone();
        }
        cx.notify();
    }
}
