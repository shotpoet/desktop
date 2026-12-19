//! 项目的工作台：左侧为对话，右侧为画布（阶段页签与卡片）

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use shotpoet_core::agent::{Message, Session};

use crate::canvas::{self, Stage};
use crate::i18n::t;
use crate::store::{AppStore, StoreEvent};
use crate::theme::{ThemeExt, Typography};

pub struct WorkspaceView {
    pub(crate) store: Entity<AppStore>,
    pub(crate) edit: Option<String>,
    stage: Stage,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
}

impl WorkspaceView {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.chat.placeholder")));

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&store, |this, _, event: &StoreEvent, _| match event {
            StoreEvent::ScrollToBottom => this.scroll.scroll_to_bottom(),
        })
        .detach();

        Self { store, edit: None, stage: Stage::Script, composer, scroll: ScrollHandle::new() }
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().to_string();
        if text.trim().is_empty() {
            return;
        }

        self.composer.update(cx, |state, cx| state.set_value("", window, cx));
        self.store.update(cx, |store, cx| store.send(text, cx));
    }
}

/// 一条消息的界面
fn message_view(message: &Message) -> AnyElement {
    let user = message.role == "user";

    match message.kind.as_str() {
        "text" => {
            let body = TextView::markdown(("message", message.seq as usize), message.text().unwrap_or_default().to_owned());
            let row = div().h_flex().w_full().when(user, |row| row.justify_end());

            row.child(div().max_w(relative(0.92)).px_3().py_2().rounded(px(10.)).when(user, |bubble| bubble.bg(rgb(0xf1eee7))).child(body)).into_any_element()
        }
        "thought" => div().text_sm().opacity(0.55).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "operation" | "event" => div().w_full().flex().justify_center().text_xs().opacity(0.6).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "todo" => {
            let items = message.content.get("items").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(items.into_iter().map(|item| {
                    let mark = match item.get("status").and_then(Value::as_str) {
                        Some("completed") => "☑",
                        Some("in_progress") => "◐",
                        _ => "☐",
                    };

                    div().child(format!("{mark} {}", item.get("title").and_then(Value::as_str).unwrap_or_default()))
                }))
                .into_any_element()
        }
        "question" => {
            let questions = message.content.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_2()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(questions.into_iter().map(|question| {
                    let options: Vec<String> = question
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|options| options.iter().filter_map(|option| option.get("label").and_then(Value::as_str).map(str::to_owned)).collect())
                        .unwrap_or_default();

                    div()
                        .v_flex()
                        .gap_1()
                        .child(question.get("question").and_then(Value::as_str).unwrap_or_default().to_owned())
                        .child(div().text_sm().opacity(0.6).child(options.join(" / ")))
                }))
                .into_any_element()
        }
        "plan" => {
            let total = message.content.get("total").and_then(Value::as_i64).unwrap_or_default();
            let items = message.content.get("items").and_then(Value::as_array).map_or(0, Vec::len);
            let status = message.content.get("status").and_then(Value::as_str).unwrap_or_default();
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .child(div().child(format!("生成计划 · {items} 项 · {total} 积分 · {status}")))
                .child(div().text_sm().opacity(0.7).child(note))
                .into_any_element()
        }
        _ => {
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div().v_flex().gap_1().p_3().rounded(px(10.)).border_1().child(div().child(message.kind.clone())).child(div().text_sm().opacity(0.7).child(note)).into_any_element()
        }
    }
}


impl Render for WorkspaceView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let store = self.store.read(cx);
        let busy = store.session.as_ref().is_some_and(Session::busy);
        let has_session = store.session.is_some();
        let error = store.error.clone();
        let messages: Vec<AnyElement> = store.messages.iter().map(message_view).collect();

        let main = if has_session {
            div()
                .v_flex()
                .w(px(420.))
                .flex_none()
                .h_full()
                .child(
                    div()
                        .id("messages")
                        .track_scroll(&self.scroll)
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .p_4()
                        .overflow_y_scroll()
                        .children(messages),
                )
                .when_some(error, |column, error| column.child(div().px_4().text_sm().text_color(p.warning).child(error)))
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .child(Textarea::new(&self.composer).h(px(96.)))
                        .child(
                            div()
                                .h_flex()
                                .justify_end()
                                .gap_2()
                                .when(busy, |row| row.child(Button::new("stop").label(t("agent.chat.stop")).on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.stop(cx))))))
                                .child(Button::new("send").primary().label(t("agent.chat.send")).on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))),
                        ),
                )
        } else {
            div().w(px(420.)).flex_none().h_full().flex().items_center().justify_center().opacity(0.6).child(t("agent.chat.empty"))
        };

        let tabs = div().h_flex().gap_1().children(Stage::ALL.into_iter().map(|stage| {
            let active = self.stage == stage;

            div()
                .id(SharedString::from(format!("stage-{}", stage.label())))
                .px_3()
                .py_1()
                .rounded(px(8.))
                .cursor_pointer()
                .when(active, |tab| tab.bg(p.surface_hover))
                .child(stage.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stage = stage;
                    cx.notify();
                }))
        }));

        let card = if self.stage == Stage::Editing {
            canvas::framed(Stage::Editing, self.editing_body(cx))
        } else {
            let store = self.store.read(cx);
            canvas::stage_card(self.stage, store.board.as_ref(), &store.images)
        };

        let canvas_area = div()
            .v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(p.background)
            .child(div().h_flex().justify_center().py_3().child(tabs))
            .child(div().flex_1().min_h_0().flex().justify_center().px_6().pb_6().child(card));

        div().h_flex().size_full().bg(p.surface).child(main).child(canvas_area)
    }
}
