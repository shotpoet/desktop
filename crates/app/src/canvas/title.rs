//! 画布内就地改名和打开关联工作台

use super::*;
use gpui_kit::component::input::Input;
use shotpoet_core::api::canvas_projects::LinkedProject;

#[derive(Default)]
pub(super) struct Title {
    pub(super) project: String,
    pub(super) linked: Option<LinkedProject>,
    pub(super) open_agent: Option<String>,
    checking: bool,
    input: Option<Entity<InputState>>,
}

impl Canvas {
    pub(super) fn rename_input(&self) -> Option<&Entity<InputState>> {
        self.node_name_input().or(self.title.input.as_ref()).or_else(|| self.manage.rename.as_ref().map(|(_, _, input)| input))
    }

    pub(super) fn title_draft(&self, cx: &App) -> Option<String> {
        let name = self.title.input.as_ref()?.read(cx).value().trim().to_owned();
        (!name.is_empty() && name != self.name).then_some(name)
    }

    fn rename_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.title.project.is_empty() {
            return;
        }
        if self.saving_title() {
            return toast::show(cx, t("canvasGeneration.saving"), false);
        }
        let initial = self.name.clone();
        let restored = self.guest_notes.project.is_some();
        let draft = self.guest_notes.project.clone().unwrap_or_else(|| initial.clone());
        let input = cx.new(|cx| InputState::new(window, cx).default_value(draft).validate(|text, _| text.chars().count() <= 120));
        cx.subscribe_in(&input, window, move |this, source, event: &InputEvent, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) || this.title.input.as_ref() != Some(source) {
                return;
            }
            this.title.input = None;
            let submit = matches!(event, InputEvent::PressEnter { .. });
            if submit {
                this.focus.focus(window, cx);
            }
            cx.notify();
            let name = source.read(cx).value().trim().to_owned();
            if !this.owner() {
                return;
            }
            this.guest_notes.project = None;
            this.guest_notes.open &= this.guest_notes.any();
            if name.is_empty() || name == initial || name == this.name {
                return;
            }
            // 再次打开的草稿须明确提交，切换焦点时不覆盖队友的名称
            if initial != this.name || (restored && !submit) {
                this.guest_notes.project = Some(name);
                if initial != this.name {
                    this.cancel_close();
                    toast::error(cx, t("canvas.history.renameConflict"));
                }
                return;
            }
            this.send(Method::PATCH, format!("/api/canvas/projects/{}", this.title.project), json!({"name":name,"expectName":initial}), cx);
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.title.input = Some(input);
        cx.notify();
    }

    fn open_linked(&mut self, expected: String, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || self.closing || self.title.checking || self.title.project.is_empty() {
            return;
        }
        self.title.checking = true;
        cx.notify();
        let client = self.client(cx);
        let key = self.title.project.clone();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.canvas_projects().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.title.checking = false;
                cx.notify();
                if !this.agent_enabled(cx) || this.closing || this.title.project != key {
                    return;
                }
                match result {
                    Ok(Ok(projects)) => {
                        let Some(current) = projects.into_iter().find(|project| project.key == key) else {
                            this.load(true, cx);
                            return toast::error(cx, t("canvasCollab.projectChanged"));
                        };
                        this.title.linked = current.agent;
                        if this.title.linked.as_ref().is_some_and(|agent| agent.key == expected) {
                            this.title.open_agent = Some(expected);
                            this.close(cx);
                        } else {
                            toast::error(cx, t("canvasCollab.linkChanged"));
                        }
                    }
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => toast::error(cx, t("canvas.projects.loadFailed")),
                }
            });
        })
        .detach();
    }

    fn has_generated(&self) -> bool {
        self.nodes.iter().flat_map(|node| array(&node["generation"]["outputs"])).any(|out| {
            out["deletedAt"].is_null()
                && ["image", "video", "file"].iter().any(|key| out[key].as_str().is_some_and(|path| !path.is_empty()))
        })
    }

    pub(super) fn board_title(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let title = div().max_w(px(210.)).t_body_strong();
        if !self.owner() || self.title.project.is_empty() {
            return title.truncate().child(self.name.clone()).into_any_element();
        }
        if let Some(input) = &self.title.input {
            return title
                .w(px(210.))
                .child(Input::new(input).aria_label(t("canvas.projects.name")))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.title.input = None;
                        this.focus.focus(window, cx);
                        cx.notify();
                    }
                }))
                .into_any_element();
        }
        div()
            .h_flex()
            .items_center()
            .min_w_0()
            .gap(px(4.))
            .child(
                title
                    .id("canvas-title")
                    .group("canvas-name")
                    .h_flex()
                    .items_center()
                    .min_w_0()
                    .cursor_pointer()
                    .child(div().min_w_0().truncate().child(self.name.clone()))
                    .child(div().opacity(0.).group_hover("canvas-name", |v| v.opacity(1.)).child(icon("edit", 16, p.secondary)))
                    .on_click(cx.listener(|this, _, window, cx| this.rename_project(window, cx))),
            )
            .when(self.client(cx).is_com() && self.has_generated(), |el| el.child(ui::ai_label::canvas(p)))
            .when_some(self.title.linked.as_ref().filter(|_| self.agent_enabled(cx)), |el, linked| {
                let project = linked.key.clone();
                el.child(
                    surface::named_tool(
                        "canvas-open-agent",
                        "nav-agent",
                        t_with("canvas.projects.openLinked", &[("name", linked.name.clone())]),
                        false,
                        p,
                    )
                    .when(self.title.checking, |button| button.opacity(0.5))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_linked(project.clone(), cx))),
                )
            })
            .into_any_element()
    }
}
