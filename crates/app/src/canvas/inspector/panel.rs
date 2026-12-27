//! 节点面板按所选节点显示输入、设置与当前版本

use super::super::layout::{media, output};
use super::controls::{label, section};
use super::*;
use crate::ui::tooltip;

fn token_chip(token: &gpui_kit::component::input::InlineTokenContext, _: &mut Window, cx: &mut App) -> AnyElement {
    let p = cx.theme();
    div()
        .h(token.line_height())
        .rounded(px(6.))
        .px(px(4.))
        .bg(if token.is_selected() { p.surface_pressed } else { p.surface_hover })
        .text_color(p.accent)
        .t_small()
        .child(token.token().label().clone())
        .into_any_element()
}

fn script_title(part: &Value, index: usize) -> String {
    let title = string(&part["name"]);
    if !title.is_empty() {
        return title.to_owned();
    }
    let detail = [&part["action"], &part["image"], &part["video"]].into_iter().map(string).find(|s| !s.is_empty()).unwrap_or_default();
    format!("{}. {detail}", index + 1)
}

impl Canvas {
    pub(super) fn conflict(&self, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        if edit.save_error == Some(SaveError::Retrying) {
            return section()
                .p(px(10.))
                .rounded(px(12.))
                .bg(p.background)
                .child(div().t_small().text_color(p.warning).child(t("canvasInspector.retrying")));
        }
        let is_text = matches!(edit.kind.as_str(), "text" | "script");
        let id = edit.editor.entity_id();
        let current = self.node(&edit.key).filter(|n| edit.matches(n) && edit.save_error == Some(SaveError::Conflict)).map(fields);
        let preview = current
            .as_ref()
            .map(|value| {
                let mut changes = vec![];
                for field in ["name", "text"] {
                    if edit.base[field] != value[field] {
                        changes.push(string(&value[field]).to_owned());
                    }
                }
                if edit.base["script"] != value["script"] {
                    changes.push(script::conflicting_cells(&edit.base["script"], &value["script"]));
                } else if edit.base["draft"] != value["draft"] || edit.base["inputs"] != value["inputs"] {
                    for field in ["model", "ratio", "resolution", "quality"] {
                        if edit.base["draft"][field] != value["draft"][field]
                            && let Some(s) = value["draft"][field].as_str()
                        {
                            changes.push(s.to_owned());
                        }
                    }
                    changes.push(display_prompt(value).text().to_string());
                }
                changes.join(" · ")
            })
            .filter(|s| !s.trim().is_empty());
        let (warning, save, discard) = match (edit.save_error, is_text) {
            (Some(SaveError::Conflict), _) => ("canvasInspector.conflict", "canvasInspector.mine", "canvasInspector.theirs"),
            (Some(SaveError::Failed), _) if edit.kind == "script" => {
                ("composer.script.saveFailed", "common.retry", "canvas.composer.discard")
            }
            _ => (if is_text { "canvas.text.saveFailed" } else { "canvas.draft.saveFailed" }, "common.retry", "canvas.composer.discard"),
        };
        let actions = div()
            .h_flex()
            .flex_wrap()
            .gap(px(6.))
            .child(
                button::dark("keep-edits", t(save))
                    .small()
                    .disabled(self.busy || self.loading || self.failed)
                    .on_click(cx.listener(|this, _, window, cx| this.resolve_edit(true, window, cx))),
            )
            .child(
                button::outline("discard-edits", t(discard))
                    .small()
                    .disabled(self.busy || self.loading)
                    .on_click(cx.listener(|this, _, window, cx| this.resolve_edit(false, window, cx))),
            )
            .when(current.is_some() && (is_text || matches!(edit.kind.as_str(), "draft" | "generation")), |panel| {
                panel.child(
                    button::outline("fork-edits", t("canvas.director.fork"))
                        .small()
                        .disabled(self.busy || self.loading || self.failed)
                        .on_click(cx.listener(move |this, _, window, cx| this.fork_edit(id, window, cx))),
                )
            });
        section()
            .p(px(10.))
            .rounded(px(12.))
            .bg(p.background)
            .child(div().t_small().text_color(p.warning).child(t(warning)))
            .when_some(preview, |panel, text| {
                panel
                    .child(label(t("canvasInspector.current"), p))
                    .child(div().id("current-edit").t_small().max_h(px(100.)).overflow_y_scroll().child(text))
            })
            .child(actions)
    }

    fn version_controls(&self, node: &Value, edit: &Edit, cx: &Context<Self>) -> Div {
        let row = section().child(self.node_history_button(node, cx));
        if edit.modified() && edit.save_error.is_none() {
            let id = edit.editor.entity_id();
            return row.child(
                div().id("fork-version-hint").tooltip(tooltip::text(t("canvasVersions.blockDelete"))).child(
                    button::outline("fork-node-version", t("canvas.director.fork"))
                        .small()
                        .fill()
                        .busy(self.busy || self.failed || self.loading)
                        .on_click(cx.listener(move |this, _, window, cx| this.fork_edit(id, window, cx))),
                ),
            );
        }
        row.child(
            button::outline("delete-node-version", t("canvas.menu.deleteVersion"))
                .small()
                .busy(self.busy || self.failed || running(node) || self.in_run(&edit.key) || edit.save_error.is_some())
                .on_click(cx.listener(|this, _, _, cx| this.confirm_node_version_deletion(cx))),
        )
    }

    pub(super) fn script_expansion(&self, script: &Value, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut block = section().child(div().t_body_strong().child(t("canvas.script.expand")));
        let mut expansion = json!({"stills":edit.media!="clips","clips":edit.media!="stills","image":self.default_draft("image",cx),"video":self.default_draft("video",cx)});
        let mut titles = Vec::new();
        let mut count = 0;
        for field in ["characters", "scenes", "shots"] {
            let title = t(&format!("canvas.script.{field}"));
            titles.push(title.clone());
            let items = array(&script[field]);
            let mut included = Vec::new();
            if !items.is_empty() {
                block = block.child(label(title, p));
            }
            for (index, item) in items.iter().enumerate() {
                let id = string(&item["id"]).to_owned();
                let checked = !edit.hidden.contains(&id);
                if checked {
                    included.push(id.clone());
                    count += if field == "shots" && edit.media == "both" { 2 } else { 1 };
                }
                let title = script_title(item, index);
                let note = [&item["prompt"], &item["image"], &item["video"], &item["dialogue"]]
                    .into_iter()
                    .map(string)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                block = block.child(
                    div()
                        .id((field, index))
                        .h_flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(24.))
                        .cursor_pointer()
                        .child(icon(
                            if checked { "checkbox-checked" } else { "checkbox" },
                            16,
                            if checked { p.accent } else { p.secondary },
                        ))
                        .child(div().min_w_0().flex_1().truncate().t_small().child(title.clone()))
                        .tooltip(tooltip::text(if note.is_empty() { title } else { note }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(edit) = this.inspector.active.as_mut()
                                && !edit.hidden.remove(&id)
                            {
                                edit.hidden.insert(id.clone());
                            }
                            cx.notify();
                        })),
                );
            }
            expansion[field] = json!(included);
        }
        expansion["titles"] = json!(titles);
        let media = ["both", "stills", "clips"].iter().map(|k| (t(&format!("canvas.script.{k}")), json!(k))).collect();
        block
            .child(self.pick("media", t("canvas.script.media"), &json!(edit.media), media, cx))
            .when(count > 100, |b| b.child(label(t_with("canvas.script.tooMany", &[("max", "100".to_owned())]), p)))
            .child(
                button::dark("canvas-expand-script", t_with("canvas.script.add", &[("count", count.to_string())]))
                    .disabled(count == 0 || count > 100 || self.busy || edit.save_error.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.inspector.sheet = None;
                        this.focus.focus(window, cx);
                        this.save_and_send(Method::POST, "expand", expansion.clone(), cx);
                    })),
            )
    }

    fn text_actions(&self, node: &Value, edit: &Edit, cx: &Context<Self>) -> Div {
        let blank = string(&edit.value["text"]).trim().is_empty();
        let disabled = self.busy || edit.save_error.is_some() || edit.too_long();
        if edit.kind == "script" {
            let video = self.script_video(node);
            let script = &edit.value["script"];
            let action = match (video, script.is_object()) {
                (true, true) => "canvas.script.fromVideoAgain",
                (true, false) => "canvas.script.fromVideo",
                (false, true) => "canvas.script.breakdownAgain",
                (false, false) => "canvas.script.breakdown",
            };
            return section()
                .child(
                    button::primary("canvas-breakdown", t(action))
                        .disabled(disabled || (blank && array(&node["inputs"]).is_empty()))
                        .on_click(cx.listener(|this, _, _, cx| this.generate_selected(cx))),
                )
                .when(script.is_object(), |b| b.child(self.script_expansion(script, edit, cx)));
        }
        let tools = ["expand", "polish"].into_iter().map(|action| {
            button::outline(action, t(&format!("canvas.text.{action}")))
                .small()
                .disabled(disabled || blank)
                .on_click(cx.listener(move |this, _, _, cx| this.save_and_send(Method::POST, "write", json!({"action":action}), cx)))
        });
        div().h_flex().gap(px(6.)).flex_wrap().children(tools).when(!array(&node["inputs"]).is_empty(), |b| {
            b.child(button::outline("canvas-describe", t("canvas.text.describe")).small().disabled(disabled).on_click(
                cx.listener(|this, _, _, cx| this.save_and_send(Method::POST, "describe", json!({"language":language().code()}), cx)),
            ))
        })
    }

    fn generation_footer(&self, node: &Value, edit: &Edit, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let mut footer = section().border_t_1().border_color(p.border).p(px(16.));
        if running(node) {
            let path = format!("/api/generations/{}/cancel", edit.version);
            return footer.child(
                button::outline("canvas-cancel-generation", t("agent.assets.cancelGeneration"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, _, cx| this.send(Method::POST, path.clone(), json!({}), cx))),
            );
        }
        if node["bypass"] == true {
            return footer.child(label(t("canvas.node.bypassed"), p));
        }
        let value = self.launch_fields(edit);
        let problem = self.blocked(&value, cx);
        if edit.kind == "draft" && problem.is_some() {
            let ids = self.ancestors(&edit.key);
            if ids.len() > 1 {
                footer = footer.child(
                    button::outline("generate-to", t("canvas.menu.generateTo"))
                        .small()
                        .disabled(self.busy || edit.save_error.is_some())
                        .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(ids.clone(), cx))),
                );
            }
        }
        let disabled = edit.save_error.is_some() || self.busy || problem.is_some() || self.enhancing(edit.editor.entity_id());
        if let Some(problem) = problem {
            footer = footer.child(label(problem, p));
        }
        let action = if edit.modified() {
            "canvas.composer.newVersion"
        } else if edit.kind == "generation"
            && array(&node["generation"]["outputs"]).iter().all(|o| o["status"] == "failed" || o["error"].is_string())
        {
            "common.retry"
        } else if edit.kind == "generation" {
            "create.rerun"
        } else {
            "composer.generate"
        };
        let title = if let Some(credits) = self.quote_label(&value, cx) { format!("{} · {credits}", t(action)) } else { t(action) };
        footer
            .when(edit.modified(), |b| {
                b.child(button::outline("canvas-discard", t("canvas.composer.discard")).small().on_click(cx.listener(|this, _, _, cx| {
                    this.flush_inspector(cx);
                    this.inspector.active = None;
                    cx.notify();
                })))
            })
            .child(
                button::primary("canvas-generate", title)
                    .disabled(disabled)
                    .fill()
                    .on_click(cx.listener(|this, _, _, cx| this.generate_selected(cx))),
            )
    }

    pub(super) fn inspector_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.inspector.menu.as_ref().map(|(bounds, view, _)| {
            let target = cx.entity().downgrade();
            menu::show(window, cx, view, *bounds, Place::new(Side::Below, Align::End, 4.).menu(), move |_, cx| {
                let _ = target.update(cx, |this, cx| {
                    this.inspector.menu = None;
                    cx.notify();
                });
            })
        })
    }

    pub(in crate::canvas) fn inspector(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(node) = self.selected.first().and_then(|id| self.node(id)).cloned() else { return div().into_any_element() };
        let p = cx.theme();
        let kind = media(&node);
        if matches!(kind, "audio" | "video") && !self.read_only {
            self.fetch_fixed_models(cx);
        }
        self.bind_editor(&node, window, cx);
        self.bind_video_ranges(cx);
        if !self.inspector.fetching
            && let Some((id, sources, before)) = self.inspector.pending_wire.take()
            && let Some(edit) = self.inspector.active.as_ref().filter(|edit| edit.editor.entity_id() == id)
        {
            if edit.value["inputs"] == before {
                self.connect(&sources, string(&node["key"]), window, cx);
            } else {
                toast::error(cx, t("canvas.history.changed"));
            }
        }
        let author = self.generation_author(&node, cx);
        let info = self.node_info(&node, author.as_deref(), window, cx);
        if self.inspector.focus_new.as_ref().is_some_and(|id| node["key"] == *id) {
            self.inspector.focus_new = None;
            self.focus_inspector(window, cx);
        }
        let library = self.library_control(&node, cx);
        let edit = self.inspector.active.as_ref().unwrap();
        let textual = matches!(edit.kind.as_str(), "text" | "script");
        let generation = matches!(edit.kind.as_str(), "draft" | "generation") && !tool(&node);
        let draft = &edit.value["draft"];
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let title = match kind {
            "text" => t("canvas.labels.text"),
            "script" => t("canvas.labels.script"),
            "tool" => t("canvas.director.label"),
            _ => t(&format!("common.{kind}")),
        };
        let header = div()
            .h_flex()
            .h(px(52.))
            .px(px(16.))
            .gap(px(8.))
            .flex_none()
            .items_center()
            .child(div().t_body_strong().flex_1().truncate().child(title))
            .children(self.selection_badge(&edit.key, p))
            .children(self.preview_control(&node, cx))
            .children(info)
            .when(edit.kind == "draft", |b| b.child(label(t("canvas.labels.draft"), p)))
            .when(self.owner() && self.accepts_inputs(&node), |b| {
                b.child(
                    button::outline("append-input", t("canvas.wire.addInput"))
                        .small()
                        .icon("plus")
                        .disabled(self.fetching || edit.save_error.is_some())
                        .on_click(cx.listener(|this, _, window, cx| this.open_inputs(window, cx))),
                )
            })
            .child(
                div()
                    .id("canvas-inspector-close")
                    .cursor_pointer()
                    .rounded_full()
                    .p(px(5.))
                    .hover(|s| s.bg(p.surface_hover))
                    .child(icon("close", 16, p.secondary))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.select(Vec::new(), cx);
                        this.focus.focus(window, cx);
                    })),
            );
        let mut body = div()
            .id(SharedString::from(format!("canvas-inspector-{}", edit.key)))
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .v_flex()
            .gap(px(14.))
            .px(px(16.))
            .pb(px(20.));
        if kind == "tool" {
            let id = edit.key.clone();
            body = body.child(
                button::outline("d-open", t("canvas.director.open"))
                    .fill()
                    .on_click(cx.listener(move |this, _, _, cx| this.open_director(id.clone(), cx))),
            );
        }
        body = body.children(library);
        if let Some(author) = author {
            body = body.child(
                div()
                    .h_flex()
                    .gap(px(8.))
                    .items_center()
                    .child(label(t("canvas.history.author"), p))
                    .child(div().flex_1().min_w_0().truncate().t_small().text_color(p.primary).child(author)),
            );
        }
        let locked = self.in_run(&edit.key);
        if textual && edit.too_long() {
            body = body.child(div().t_small().text_color(p.warning).child(t("canvasText.tooLong")));
        }
        if let Some(status) = self.member_status(&edit.key) {
            body = body.child(label(status, p));
        }
        if locked {
            body = body.child(label(t("canvas.run.locked"), p));
        }
        if self.owner() && generation && !locked {
            if let Some(error) =
                array(&node["generation"]["outputs"]).iter().find_map(|o| o["error"].as_str().filter(|text| !text.is_empty()))
            {
                body = body.child(div().t_small().text_color(p.warning).child(crate::i18n::translate_server(error)));
            }
            let changed = self.stale_sources(&node);
            if !changed.is_empty() {
                let id = edit.key.clone();
                body = body.child(
                    section().child(label(self.stale_label(&changed), p)).child(
                        button::outline("refresh-node", t("canvas.stale.refresh"))
                            .small()
                            .disabled(self.busy || running(&node) || edit.modified())
                            .on_click(cx.listener(move |this, _, _, cx| this.plan_nodes(vec![id.clone()], cx))),
                    ),
                );
            }
        }
        if !self.read_only && !locked && edit.save_error.is_some() {
            body = body.child(self.conflict(edit, cx));
        }
        if !self.read_only {
            body = body.child(section().child(label(t("canvas.node.name"), p)).child(field::input(&edit.name, window, cx)));
        }
        if self.owner() && array(&node["versions"]).len() > 1 {
            body = body.child(self.version_controls(&node, edit, cx));
        }
        body = body.children(self.result_row(&node, locked || edit.save_error.is_some(), cx));
        if edit.kind == "text" && self.realtime() {
            body = body.child(
                button::outline("open-motion", t("canvasMotion.title"))
                    .icon("type-video")
                    .on_click(cx.listener(|this, _, window, cx| this.open_motion(window, cx))),
            );
        }
        if self.read_only || locked || tool(&node) || edit.kind == "asset" || (edit.kind == "generation" && !self.owner()) {
            let text = if textual && node["script"].is_object() {
                script::summary(&node["script"])
            } else if textual {
                string(&node["text"]).to_owned()
            } else {
                super::super::layout::prompt(&node)
            };
            if !text.is_empty() {
                body = body.child(div().flex_none().t_body().child(text));
            }
            for (field_name, name) in [
                (if edit.kind == "asset" { &node["upload"]["title"] } else { &node["generation"]["model"] }, "common.info"),
                (&output(&node)["resolution"], "common.resolution"),
                (&node["generation"]["ratio"], "common.ratio"),
            ] {
                if !string(field_name).is_empty() {
                    body = body.child(section().child(label(t(name), p)).child(div().t_body().child(string(field_name).to_owned())));
                }
            }
        } else {
            if !array(&edit.value["inputs"]).is_empty() {
                body = body.child(self.inputs_panel(edit, cx));
            }
            if generation && matches!(kind, "audio" | "video") && (edit.kind == "draft" || fixed) {
                body = body.children(self.operation_control(edit, cx));
            }
            if (textual || generation)
                && self.inspector.inline.is_none()
                && draft["audio"]["operation"] != "separate"
                && self.video_prompt_enabled(draft)
            {
                let label_text = if edit.kind == "script" && self.script_video(&node) {
                    "canvas.script.notes"
                } else if edit.kind == "script" {
                    "canvas.script.edit"
                } else if textual {
                    "canvas.text.edit"
                } else {
                    "common.prompt"
                };
                let mut input = Textarea::new(&edit.editor).h(px(if textual { 176. } else { 108. })).token(token_chip);
                if generation && self.owner() && self.accepts_inputs(&node) && edit.save_error.is_none() {
                    let canvas = cx.entity().downgrade();
                    let key = edit.key.clone();
                    input =
                        input.on_paste(move |item, _, cx| canvas.update(cx, |this, cx| this.paste_input(&key, item, cx)).unwrap_or(false));
                }
                let heading = div()
                    .h_flex()
                    .items_center()
                    .justify_between()
                    .child(label(t(label_text), p))
                    .when(generation && !fixed && !locked, |d| d.children(self.enhancement_controls(cx)));
                body = body.child(section().child(heading).child(input));
            }
            if edit.value["script"].is_object() {
                body = body.child(
                    button::outline("edit-script", t("composer.script.editShots"))
                        .icon("agent-storyboard")
                        .on_click(cx.listener(|this, _, window, cx| this.open_script(window, cx))),
                );
            }
            if textual && self.owner() {
                body = body.child(self.text_actions(&node, edit, cx));
            } else if generation {
                body = body.child(if fixed { self.fixed_controls(edit, cx) } else { self.visual_controls(edit, cx) });
            }
        }
        let popup = self.inspector_popup(window, cx);
        div()
            .id("canvas-inspector")
            .when(generation && self.owner() && !locked, |d| {
                d.capture_action(cx.listener(|this, action: &gpui_kit::component::input::Enter, window, cx| {
                    let Some(edit) = this.inspector.active.as_ref() else { return };
                    if this.inspector.menu.is_some()
                        || this.enhancing(edit.editor.entity_id())
                        || edit.composing(cx)
                        || ![&edit.editor, &edit.audio_input].iter().any(|e| e.read(cx).focus_handle(cx).is_focused(window))
                    {
                        return;
                    }
                    if !action.secondary && this.tools.enter_sends == action.shift {
                        return;
                    }
                    cx.stop_propagation();
                    if !this.tools.enter_held && !this.busy && !this.closing && this.panel.is_none() {
                        this.tools.enter_held = true;
                        this.generate_selected(cx);
                    }
                }))
            })
            .when(self.owner() && self.accepts_inputs(&node), |d| {
                d.on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            })
            .w(px(310.))
            .h_full()
            .v_flex()
            .flex_none()
            .min_h_0()
            .border_l_1()
            .border_color(p.border)
            .bg(p.surface)
            .text_color(p.primary)
            .occlude()
            .child(header)
            .children(self.photo_tools(&node, p, cx))
            .children(self.media_tools(&node, p, cx))
            .child(body)
            .when(generation && self.owner() && !locked, |b| b.child(self.generation_footer(&node, edit, cx)))
            .children(popup)
            .into_any_element()
    }
}
