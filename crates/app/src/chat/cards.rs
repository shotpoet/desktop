//! 固定在输入框上方的待处理卡片：问答卡、剧本确认卡、计划卡与结果组卡

use std::collections::{BTreeMap, HashMap};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{
    ConfirmationContent, Message, MessageContent, PlanContent, PlanItem, QuestionContent, ResultCardItem, ResultsContent,
};
use shotpoet_core::api::models::Kind;

use super::{
    ChatPanel, Popup, Snap,
    text::{format_number, model_lines, plan_params, script_preview},
    typed,
    widgets::{Tip, alpha, menu_separator, model_row, outline_button, popup, primary_button, quiet_button, solid_button, spinner, thumb},
};
use crate::{
    i18n::{t, t_with, translate_server},
    store::chat::PlanOp,
    theme::{Palette, Typography},
    ui::icon,
};

pub fn stage_icon(stage: &str) -> &'static str {
    match stage {
        "script" => "agent-script",
        "assets" => "agent-assets",
        _ => "agent-storyboard",
    }
}

/// 计划所属的阶段：重做计划按其中有没有视频项归为视频或资产
pub fn plan_stage(plan: &PlanContent) -> &'static str {
    match plan.stage.as_str() {
        "redo" => {
            if plan.items.iter().any(|item| item.kind == "video") {
                "video"
            } else {
                "assets"
            }
        }
        "script" => "script",
        "assets" => "assets",
        "storyboard" => "storyboard",
        _ => "video",
    }
}

/// 卡头的「阶段 • 类型」，如 `资产 • 计划 • 重做`
fn stage_title(stage: &str, types: &[&str]) -> String {
    let mut parts = vec![t(&format!("agent.cards.stages.{stage}"))];

    parts.extend(types.iter().map(|kind| t(&format!("agent.cards.types.{kind}"))));
    parts.join(" • ")
}

/// 问答卡的阶段：早期的卡没有写入阶段时按项目进度推断
fn question_stage(content: &QuestionContent, store: &crate::store::AppStore) -> &'static str {
    match content.stage.as_deref() {
        Some("script") => "script",
        Some("assets") => "assets",
        Some("storyboard") => "storyboard",
        Some("video") => "video",
        _ => {
            let Some(board) = store.board.as_ref() else { return "script" };
            let project = &board.project;

            if project.script_confirmed_version == 0 || project.script_version != project.script_confirmed_version {
                "script"
            } else if board.shots.is_empty() {
                "assets"
            } else {
                "video"
            }
        }
    }
}

/// 每题的作答：选了某个选项，或选了「其他」并填写
#[derive(Clone, Default)]
pub struct Answer {
    pub option: Option<String>,
    pub other: bool,
    pub text: String,
}

impl Answer {
    fn value(&self) -> String {
        if self.other { self.text.trim().to_owned() } else { self.option.clone().unwrap_or_default() }
    }
}

#[derive(Default)]
pub struct QuestionUi {
    pub answers: HashMap<String, Answer>,
    pub index: usize,
    pub other: Option<Entity<InputState>>,
}

#[derive(Default)]
pub struct CardUi {
    /// 卡片的展开状态与记下它时的默认值：默认值变化（有新的卡片出现）时回到默认
    pub open: HashMap<i64, (bool, bool)>,
    pub question: HashMap<String, QuestionUi>,
    /// 正在填写原因的卡片：键为卡片标识加用途
    pub reason: HashMap<String, Entity<InputState>>,
    pub overrides: HashMap<String, HashMap<String, bool>>,
    pub adopted: HashMap<String, HashMap<String, bool>>,
}

impl CardUi {
    pub fn reset_plan_overrides(&mut self) {
        self.overrides.clear();
    }
}

/// 重试一项要花的积分：这一项加上程序因它跳过的下游项（依赖都已成功或也在重试之列），与服务端的范围一致
fn retry_credits(plan: Option<&PlanContent>, key: &str) -> i64 {
    let Some(plan) = plan else { return 0 };
    let mut retried = vec![key.to_owned()];

    loop {
        let mut grown = false;

        for item in &plan.items {
            if retried.contains(&item.key) || !(item.status == "skipped" || item.status == "cancelled") {
                continue;
            }
            let Some(skipped_by) = item.skipped_by.as_ref() else { continue };
            if !retried.contains(skipped_by) {
                continue;
            }

            let ready = item.depends_on.iter().all(|dep| {
                retried.contains(dep) || plan.items.iter().find(|entry| &entry.key == dep).is_some_and(|entry| entry.status == "succeeded")
            });
            if ready {
                retried.push(item.key.clone());
                grown = true;
            }
        }

        if !grown {
            break;
        }
    }

    plan.items.iter().filter(|item| retried.contains(&item.key)).map(|item| item.credits).sum()
}

/// 勾选的项，依赖的项（多级）没有勾选时也不发起
fn active_keys(items: &[PlanItem], chosen: &dyn Fn(&PlanItem) -> bool) -> HashMap<String, bool> {
    fn active(
        key: &str,
        items: &[PlanItem],
        chosen: &dyn Fn(&PlanItem) -> bool,
        result: &mut HashMap<String, bool>,
        seen: &mut Vec<String>,
    ) -> bool {
        if let Some(known) = result.get(key) {
            return *known;
        }

        let Some(item) = items.iter().find(|item| item.key == key) else { return true };

        if seen.iter().any(|entry| entry == key) {
            return false;
        }
        seen.push(key.to_owned());

        let value = chosen(item) && item.depends_on.iter().all(|dependency| active(dependency, items, chosen, result, seen));

        result.insert(key.to_owned(), value);

        value
    }

    let mut result = HashMap::new();

    for item in items {
        active(&item.key, items, chosen, &mut result, &mut Vec::new());
    }

    result
}

fn ratio_value(ratio: &str) -> f32 {
    let mut parts = ratio.split(':');
    let (Some(width), Some(height)) = (parts.next().and_then(|v| v.parse::<f32>().ok()), parts.next().and_then(|v| v.parse::<f32>().ok()))
    else {
        return 1.0;
    };

    if height > 0. { width / height } else { 1.0 }
}

impl ChatPanel {
    fn plan_of<'a>(&self, snap: &'a Snap, key: &str) -> Option<PlanContent> {
        snap.messages
            .iter()
            .find(|item| item.kind == "plan" && item.content.get("key").and_then(|value| value.as_str()) == Some(key))
            .and_then(|item| match typed(item) {
                MessageContent::Plan(plan) => Some(*plan),
                _ => None,
            })
    }

    /// 用户消息引用的结果卡：卡头的「阶段 • 结果」与阶段图标
    pub(super) fn results_title(&self, snap: &Snap, key: &str, _cx: &App) -> (String, &'static str) {
        let content = snap
            .messages
            .iter()
            .find(|item| item.kind == "results" && item.content.get("key").and_then(|value| value.as_str()) == Some(key))
            .and_then(|item| match typed(item) {
                MessageContent::Results(content) => Some(content),
                _ => None,
            });
        let plan = content.as_ref().and_then(|content| self.plan_of(snap, &content.plan));
        let stage = plan.as_ref().map_or_else(
            || {
                if content.as_ref().is_some_and(|content| content.items.iter().any(|item| item.target.shot.is_some())) {
                    "video"
                } else {
                    "assets"
                }
            },
            plan_stage,
        );

        (stage_title(stage, &["result"]), stage_icon(stage))
    }

    /// 输入框上方的区域：待处理的卡片、「输入消息」与输入框
    pub(super) fn render_dock(
        &mut self,
        snap: &Snap,
        pending: &[usize],
        replaced: bool,
        decision_key: &str,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let last = pending.len().saturating_sub(1);
        let cards: Vec<AnyElement> = pending
            .iter()
            .enumerate()
            .map(|(position, index)| {
                let message = snap.messages[*index].clone();

                div().flex_none().child(self.render_card(snap, &message, position == last, p, cx)).into_any_element()
            })
            .collect();
        let decision = decision_key.to_owned();

        div()
            .v_flex()
            .gap(px(8.))
            .when(!cards.is_empty(), |dock| {
                dock.child(
                    div()
                        .id("pending-cards")
                        .v_flex()
                        .gap(px(8.))
                        .max_h(px(504.))
                        .overflow_y_scroll()
                        .p(px(12.))
                        .m(px(-12.))
                        .children(cards),
                )
            })
            .when(replaced, |dock| {
                dock.child(
                    div().flex().justify_center().child(
                        div()
                            .id("type-instead")
                            .h(px(32.))
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .pr(px(12.))
                            .pl(px(8.))
                            .rounded_full()
                            .t_caption()
                            .text_color(p.secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.surface_hover).text_color(p.primary))
                            .child(icon("edit", 16, p.secondary))
                            .child(t("agent.chat.typeInstead"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.typing = decision.clone();
                                this.focus_composer(window, cx);
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(div().when(replaced, |s| s.hidden()).child(self.composer.clone()))
            .into_any_element()
    }

    fn render_card(&mut self, snap: &Snap, message: &Message, last: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        match typed(message) {
            MessageContent::Question(content) => self.question_card(message.seq, &content, last, p, cx),
            MessageContent::Confirmation(content) => self.confirmation_card(message.seq, &content, last, p, cx),
            MessageContent::Plan(content) => self.plan_card(snap, message.seq, &content, last, p, cx),
            MessageContent::Results(content) => self.results_card(snap, message.seq, &content, last, p, cx),
            _ => div().into_any_element(),
        }
    }

    /// 固定区的卡片外框：`surface` 底、圆角 20、浮层阴影，内边距 16；卡头为阶段图标、「阶段 • 类型」、计数与折叠箭头，点击卡头展开或收起
    #[allow(clippy::too_many_arguments)]
    fn card_shell(
        &mut self,
        seq: i64,
        last: bool,
        stage: &str,
        title: String,
        count: Option<AnyElement>,
        busy: bool,
        body: AnyElement,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let entry = self.cards.open.entry(seq).or_insert((last, last));

        if entry.1 != last {
            *entry = (last, last);
        }
        let open = entry.0;

        div()
            .id(SharedString::from(format!("card-{seq}")))
            .v_flex()
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .p(px(16.))
            .t_body()
            .text_color(p.primary)
            .child(
                div()
                    .id(SharedString::from(format!("card-head-{seq}")))
                    .h(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_flex()
                            .items_center()
                            .gap(px(6.))
                            .text_color(p.tertiary)
                            .child(icon(stage_icon(stage), 16, p.tertiary))
                            .child(div().min_w_0().truncate().t_caption_strong().child(title)),
                    )
                    .when(busy && !open, |s| s.child(spinner(SharedString::from(format!("card-spin-{seq}")), 14., p.accent)))
                    .children(count.map(|count| div().flex_none().t_caption().text_color(p.tertiary).child(count)))
                    .child(
                        div().my(px(-4.)).size(px(24.)).flex_none().flex().items_center().justify_center().rounded_full().child(
                            icon("chevron-down", 16, p.secondary)
                                .when(open, |svg| svg.with_transformation(Transformation::rotate(percentage(0.5)))),
                        ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(entry) = this.cards.open.get_mut(&seq) {
                            entry.0 = !entry.0;
                        }
                        cx.notify();
                    })),
            )
            .when(open, |card| {
                card.child(super::widgets::fade_in(
                    div().pt(px(8.)).v_flex().child(body),
                    SharedString::from(format!("card-body-{seq}-{open}")),
                ))
            })
            .into_any_element()
    }

    fn card_note(&self, text: &Option<String>, p: Palette) -> Option<AnyElement> {
        text.as_ref()
            .filter(|text| !text.is_empty())
            .map(|text| div().mb(px(12.)).t_body().text_color(p.primary).child(text.clone()).into_any_element())
    }

    // ---------- 问答卡 ----------

    fn question_card(&mut self, seq: i64, content: &QuestionContent, last: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let stage = question_stage(content, self.store.read(cx));
        let key = content.key.clone();
        let total = content.questions.len();
        let ui = self.cards.question.entry(key.clone()).or_default();
        let index = ui.index.min(total.saturating_sub(1));
        let Some(question) = content.questions.get(index).cloned() else { return div().into_any_element() };
        let answer = ui.answers.get(&question.key).cloned().unwrap_or_default();
        let other_input = ui.other.clone();
        let answered = !answer.value().is_empty();
        let is_last = index + 1 >= total;
        let busy = self.store.read(cx).chat.busy;

        let mut options = question.options.clone();
        options.sort_by_key(|option| std::cmp::Reverse(option.preferred.is_some()));
        let preferred = options.first().and_then(|option| option.preferred.clone());

        let option_row = |id: String, label: String, selected: bool| {
            div()
                .id(SharedString::from(id))
                .relative()
                .w_full()
                .min_h(px(36.))
                .flex()
                .items_start()
                .py(px(8.))
                .pr(px(32.))
                .pl(px(8.))
                .rounded(px(12.))
                .t_body()
                .text_color(p.secondary)
                .when(selected, |s| s.bg(p.surface_hover))
                .when(!selected && !busy, |s| s.hover(|s| s.bg(p.alpha1)))
                .when(!busy, |s| s.cursor_pointer())
                .child(div().min_w_0().child(label))
                .when(selected, |s| s.child(div().absolute().top(px(10.)).right(px(8.)).child(icon("check", 16, p.accent))))
        };

        let rows: Vec<AnyElement> = options
            .iter()
            .enumerate()
            .map(|(option_index, option)| {
                let label = option.label.clone();
                let qkey = question.key.clone();
                let ckey = key.clone();
                let selected = !answer.other && answer.option.as_deref() == Some(option.label.as_str());

                option_row(format!("q-{seq}-{index}-{option_index}"), option.label.clone(), selected)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.store.read(cx).chat.busy {
                            return;
                        }
                        if let Some(ui) = this.cards.question.get_mut(&ckey) {
                            ui.answers.insert(qkey.clone(), Answer { option: Some(label.clone()), other: false, text: String::new() });
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        let other_row = {
            let qkey = question.key.clone();
            let ckey = key.clone();

            option_row(format!("q-{seq}-{index}-other"), t("agent.cards.other"), answer.other).on_click(cx.listener(
                move |this, _, window, cx| {
                    if this.store.read(cx).chat.busy {
                        return;
                    }
                    let text = this
                        .cards
                        .question
                        .get(&ckey)
                        .and_then(|ui| ui.answers.get(&qkey))
                        .map(|answer| answer.text.clone())
                        .unwrap_or_default();
                    let input = this.text_input(&text, &t("agent.cards.otherPlaceholder"), window, cx);
                    let (sub_card, sub_question) = (ckey.clone(), qkey.clone());

                    this.subscribe_input(&input, window, cx, move |this, event, _, cx| match event {
                        InputEvent::Change => {
                            let value = this
                                .cards
                                .question
                                .get(&sub_card)
                                .and_then(|ui| ui.other.as_ref())
                                .map(|input| input.read(cx).value().to_string())
                                .unwrap_or_default();

                            if let Some(ui) = this.cards.question.get_mut(&sub_card) {
                                ui.answers.insert(sub_question.clone(), Answer { option: None, other: true, text: value });
                            }
                            cx.notify();
                        }
                        InputEvent::PressEnter { .. } => this.question_next(&sub_card, cx),
                        _ => {}
                    });

                    if let Some(ui) = this.cards.question.get_mut(&ckey) {
                        ui.other = Some(input);
                        ui.answers.insert(qkey.clone(), Answer { option: None, other: true, text });
                    }
                    cx.notify();
                },
            ))
        };

        let next_key = key.clone();
        let back_key = key.clone();
        let count = div()
            .h_flex()
            .child(div().t_caption_strong().text_color(p.accent).child((index + 1).to_string()))
            .child(div().t_caption_strong().child(format!(" / {total}")))
            .into_any_element();

        let body = div()
            .v_flex()
            .child(div().t_body().text_color(p.primary).child(question.question.clone()))
            .when_some(preferred, |s, preferred| {
                s.child(div().mt(px(4.)).truncate().t_caption().text_color(p.disabled).child(if preferred.project.is_empty() {
                    t("agent.cards.fromPreferences")
                } else {
                    t_with("agent.cards.fromPreferencesProject", &[("project", preferred.project.clone())])
                }))
            })
            .child(div().mt(px(12.)).v_flex().gap(px(1.)).children(rows).child(other_row))
            .when(answer.other, |s| {
                s.when_some(other_input, |s, input| {
                    s.child(
                        div()
                            .mt(px(16.))
                            .h(px(36.))
                            .flex()
                            .items_center()
                            .px(px(8.))
                            .rounded(px(12.))
                            .bg(p.background)
                            .t_body()
                            .text_color(p.primary)
                            .child(Input::new(&input).appearance(false).bordered(false).focus_bordered(false)),
                    )
                })
            })
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .gap(px(8.))
                    .when(index > 0, |s| {
                        s.child(
                            outline_button(format!("q-back-{seq}"), !busy, p)
                                .size(px(36.))
                                .px(px(0.))
                                .flex_none()
                                .child(icon("chevron-left", 20, p.secondary))
                                .tip(t("agent.cards.back"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(ui) = this.cards.question.get_mut(&back_key) {
                                        ui.index = ui.index.saturating_sub(1);
                                        ui.other = None;
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        solid_button(format!("q-next-{seq}"), answered && !busy, p)
                            .flex_1()
                            .child(if is_last {
                                div().child(t("agent.cards.submit")).into_any_element()
                            } else {
                                div()
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(t("agent.cards.next"))
                                    .child(icon("chevron-left", 20, p.surface).with_transformation(Transformation::rotate(percentage(0.5))))
                                    .into_any_element()
                            })
                            .on_click(cx.listener(move |this, _, _, cx| this.question_next(&next_key, cx))),
                    ),
            );

        self.card_shell(seq, last, stage, stage_title(stage, &[]), Some(count), false, body.into_any_element(), p, cx)
    }

    /// 下一题，最后一题时提交
    fn question_next(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(message) = self
            .store
            .read(cx)
            .messages
            .iter()
            .find(|message| message.kind == "question" && message.content.get("key").and_then(|value| value.as_str()) == Some(key))
            .cloned()
        else {
            return;
        };
        let MessageContent::Question(content) = typed(&message) else { return };
        let Some(ui) = self.cards.question.get_mut(key) else { return };
        let total = content.questions.len();
        let index = ui.index.min(total.saturating_sub(1));
        let answered = content
            .questions
            .get(index)
            .and_then(|question| ui.answers.get(&question.key))
            .is_some_and(|answer| !answer.value().is_empty());

        if !answered || self.store.read(cx).chat.busy {
            return;
        }

        if index + 1 < total {
            ui.index = index + 1;
            ui.other = None;
            cx.notify();
            return;
        }

        if content.questions.iter().any(|question| ui.answers.get(&question.key).is_none_or(|answer| answer.value().is_empty())) {
            return;
        }

        let answers: BTreeMap<String, Vec<String>> = content
            .questions
            .iter()
            .map(|question| (question.key.clone(), vec![ui.answers.get(&question.key).map(Answer::value).unwrap_or_default()]))
            .collect();
        let (seq, card) = (message.seq, content.key.clone());

        self.cards.question.remove(key);
        self.store.update(cx, |store, cx| store.answer_question(seq, card, answers, Vec::new(), cx));
    }

    // ---------- 剧本确认卡 ----------

    /// 一行原因输入：高 36、圆角 12、`background` 底，右侧 24 的清除按钮收起，其后 8 为 36 圆形的发送；Enter 发送、Esc 收起
    fn reason_input(
        &self,
        id: &str,
        input: &Entity<InputState>,
        placeholder: &str,
        busy: bool,
        on_send: impl Fn(&mut Self, String, &mut Context<Self>) + 'static,
        on_cancel: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let _ = placeholder;
        let input_for_send = input.clone();
        let on_send = std::rc::Rc::new(on_send);
        let send = on_send.clone();

        div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .h(px(36.))
                    .flex_1()
                    .min_w_0()
                    .h_flex()
                    .items_center()
                    .rounded(px(12.))
                    .bg(p.background)
                    .pr(px(6.))
                    .pl(px(8.))
                    .t_body()
                    .text_color(p.primary)
                    .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).bordered(false).focus_bordered(false)))
                    .child(
                        div()
                            .id(SharedString::from(format!("{id}-clear")))
                            .size(px(24.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .hover(|s| s.bg(p.surface_hover))
                            .child(icon("close", 16, p.secondary))
                            .tip(t("common.cancel"))
                            .on_click(cx.listener(move |this, _, _, cx| on_cancel(this, cx))),
                    ),
            )
            .child(
                div()
                    .id(SharedString::from(format!("{id}-send")))
                    .size(px(36.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(if busy { p.disabled } else { p.primary })
                    .when(!busy, |s| s.cursor_pointer())
                    .child(icon("arrow-up", 20, p.inverse))
                    .tip(t("agent.cards.send"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let value = input_for_send.read(cx).value().trim().to_owned();

                        if !this.store.read(cx).chat.busy {
                            send(this, value, cx);
                        }
                    })),
            )
            .into_any_element()
    }

    fn open_reason(
        &mut self,
        key: &str,
        placeholder: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_enter: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) {
        let input = self.text_input("", placeholder, window, cx);
        let target = key.to_owned();

        self.subscribe_input(&input, window, cx, move |this, event, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) && this.cards.reason.contains_key(&target) {
                on_enter(this, cx);
            }
        });
        self.cards.reason.insert(key.to_owned(), input);
        cx.notify();
    }

    fn confirmation_card(&mut self, seq: i64, content: &ConfirmationContent, last: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.store.read(cx).chat.busy;
        let reason_key = format!("confirm-{}", content.key);
        let asking = self.cards.reason.get(&reason_key).cloned();
        let body_text = self
            .store
            .read(cx)
            .board
            .as_ref()
            .and_then(|board| board.script.as_ref().map(|script| script.body.clone()))
            .unwrap_or_default();
        let preview = script_preview(&body_text);
        let card = content.key.clone();

        let mut body = div().v_flex().children(self.card_note(&Some(content.note.clone()), p));

        if !preview.title.is_empty() || !preview.section.is_empty() || !preview.text.is_empty() {
            body = body.child(
                div()
                    .relative()
                    .h(px(180.))
                    .overflow_hidden()
                    .rounded(px(12.))
                    .bg(p.background)
                    .border_1()
                    .border_color(p.alpha1)
                    .p(px(16.))
                    .text_color(p.primary)
                    .child(
                        div()
                            .v_flex()
                            .when(!preview.title.is_empty(), |s| s.child(div().truncate().t_heading().child(preview.title.clone())))
                            .when(!preview.subtitle.is_empty(), |s| {
                                s.child(div().mt(px(8.)).t_caption().line_clamp(2).child(preview.subtitle.clone()))
                            })
                            .when(!preview.section.is_empty(), |s| {
                                s.child(div().mt(px(8.)).truncate().t_body_strong().child(preview.section.clone()))
                            })
                            .when(!preview.text.is_empty(), |s| s.child(div().mt(px(8.)).t_caption().child(preview.text.clone()))),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(1.))
                            .right(px(1.))
                            .bottom(px(1.))
                            .h(px(80.))
                            .v_flex()
                            .rounded_b(px(12.))
                            .overflow_hidden()
                            .child(div().h(px(40.)).bg(linear_gradient(
                                180.,
                                linear_color_stop(alpha(p.background, 0.0), 0.),
                                linear_color_stop(p.background, 1.),
                            )))
                            .child(
                                div().flex_1().bg(p.background).flex().justify_center().child(
                                    div()
                                        .id(SharedString::from(format!("more-{seq}")))
                                        .h(px(32.))
                                        .h_flex()
                                        .items_center()
                                        .gap(px(4.))
                                        .px(px(8.))
                                        .rounded_full()
                                        .t_body()
                                        .text_color(p.accent)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.alpha1))
                                        .child(t("agent.cards.more"))
                                        .child(
                                            icon("chevron-left", 20, p.accent).with_transformation(Transformation::rotate(percentage(0.5))),
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let key = this.store.read(cx).project.clone().unwrap_or_default();

                                            this.locate("script", &key, None, cx);
                                        })),
                                ),
                            ),
                    ),
            );
        }

        let confirm_card = card.clone();
        let changes_card = card.clone();
        let changes_key = reason_key.clone();

        body = body.child(
            div().mt(px(16.)).child(match asking {
                Some(input) => {
                    let send_card = card.clone();
                    let cancel_key = reason_key.clone();

                    self.reason_input(
                        &format!("reason-{seq}"),
                        &input,
                        &t("agent.cards.changesPlaceholder"),
                        busy,
                        move |this, value, cx| {
                            this.store.update(cx, |store, cx| store.respond_confirmation(seq, send_card.clone(), false, value, cx));
                        },
                        move |this, cx| {
                            this.cards.reason.remove(&cancel_key);
                            cx.notify();
                        },
                        p,
                        cx,
                    )
                }
                None => div()
                    .grid()
                    .grid_cols(2)
                    .gap(px(8.))
                    .child(outline_button(format!("confirm-changes-{seq}"), !busy, p).child(t("agent.cards.requestChanges")).on_click(
                        cx.listener(move |this, _, window, cx| {
                            if this.store.read(cx).chat.busy {
                                return;
                            }
                            let (key, card, target) = (changes_key.clone(), changes_card.clone(), changes_key.clone());

                            this.open_reason(&key, &t("agent.cards.changesPlaceholder"), window, cx, move |this, cx| {
                                let value = this
                                    .cards
                                    .reason
                                    .get(&target)
                                    .map(|input| input.read(cx).value().trim().to_owned())
                                    .unwrap_or_default();

                                this.store.update(cx, |store, cx| store.respond_confirmation(seq, card.clone(), false, value, cx));
                            });
                        }),
                    ))
                    .child(solid_button(format!("confirm-ok-{seq}"), !busy, p).child(t("agent.cards.confirm")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if !this.store.read(cx).chat.busy {
                                this.store
                                    .update(cx, |store, cx| store.respond_confirmation(seq, confirm_card.clone(), true, String::new(), cx));
                            }
                        },
                    )))
                    .into_any_element(),
            }),
        );

        self.card_shell(seq, last, "script", stage_title("script", &["result"]), None, false, body.into_any_element(), p, cx)
    }

    // ---------- 计划卡 ----------

    fn model_line(&self, item: &PlanItem, color: Rgba, p: Palette, cx: &App) -> impl IntoElement {
        div()
            .h_flex()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .t_caption()
            .text_color(color)
            .child(super::widgets::model_icon(self.store.read(cx), &item.model, &item.kind, 16., p))
            .child(div().min_w_0().truncate().child(format!("{} · {}", item.model_name, plan_params(item, true))))
    }

    fn plan_card(&mut self, snap: &Snap, seq: i64, content: &PlanContent, last: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.store.read(cx).chat.busy;
        let stage = plan_stage(content);
        let heading = if content.stage == "redo" { stage_title(stage, &["plan", "redo"]) } else { stage_title(stage, &["plan"]) };
        let count = div().child(t_with("agent.cards.items", &[("count", content.items.len().to_string())])).into_any_element();

        if content.status != "pending" {
            let body = self.plan_run(seq, content, busy, p, cx);

            return self.card_shell(seq, last, stage, heading, Some(count), content.status == "running", body, p, cx);
        }

        let overrides = self.cards.overrides.get(&content.key).cloned().unwrap_or_default();
        let chosen = |item: &PlanItem| item.status == "pending" && overrides.get(&item.key).copied().unwrap_or(item.selected);
        let active = active_keys(&content.items, &chosen);
        let selected: Vec<&PlanItem> = content.items.iter().filter(|item| active.get(&item.key).copied().unwrap_or(false)).collect();
        let total: i64 = selected.iter().map(|item| item.credits).sum();
        let sent = active_keys(&content.items, &|item: &PlanItem| item.status == "pending" && item.selected);
        let changed = content
            .items
            .iter()
            .any(|item| active.get(&item.key).copied().unwrap_or(false) != sent.get(&item.key).copied().unwrap_or(false));
        let short = if content.balance < total {
            Some("notEnough")
        } else if !changed && content.usable < total {
            Some(match content.limited.as_str() {
                "member" => "memberLimited",
                "credits" => "creditsLimited",
                _ => "freeNotUsable",
            })
        } else {
            None
        };
        let selected_keys: Vec<String> = selected.iter().map(|item| item.key.clone()).collect();
        let run_card = content.key.clone();
        let decline_card = content.key.clone();
        let reason_key = format!("plan-{}", content.key);
        let asking = self.cards.reason.get(&reason_key).cloned();
        let assets = self.store.read(cx).board.as_ref().map(|board| board.assets.clone()).unwrap_or_default();

        let rows: Vec<AnyElement> = content
            .items
            .iter()
            .map(|item| {
                let on = active.get(&item.key).copied().unwrap_or(false);
                let blocked = overrides.get(&item.key).copied().unwrap_or(item.selected) && !on;
                let kind_tag = item.target.asset.as_ref().and_then(|key| assets.iter().find(|asset| &asset.key == key)).map(|asset| {
                    t(match asset.kind.as_str() {
                        "character" => "agent.assets.character",
                        "scene" => "agent.assets.scene",
                        _ => "agent.assets.prop",
                    })
                });
                let toggle_card = content.key.clone();
                let toggle_item = item.key.clone();
                let toggle_default = item.selected;
                let model_card = item.key.clone();
                let sound_card = content.key.clone();
                let sound_item = item.key.clone();
                let toggle_sound = item.muted;
                let unsupported = !item.muted && item.sound == Some(false);

                div()
                    .h_flex()
                    .items_start()
                    .gap(px(8.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .child(
                        div()
                            .id(SharedString::from(format!("plan-check-{}-{}", seq, item.key)))
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .when(busy || blocked || item.status != "pending", |s| s.opacity(0.4))
                            .when(!(busy || blocked || item.status != "pending"), |s| s.cursor_pointer())
                            .child(
                                div()
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(6.))
                                    .when(on, |s| s.bg(p.accent).child(icon("check", 16, p.inverse)))
                                    .when(!on, |s| s.border_2().border_color(p.border)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.store.read(cx).chat.busy || blocked {
                                    return;
                                }
                                let overrides = this.cards.overrides.entry(toggle_card.clone()).or_default();
                                let current = overrides.get(&toggle_item).copied().unwrap_or(toggle_default);

                                overrides.insert(toggle_item.clone(), !current);
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("plan-name-{}-{}", seq, item.key)))
                                            .min_w_0()
                                            .truncate()
                                            .t_body()
                                            .text_color(p.secondary)
                                            .child(item.name.clone())
                                            .when(!item.reason.is_empty(), |s| s.tip(item.reason.clone())),
                                    )
                                    .children(kind_tag.map(|tag| {
                                        div()
                                            .flex_none()
                                            .px(px(6.))
                                            .rounded(px(6.))
                                            .bg(p.background)
                                            .t_body()
                                            .text_color(p.tertiary)
                                            .child(tag)
                                    })),
                            )
                            .child(if item.status == "pending" || item.status == "failed" {
                                let item_key = item.key.clone();

                                div()
                                    .h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("plan-model-{}-{}", seq, item.key)))
                                            .min_w_0()
                                            .h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .mx(px(-4.))
                                            .px(px(4.))
                                            .rounded(px(4.))
                                            .t_caption()
                                            .text_color(p.tertiary)
                                            .when(!busy, |s| s.cursor_pointer().hover(|s| s.bg(p.alpha1).text_color(p.secondary)))
                                            .child(super::widgets::model_icon(self.store.read(cx), &item.model, &item.kind, 16., p))
                                            .child(div().min_w_0().truncate().child(format!(
                                                "{} · {}",
                                                item.model_name,
                                                plan_params(item, false)
                                            )))
                                            .child(icon("chevron-down", 16, p.tertiary))
                                            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                                if this.store.read(cx).chat.busy {
                                                    return;
                                                }
                                                let at = event.position();

                                                this.store.update(cx, |store, cx| store.chat_load_models(cx));
                                                this.open_popup(Popup::PlanModel(item_key.clone()), point(at.x, at.y + px(12.)), cx);
                                                let _ = &model_card;
                                            })),
                                    )
                                    .when(item.kind == "video" && item.status == "pending", |row| {
                                        row.child(
                                            div()
                                                .id(SharedString::from(format!("plan-sound-{}-{}", seq, item.key)))
                                                .size(px(20.))
                                                .flex_none()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded(px(4.))
                                                .when(!busy, |s| s.cursor_pointer().hover(|s| s.bg(p.alpha1)))
                                                .child(sound_icon(
                                                    item.muted || unsupported,
                                                    if unsupported {
                                                        p.warning
                                                    } else if item.muted {
                                                        p.tertiary
                                                    } else {
                                                        p.secondary
                                                    },
                                                ))
                                                .tip(t(if item.muted {
                                                    "agent.cards.soundOff"
                                                } else if unsupported {
                                                    "agent.cards.soundUnsupported"
                                                } else {
                                                    "agent.cards.soundOn"
                                                }))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.store.read(cx).chat.busy {
                                                        return;
                                                    }
                                                    let (plan, item) = (sound_card.clone(), sound_item.clone());

                                                    this.store.update(cx, |store, cx| {
                                                        store.plan_action(
                                                            plan,
                                                            PlanOp::Sound { item, sound: toggle_sound },
                                                            "agent.cards.changeSoundFailed",
                                                            cx,
                                                        )
                                                    });
                                                })),
                                        )
                                    })
                                    .into_any_element()
                            } else {
                                self.model_line(item, p.tertiary, p, cx).into_any_element()
                            })
                            .when(item.status == "failed", |s| {
                                s.child(div().t_caption().text_color(p.warning).child(
                                    item.error.as_ref().map_or_else(|| t("agent.cards.status.failed"), |error| translate_server(error)),
                                ))
                            }),
                    )
                    .child(if item.local {
                        div()
                            .id(SharedString::from(format!("plan-local-{}-{}", seq, item.key)))
                            .h(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .px(px(6.))
                            .rounded(px(6.))
                            .bg(p.background)
                            .t_caption()
                            .text_color(p.tertiary)
                            .child(match item.cost.filter(|cost| *cost > 0.) {
                                Some(cost) => t_with("agent.cards.localCost", &[("cost", format!("${cost:.2}"))]),
                                None => t("agent.cards.local"),
                            })
                            .tip(t("agent.cards.localHint"))
                            .into_any_element()
                    } else {
                        credits(item.credits, p.accent).h(px(20.)).t_body().into_any_element()
                    })
                    .into_any_element()
            })
            .collect();

        let body = div()
            .v_flex()
            .children(self.card_note(&Some(content.note.clone()), p))
            .child(div().v_flex().gap(px(1.)).children(rows))
            .child(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(p.alpha1)
                    .px(px(4.))
                    .pt(px(8.))
                    .t_body()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(p.tertiary)
                            .child(t("agent.cards.balance"))
                            .child(credits(content.balance, p.secondary)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(p.accent)
                            .child(t("agent.cards.credits"))
                            .child(credits(total, p.accent)),
                    ),
            )
            .when_some(short, |s, short| {
                s.child(div().mt(px(8.)).px(px(4.)).t_caption().text_color(p.warning).child(
                    div().child(t(&format!("agent.cards.{short}"))).when(short != "memberLimited", |s| {
                        s.child(" ").child(div().underline().text_color(p.primary).child(t("nav.buyCredits")))
                    }),
                ))
            })
            .child(div().mt(px(12.)).child(match asking {
                Some(input) => {
                    let cancel_key = reason_key.clone();
                    let send_card = decline_card.clone();

                    self.reason_input(
                        &format!("decline-{seq}"),
                        &input,
                        &t("agent.cards.notNowPlaceholder"),
                        busy,
                        move |this, value, cx| {
                            let plan = send_card.clone();

                            this.store.update(cx, |store, cx| {
                                store.plan_action(plan, PlanOp::Decline { reason: value }, "agent.cards.respondFailed", cx)
                            });
                        },
                        move |this, cx| {
                            this.cards.reason.remove(&cancel_key);
                            cx.notify();
                        },
                        p,
                        cx,
                    )
                }
                None => {
                    let can_run = !busy && short.is_none() && !selected_keys.is_empty();
                    let open_key = reason_key.clone();
                    let target = reason_key.clone();
                    let decline = decline_card.clone();

                    div()
                        .grid()
                        .grid_cols(2)
                        .gap(px(8.))
                        .child(outline_button(format!("plan-notnow-{seq}"), !busy, p).child(t("agent.cards.notNow")).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if this.store.read(cx).chat.busy {
                                    return;
                                }
                                let (plan, target) = (decline.clone(), target.clone());

                                this.open_reason(&open_key, &t("agent.cards.notNowPlaceholder"), window, cx, move |this, cx| {
                                    let value = this
                                        .cards
                                        .reason
                                        .get(&target)
                                        .map(|input| input.read(cx).value().trim().to_owned())
                                        .unwrap_or_default();

                                    this.store.update(cx, |store, cx| {
                                        store.plan_action(plan.clone(), PlanOp::Decline { reason: value }, "agent.cards.respondFailed", cx)
                                    });
                                });
                            },
                        )))
                        .child(primary_button(format!("plan-run-{seq}"), t("agent.cards.runPlan"), can_run, p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if !can_run {
                                    return;
                                }
                                let (plan, selected) = (run_card.clone(), selected_keys.clone());

                                this.store.update(cx, |store, cx| {
                                    store.plan_action(plan, PlanOp::Run { selected, expected: total }, "agent.cards.runFailed", cx)
                                });
                            },
                        )))
                        .into_any_element()
                }
            }));

        let _ = snap;

        self.card_shell(seq, last, stage, heading, Some(count), false, body.into_any_element(), p, cx)
    }

    /// 媒体的预览图路径：镜头媒体与资产版本按标识找
    pub(super) fn media_image(&self, media: &str, cx: &App) -> Option<String> {
        let store = self.store.read(cx);
        let board = store.board.as_ref()?;

        for shot in &board.shots {
            if let Some(item) = shot.media.iter().find(|item| item.key == media) {
                return board
                    .output(item.generation.as_deref(), item.output, item.upload.as_deref())
                    .and_then(|output| output.image.clone().or_else(|| output.file.clone()));
            }
        }

        for asset in &board.assets {
            if let Some(version) = asset.versions.iter().find(|version| version.key == media) {
                return board
                    .output(version.generation.as_deref(), version.output, version.upload.as_deref())
                    .and_then(|output| output.image.clone().or_else(|| output.file.clone()));
            }
        }

        None
    }

    fn media_kind(&self, media: &str, cx: &App) -> Option<String> {
        let board = self.store.read(cx).board.as_ref()?;

        board.shots.iter().flat_map(|shot| shot.media.iter()).find(|item| item.key == media).map(|item| item.kind.clone()).or_else(|| {
            board.assets.iter().flat_map(|asset| asset.versions.iter()).any(|version| version.key == media).then(|| "image".to_owned())
        })
    }

    fn item_ratio(&self, shot: Option<&str>, cx: &App) -> f32 {
        let Some(board) = self.store.read(cx).board.as_ref() else { return 1.0 };
        let Some(shot) = shot.and_then(|key| board.shots.iter().find(|item| item.key == key)) else { return 1.0 };
        let ratio = board
            .episodes
            .iter()
            .find(|episode| episode.key == shot.episode)
            .and_then(|episode| episode.ratio.clone())
            .filter(|ratio| !ratio.is_empty())
            .unwrap_or_else(|| board.project.ratio.clone());

        ratio_value(&ratio)
    }

    /// 生成中卡：「已开始的生成会继续完成」与模型小字，其下逐行为各项，底部整行为「停止」
    fn plan_run(&mut self, seq: i64, content: &PlanContent, busy: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let running = content.status == "running";
        let mut wanted = Vec::new();

        let rows: Vec<AnyElement> = content
            .items
            .iter()
            .map(|item| {
                let progress = matches!(item.status.as_str(), "pending" | "waiting" | "running");
                let ratio = if item.kind == "video" { self.item_ratio(item.target.shot.as_deref(), cx) } else { 1.0 };
                let width = px(40. * ratio);
                let path = item.media.as_ref().filter(|_| item.status == "succeeded").and_then(|media| self.media_image(media, cx));
                let image = path.as_deref().and_then(|path| {
                    wanted.push(path.to_owned());

                    self.store.read(cx).image(path)
                });
                let (kind, key) = match (&item.target.asset, &item.target.shot) {
                    (Some(asset), _) => ("asset", asset.clone()),
                    (_, Some(shot)) => ("shot", shot.clone()),
                    _ => ("", String::new()),
                };
                let media = item.media.clone();
                let error = item.error.as_ref().filter(|_| item.status == "failed").map(|error| translate_server(error));

                div()
                    .h_flex()
                    .min_h(px(56.))
                    .items_center()
                    .gap(px(12.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .child(if item.status == "succeeded" && path.is_some() {
                        thumb(image, width, px(40.), 8., if item.kind == "video" { "type-video" } else { "image-sparkle" }, p)
                            .id(SharedString::from(format!("run-thumb-{seq}-{}", item.key)))
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if !kind.is_empty() {
                                    this.locate(kind, &key, media.clone(), cx);
                                }
                            }))
                            .into_any_element()
                    } else {
                        div()
                            .w(width)
                            .h(px(40.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .bg(p.background)
                            .child(if progress {
                                spinner(SharedString::from(format!("run-spin-{seq}-{}", item.key)), 14., p.accent).into_any_element()
                            } else if item.status == "failed" {
                                icon("close", 16, p.warning).into_any_element()
                            } else {
                                icon("minus", 16, p.tertiary).into_any_element()
                            })
                            .into_any_element()
                    })
                    .child(div().flex_1().min_w_0().truncate().t_body().text_color(p.secondary).child(item.name.clone()))
                    .child(match item.status.as_str() {
                        "succeeded" => div().flex_none().t_body().text_color(p.success).child(t("agent.cards.success")).into_any_element(),
                        "failed" => div()
                            .id(SharedString::from(format!("run-fail-{seq}-{}", item.key)))
                            .flex_none()
                            .t_body()
                            .text_color(p.warning)
                            .child(t("agent.cards.status.failed"))
                            .when_some(error, |s, error| s.tip(error))
                            .into_any_element(),
                        "skipped" | "cancelled" | "waiting" => div()
                            .flex_none()
                            .t_body()
                            .text_color(p.tertiary)
                            .child(t(&format!("agent.cards.status.{}", item.status)))
                            .into_any_element(),
                        _ => div().into_any_element(),
                    })
                    .into_any_element()
            })
            .collect();

        self.store.update(cx, |store, cx| {
            for path in wanted {
                store.ensure_image(&path, cx);
            }
        });

        div()
            .v_flex()
            .child(div().t_body().text_color(p.primary).child(t("agent.cards.startedFinish")))
            .child(
                div()
                    .mt(px(4.))
                    .v_flex()
                    .gap(px(4.))
                    .children(model_lines(&content.items).into_iter().map(|item| self.model_line(item, p.tertiary, p, cx))),
            )
            .child(div().mt(px(12.)).v_flex().gap(px(1.)).children(rows))
            .when(running, |s| {
                s.child(outline_button(format!("plan-stop-{seq}"), !busy, p).mt(px(16.)).w_full().child(t("agent.cards.stop")).on_click(
                    cx.listener(|this, _, _, cx| {
                        if !this.store.read(cx).chat.busy {
                            this.store.update(cx, |store, cx| store.stop(cx));
                        }
                    }),
                ))
            })
            .into_any_element()
    }

    // ---------- 结果组卡 ----------

    fn results_card(
        &mut self,
        snap: &Snap,
        seq: i64,
        content: &ResultsContent,
        last: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let busy = self.store.read(cx).chat.busy;
        let plan = self.plan_of(snap, &content.plan);
        let stage = plan
            .as_ref()
            .map_or_else(|| if content.items.iter().any(|item| item.target.shot.is_some()) { "video" } else { "assets" }, plan_stage);
        let adopted = self.cards.adopted.get(&content.key).cloned().unwrap_or_default();
        let target_key = |item: &ResultCardItem| {
            item.target
                .asset
                .as_ref()
                .map_or_else(|| format!("shot:{}", item.target.shot.clone().unwrap_or_default()), |asset| format!("asset:{asset}"))
        };
        let kind_of = |this: &Self, item: &ResultCardItem, cx: &App| {
            plan.as_ref()
                .and_then(|plan| plan.items.iter().find(|entry| entry.key == item.key))
                .map(|entry| entry.kind.clone())
                .or_else(|| item.kind.clone())
                .or_else(|| this.media_kind(&item.media, cx))
                .unwrap_or_else(|| "image".to_owned())
        };
        let is_adopted = |item: &ResultCardItem| item.status == "succeeded" && adopted.get(&item.media).copied().unwrap_or(item.adopted);
        let mut wanted = Vec::new();

        let rows: Vec<AnyElement> = content
            .items
            .iter()
            .map(|item| {
                let current = plan.as_ref().and_then(|plan| plan.items.iter().find(|entry| entry.key == item.key)).cloned();
                let kind = kind_of(self, item, cx);
                let same: Vec<&ResultCardItem> = content.items.iter().filter(|other| target_key(other) == target_key(item)).collect();
                let order =
                    if same.len() > 1 { same.iter().position(|other| other.key == item.key).map_or(0, |index| index + 1) } else { 0 };
                let base_name = self.target_name(item.target.asset.as_deref(), item.target.shot.as_deref(), cx);
                let name = if order > 0 { format!("{base_name} #{order}") } else { base_name.clone() };
                let live = if item.status == "failed" {
                    current.as_ref().map_or("failed", |entry| entry.status.as_str()).to_owned()
                } else {
                    item.status.clone()
                };
                let retrying = matches!(live.as_str(), "pending" | "waiting" | "running");
                let raw = if item.status == "failed" { current.as_ref().and_then(|entry| entry.error.clone()) } else { None }
                    .or_else(|| item.error.clone());
                let error = raw.map(|raw| translate_server(&raw));
                let checked = is_adopted(item);
                let ratio = if item.target.shot.is_some() { self.item_ratio(item.target.shot.as_deref(), cx) } else { 1.0 };
                let width = px(40. * ratio);
                let path = (!item.media.is_empty() && (item.status == "succeeded" || item.status == "superseded"))
                    .then(|| self.media_image(&item.media, cx))
                    .flatten();
                let image = path.as_deref().and_then(|path| {
                    wanted.push(path.to_owned());

                    self.store.read(cx).image(path)
                });
                let (loc_kind, loc_key) = match (&item.target.asset, &item.target.shot) {
                    (Some(asset), _) => ("asset", asset.clone()),
                    (_, Some(shot)) => ("shot", shot.clone()),
                    _ => ("", String::new()),
                };
                let viewable = item.status != "failed" && !item.media.is_empty() && !loc_kind.is_empty();
                let media = item.media.clone();
                let retry_credits_value = retry_credits(plan.as_ref(), &item.key);
                let plan_key = content.plan.clone();
                let item_key = item.key.clone();
                let toggle_media = item.media.clone();
                let toggle_card = content.key.clone();
                let toggles: Vec<(String, bool)> = if checked {
                    vec![(item.media.clone(), false)]
                } else {
                    let mut changes = vec![(item.media.clone(), true)];

                    changes.extend(
                        content
                            .items
                            .iter()
                            .filter(|other| {
                                other.key != item.key
                                    && other.status == "succeeded"
                                    && target_key(other) == target_key(item)
                                    && kind_of(self, other, cx) == kind
                            })
                            .map(|other| (other.media.clone(), false)),
                    );
                    changes
                };
                let _ = toggle_media;
                let (view_kind, view_key, view_media) = (loc_kind, loc_key.clone(), media.clone());
                let (thumb_kind, thumb_key, thumb_media) = (loc_kind, loc_key, media);
                let model_item = item.key.clone();
                let skip_plan = plan_key.clone();
                let skip_item = item_key.clone();
                let retry_plan = plan_key.clone();
                let retry_item = item_key.clone();

                div()
                    .h_flex()
                    .items_start()
                    .gap(px(12.))
                    .p(px(8.))
                    .rounded(px(12.))
                    .when(item.status == "superseded", |s| s.opacity(0.5))
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(if path.is_some() {
                                let el = thumb(image, width, px(40.), 8., if kind == "video" { "type-video" } else { "image-sparkle" }, p)
                                    .id(SharedString::from(format!("res-thumb-{seq}-{}", item.key)));

                                if viewable {
                                    el.cursor_pointer()
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.locate(thumb_kind, &thumb_key, Some(thumb_media.clone()), cx)
                                        }))
                                        .into_any_element()
                                } else {
                                    el.into_any_element()
                                }
                            } else {
                                div()
                                    .w(width)
                                    .h(px(40.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(8.))
                                    .bg(p.background)
                                    .child(if retrying {
                                        spinner(SharedString::from(format!("res-spin-{seq}-{}", item.key)), 14., p.accent)
                                            .into_any_element()
                                    } else if live == "failed" {
                                        icon("close", 16, p.warning).into_any_element()
                                    } else {
                                        icon("minus", 16, p.tertiary).into_any_element()
                                    })
                                    .into_any_element()
                            })
                            .when(item.status == "succeeded", |s| {
                                s.child(
                                    div()
                                        .id(SharedString::from(format!("res-check-{seq}-{}", item.key)))
                                        .absolute()
                                        .right(px(-6.))
                                        .bottom(px(-6.))
                                        .size(px(20.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .when(!busy, |s| s.cursor_pointer())
                                        .child(
                                            div()
                                                .size(px(16.))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .rounded_full()
                                                .when(checked, |s| s.bg(p.accent))
                                                .when(!checked, |s| s.bg(p.surface).border_1().border_color(p.border_strong))
                                                .when(checked, |s| s.child(icon("check", 12, p.inverse))),
                                        )
                                        .tip(t_with(
                                            "agent.cards.adoptItem",
                                            &[("name", base_name.clone()), ("index", order.max(1).to_string())],
                                        ))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if this.store.read(cx).chat.busy {
                                                return;
                                            }
                                            let entry = this.cards.adopted.entry(toggle_card.clone()).or_default();

                                            for (media, value) in &toggles {
                                                entry.insert(media.clone(), *value);
                                            }
                                            cx.notify();
                                        })),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .gap(px(2.))
                            .child(
                                div()
                                    .h_flex()
                                    .min_w_0()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().flex_1().min_w_0().truncate().t_body().text_color(p.secondary).child(name))
                                    .when(viewable, |s| {
                                        s.child(
                                            div()
                                                .id(SharedString::from(format!("res-view-{seq}-{}", item.key)))
                                                .my(px(-2.))
                                                .mr(px(-4.))
                                                .h(px(24.))
                                                .flex_none()
                                                .h_flex()
                                                .items_center()
                                                .rounded_full()
                                                .pl(px(6.))
                                                .t_body()
                                                .text_color(p.accent)
                                                .cursor_pointer()
                                                .hover(|s| s.bg(p.alpha1))
                                                .child(t("agent.cards.view"))
                                                .child(
                                                    icon("chevron-left", 20, p.accent)
                                                        .with_transformation(Transformation::rotate(percentage(0.5))),
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.locate(view_kind, &view_key, Some(view_media.clone()), cx)
                                                })),
                                        )
                                    }),
                            )
                            .when(item.status == "superseded", |s| {
                                s.child(div().t_caption().text_color(p.tertiary).child(t("agent.cards.superseded")))
                            })
                            .when(retrying, |s| s.child(div().t_caption().text_color(p.tertiary).child(t("agent.cards.retrying"))))
                            .when(item.status == "failed" && live == "succeeded", |s| {
                                s.child(div().t_caption().text_color(p.tertiary).child(t("agent.cards.retried")))
                            })
                            .when(live == "failed", |s| {
                                s.child(
                                    div()
                                        .t_caption()
                                        .text_color(p.warning)
                                        .child(error.clone().unwrap_or_else(|| t("agent.cards.status.failed"))),
                                )
                                .when(item.refunded.is_some_and(|value| value > 0), |s| {
                                    s.child(
                                        div().t_caption().text_color(p.tertiary).child(t_with(
                                            "agent.cards.refunded",
                                            &[("credits", format_number(item.refunded.unwrap_or(0)))],
                                        )),
                                    )
                                })
                                .child(
                                    div()
                                        .h_flex()
                                        .flex_wrap()
                                        .ml(px(-16.))
                                        .child(
                                            quiet_button(format!("res-retry-{seq}-{}", item.key), !busy, p)
                                                .child(icon("retry", 16, p.secondary))
                                                .child(t_with(
                                                    "agent.cards.retryCredits",
                                                    &[("credits", format_number(retry_credits_value))],
                                                ))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.store.read(cx).chat.busy {
                                                        return;
                                                    }
                                                    let (plan, item) = (retry_plan.clone(), retry_item.clone());

                                                    this.store.update(cx, |store, cx| {
                                                        store.plan_action(
                                                            plan,
                                                            PlanOp::Retry { item, model: None, expected: Some(retry_credits_value) },
                                                            "agent.cards.actionFailed",
                                                            cx,
                                                        )
                                                    });
                                                })),
                                        )
                                        .child(
                                            quiet_button(format!("res-model-{seq}-{}", item.key), !busy, p)
                                                .pr(px(12.))
                                                .child(t("agent.cards.changeModel"))
                                                .child(icon("chevron-right", 16, p.tertiary))
                                                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                                    if this.store.read(cx).chat.busy {
                                                        return;
                                                    }
                                                    let at = event.position();

                                                    this.store.update(cx, |store, cx| store.chat_load_models(cx));
                                                    this.open_popup(Popup::RetryModel(model_item.clone()), point(at.x, at.y + px(12.)), cx);
                                                })),
                                        )
                                        .child(
                                            quiet_button(format!("res-skip-{seq}-{}", item.key), !busy, p)
                                                .child(t("agent.cards.skip"))
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    if this.store.read(cx).chat.busy {
                                                        return;
                                                    }
                                                    let (plan, item) = (skip_plan.clone(), skip_item.clone());

                                                    this.store.update(cx, |store, cx| {
                                                        store.plan_action(plan, PlanOp::Skip { item }, "agent.cards.actionFailed", cx)
                                                    });
                                                })),
                                        ),
                                )
                            })
                            .when(live == "skipped" || live == "cancelled", |s| {
                                s.child(div().t_caption().text_color(p.tertiary).child(match &error {
                                    Some(error) => format!("{} · {error}", t("agent.cards.status.skipped")),
                                    None => t("agent.cards.status.skipped"),
                                }))
                            })
                            .children(item.review.as_ref().filter(|review| !review.verdict.is_empty()).map(|review| {
                                div()
                                    .t_caption()
                                    .text_color(if review.verdict == "pass" { p.success } else { p.warning })
                                    .child(if review.verdict == "pass" { t("agent.cards.looksRight") } else { review.reason.clone() })
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        self.store.update(cx, |store, cx| {
            for path in wanted {
                store.ensure_image(&path, cx);
            }
        });

        let chosen: Vec<String> = content.items.iter().filter(|item| is_adopted(item)).map(|item| item.media.clone()).collect();
        let key = content.key.clone();
        let card = content.key.clone();
        let results_busy = busy;

        let body = div().v_flex().children(self.card_note(&content.note, p)).child(div().v_flex().gap(px(1.)).children(rows)).child(
            div()
                .mt(px(16.))
                .grid()
                .grid_cols(2)
                .gap(px(8.))
                .child(outline_button(format!("res-changes-{seq}"), !busy, p).child(t("agent.cards.requestChanges")).on_click(cx.listener(
                    move |this, _, window, cx| {
                        if this.store.read(cx).chat.busy {
                            return;
                        }
                        let Some(session) = this.store.read(cx).session.as_ref().map(|session| session.key.clone()) else { return };

                        this.changes = Some((session, key.clone()));
                        this.focus_composer(window, cx);
                        cx.notify();
                    },
                )))
                .child(solid_button(format!("res-confirm-{seq}"), !results_busy, p).child(t("agent.cards.confirm")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if this.store.read(cx).chat.busy {
                            return;
                        }
                        let (card, adopted) = (card.clone(), chosen.clone());

                        this.cards.adopted.remove(&card);
                        this.store.update(cx, |store, cx| store.confirm_results(seq, card, adopted, cx));
                    },
                ))),
        );

        self.card_shell(seq, last, stage, stage_title(stage, &["result"]), None, false, body.into_any_element(), p, cx)
    }

    // ---------- 模型菜单 ----------

    fn model_choices(&self, kind: &str, cx: &App) -> Vec<shotpoet_core::api::models::Model> {
        let target = if kind == "video" { Kind::Video } else { Kind::Image };

        self.store.read(cx).chat.models.iter().filter(|model| model.kind == target).cloned().collect()
    }

    /// 计划项的模型菜单：「自动」与同类型的模型，当前的打勾；承接不了这一项参数的模型置灰，都承接不了时「自动」也置灰；
    /// 自带渠道的模型标出「自带渠道」，想要声音的视频项里不支持声音的模型标出「无声」
    pub(super) fn plan_model_menu(&self, snap: &Snap, item_key: &str, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let found = snap
            .messages
            .iter()
            .filter_map(|message| match typed(message) {
                MessageContent::Plan(plan) if plan.status == "pending" => {
                    plan.items.iter().find(|item| item.key == item_key).cloned().map(|item| (plan.key.clone(), item))
                }
                _ => None,
            })
            .last();
        let Some((plan, item)) = found else { return div().into_any_element() };
        let current = if item.auto { "auto".to_owned() } else { item.model.clone() };
        let models = self.model_choices(&item.kind, cx);
        let store = self.store.read(cx);
        let wants_sound = item.kind == "video" && !item.muted;
        let any_fits = models.iter().any(|model| super::text::fits_item(model, &item));
        let pick = |id: &str, plan: &str, item: &str| {
            let (id, plan, item) = (id.to_owned(), plan.to_owned(), item.to_owned());

            cx.listener(move |this, _, _, cx| {
                this.close_popup(cx);
                this.store.update(cx, |store, cx| {
                    store.plan_action(
                        plan.clone(),
                        PlanOp::Model { item: item.clone(), model: id.clone() },
                        "agent.cards.changeModelFailed",
                        cx,
                    )
                });
            })
        };
        let auto_enabled = current == "auto" || any_fits;
        let auto_row = model_row(
            "pm-auto",
            super::widgets::model_icon(store, "", &item.kind, 20., p),
            t("agent.composer.auto"),
            None,
            current == "auto",
            auto_enabled,
            p,
        );

        popup(p)
            .w(px(288.))
            .max_h(px(440.))
            .child(
                div()
                    .id("plan-model-list")
                    .v_flex()
                    .overflow_y_scroll()
                    .child(if auto_enabled {
                        auto_row.on_click(pick("auto", &plan, &item.key)).into_any_element()
                    } else {
                        auto_row.into_any_element()
                    })
                    .child(menu_separator(p))
                    .children(models.iter().map(|model| {
                        let selected = model.id == current;
                        let enabled = selected || super::text::fits_item(model, &item);
                        let own = store.chat.own_models.contains(&model.id);
                        let silent = wants_sound && super::text::silent_model(model, &item);
                        let trail = [own.then(|| t("agent.cards.local")), silent.then(|| t("agent.cards.silent"))]
                            .into_iter()
                            .flatten()
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let row = model_row(
                            SharedString::from(format!("pm-{}", model.id)),
                            super::widgets::model_icon(store, &model.id, &item.kind, 20., p),
                            model.name.clone(),
                            (!trail.is_empty()).then_some(trail),
                            selected,
                            enabled,
                            p,
                        );

                        if enabled { row.on_click(pick(&model.id, &plan, &item.key)).into_any_element() } else { row.into_any_element() }
                    })),
            )
            .into_any_element()
    }

    /// 失败项的更换模型菜单：「自动」与同类型的模型，当前的模型不可选，选后以它重试
    pub(super) fn retry_model_menu(&self, snap: &Snap, item_key: &str, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let found = snap
            .messages
            .iter()
            .filter_map(|message| match typed(message) {
                MessageContent::Results(card) => Some(card),
                _ => None,
            })
            .flat_map(|card| card.items.into_iter().map(move |item| (card.plan.clone(), item)))
            .filter(|(_, item)| item.key == item_key)
            .last();
        let Some((plan_key, result)) = found else { return div().into_any_element() };
        let plan = self.plan_of(snap, &plan_key);
        let current = plan.as_ref().and_then(|plan| plan.items.iter().find(|item| item.key == item_key)).map(|item| item.model.clone());
        let kind = plan
            .as_ref()
            .and_then(|plan| plan.items.iter().find(|item| item.key == item_key))
            .map(|item| item.kind.clone())
            .or(result.kind.clone())
            .unwrap_or_else(|| "image".into());
        let models = self.model_choices(&kind, cx);
        let credits = retry_credits(plan.as_ref(), item_key);
        let store = self.store.read(cx);
        let pick = |id: &str| {
            let (id, plan, item) = (id.to_owned(), plan_key.clone(), item_key.to_owned());

            cx.listener(move |this, _, _, cx| {
                this.close_popup(cx);
                this.store.update(cx, |store, cx| {
                    store.plan_action(
                        plan.clone(),
                        PlanOp::Retry { item: item.clone(), model: Some(id.clone()), expected: Some(credits) },
                        "agent.cards.actionFailed",
                        cx,
                    )
                });
            })
        };

        popup(p)
            .w(px(240.))
            .max_h(px(320.))
            .child(
                div()
                    .id("retry-model-list")
                    .v_flex()
                    .overflow_y_scroll()
                    .child(
                        model_row(
                            "rm-auto",
                            super::widgets::model_icon(store, "", &kind, 20., p),
                            t("agent.composer.auto"),
                            None,
                            false,
                            true,
                            p,
                        )
                        .on_click(pick("auto")),
                    )
                    .children(models.iter().map(|model| {
                        let selected = current.as_deref() == Some(model.id.as_str());
                        let row = model_row(
                            SharedString::from(format!("rm-{}", model.id)),
                            super::widgets::model_icon(store, &model.id, &kind, 20., p),
                            model.name.clone(),
                            None,
                            selected,
                            !selected,
                            p,
                        );

                        if selected { row.into_any_element() } else { row.on_click(pick(&model.id)).into_any_element() }
                    })),
            )
            .into_any_element()
    }
}

/// 积分：12 的 `credit-solid` 与数字，颜色随外层
fn credits(value: i64, color: Rgba) -> Div {
    div()
        .flex_none()
        .h_flex()
        .items_center()
        .gap(px(4.))
        .text_color(color)
        .child(icon("credit-solid", 12, color))
        .child(format_number(value))
}

/// 声音图标：关闭时加一道斜线
fn sound_icon(off: bool, color: Rgba) -> impl IntoElement {
    div()
        .relative()
        .size(px(14.))
        .flex()
        .items_center()
        .justify_center()
        .child(icon("sound", 14, color))
        .when(off, |s| s.child(div().absolute().top_0().left_0().child(icon("slash", 14, color))))
}
