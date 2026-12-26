//! 画布内就地改名和打开关联工作台

use super::*;
use gpui_kit::component::input::Input;
use shotpoet_core::api::canvas_projects::LinkedProject;

#[derive(Default)]
pub(super) struct Title {
    pub(super) project: String,
    pub(super) linked: Option<LinkedProject>,
    pub(super) open_agent: Option<String>,
    input: Option<Entity<InputState>>,
}

impl Canvas {
    fn rename_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.title.project.is_empty() {
            return;
        }
        let initial = self.name.clone();
        let input = cx.new(|cx| InputState::new(window, cx).default_value(initial.clone()).validate(|text, _| text.chars().count() <= 120));
        cx.subscribe_in(&input, window, move |this, source, event: &InputEvent, window, cx| {
            if !matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) || this.title.input.as_ref() != Some(source) {
                return;
            }
            this.title.input = None;
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.focus.focus(window, cx);
            }
            let name = source.read(cx).value().trim().to_owned();
            if this.owner() && !name.is_empty() && name != initial && name != this.name {
                this.send(Method::PATCH, format!("/api/canvas/projects/{}", this.title.project), json!({"name":name}), cx);
            }
            cx.notify();
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        self.title.input = Some(input);
        cx.notify();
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
            .when_some(self.title.linked.as_ref(), |el, linked| {
                let project = linked.key.clone();
                el.child(
                    surface::named_tool(
                        "canvas-open-agent",
                        "nav-agent",
                        t_with("canvas.projects.openLinked", &[("name", linked.name.clone())]),
                        false,
                        p,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.title.open_agent = Some(project.clone());
                        this.close(cx);
                    })),
                )
            })
            .into_any_element()
    }
}
