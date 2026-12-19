//! 时间线行：思路、待办、操作记录、事件、问答与各种卡片处理后的结果，连续的行由左侧的竖线衔接

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Message, MessageContent, OperationContent, PlanContent, TodoContent};

use super::{
    ChatPanel, Snap,
    cards::{plan_stage, stage_icon},
    list::Entry,
    results_superseded,
    text::{event_text, format_number, model_lines, operation_text, plan_params, script_preview},
    time::duration_text,
    typed,
    widgets::spinner,
};
use crate::{
    i18n::{t, t_with},
    theme::{Palette, Typography},
    ui::icon,
};

/// 点击行时执行的操作
pub type ClickHandler = Box<dyn Fn(&mut ChatPanel, &mut Context<ChatPanel>)>;

/// 点击标题行：展开收起正文，或执行一个操作
pub enum RowAction {
    None,
    Fold { key: String, default: bool },
    Click(ClickHandler),
}

pub struct RowSpec {
    pub id: String,
    pub icon: AnyElement,
    pub label: AnyElement,
    pub body: Option<AnyElement>,
    pub connect: bool,
    pub action: RowAction,
}

impl ChatPanel {
    /// 时间线行：左侧 24 的图标位，右侧 `caption-strong`、`secondary` 的标题，正文在标题下 8；
    /// 图标下方 1px 的竖线贯穿正文，下一条也是时间线行时延伸到它的图标上方 4；行与行之间有正文时相隔 8，没有时相隔 24
    pub(super) fn timeline_row(&self, spec: RowSpec, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let RowSpec { id, icon: icon_el, label, body, connect, action } = spec;
        let foldable = matches!(action, RowAction::Fold { .. });
        let open = match &action {
            RowAction::Fold { key, default } => self.is_open(key, *default),
            _ => true,
        };
        let shown = body.is_some() && (!foldable || open);
        let line = shown || connect;
        let title_id = SharedString::from(format!("row-title-{id}"));
        let body_id = id.clone();

        let head = div().min_h(px(24.)).min_w_0().py(px(4.)).h_flex().items_start().gap(px(4.)).t_caption_strong().text_color(p.secondary);
        let title: AnyElement = match action {
            RowAction::Fold { key, default } => head
                .id(title_id)
                .self_start()
                .max_w_full()
                .cursor_pointer()
                .child(div().min_w_0().child(label))
                .child(
                    div().flex_none().child(
                        icon("chevron-down", 16, p.secondary)
                            .when(open, |svg| svg.with_transformation(Transformation::rotate(percentage(0.5)))),
                    ),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.toggle_fold(&key, default);
                    cx.notify();
                }))
                .into_any_element(),
            RowAction::Click(run) => head
                .id(title_id)
                .self_start()
                .max_w_full()
                .cursor_pointer()
                .hover(|s| s.text_color(p.primary))
                .child(div().min_w_0().child(label))
                .on_click(cx.listener(move |this, _, _, cx| run(this, cx)))
                .into_any_element(),
            RowAction::None => head.child(div().min_w_0().child(label)).into_any_element(),
        };

        div()
            .relative()
            .h_flex()
            .items_start()
            .gap(px(4.))
            .when(connect, |s| s.pb(px(if shown { 8. } else { 24. })))
            .when(line, |s| {
                s.child(div().absolute().top(px(28.)).left(px(11.)).w(px(1.)).bg(p.border).bottom(px(if connect { 4. } else { 0. })))
            })
            .child(div().size(px(24.)).flex_none().flex().items_center().justify_center().child(icon_el))
            .child(div().flex_1().min_w_0().v_flex().child(title).when_some(body.filter(|_| shown), |col, body| {
                col.child(super::widgets::fade_in(div().pt(px(8.)).child(body), SharedString::from(format!("row-body-{body_id}-{open}"))))
            }))
    }

    fn plain_row(
        &self,
        id: String,
        icon_el: AnyElement,
        label: AnyElement,
        connect: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        self.timeline_row(RowSpec { id, icon: icon_el, label, body: None, connect, action: RowAction::None }, p, cx)
    }

    /// 思路：`brain` 图标，标题位直接是 `tertiary` 的全文
    pub(super) fn thought_row(&self, text: &str, connect: bool, p: Palette) -> impl IntoElement {
        // 思路行没有交互，直接按行布局
        let spec_connect = connect;

        div()
            .relative()
            .h_flex()
            .items_start()
            .gap(px(4.))
            .when(spec_connect, |s| s.pb(px(24.)))
            .when(spec_connect, |s| s.child(div().absolute().top(px(28.)).left(px(11.)).w(px(1.)).bottom(px(4.)).bg(p.border)))
            .child(div().size(px(24.)).flex_none().flex().items_center().justify_center().child(icon("brain", 16, p.secondary)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(24.))
                    .py(px(4.))
                    .t_caption()
                    .font_weight(FontWeight::NORMAL)
                    .text_color(p.tertiary)
                    .child(text.to_owned()),
            )
    }

    /// 待办卡：标题为「待办」与完成数，正文逐项列出；还有没完成的项时展开，全部完成后收起
    pub(super) fn todo_row(&self, message: &Message, active: bool, connect: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match typed(message) {
            MessageContent::Todo(todo) => todo,
            _ => TodoContent::default(),
        };
        let done = content.items.iter().filter(|item| item.status == "completed").count();
        let finished = done == content.items.len();
        let key = format!("todo-{}-{}", message.seq, finished);
        let count = content.items.len();

        let body = div().v_flex().gap(px(6.)).t_body().children(content.items.iter().enumerate().map(|(index, item)| {
            let status = item.status.as_str();
            let mark: AnyElement = match status {
                "completed" => icon("check", 16, p.success).into_any_element(),
                "in_progress" if active => {
                    spinner(SharedString::from(format!("todo-spin-{}-{index}", message.seq)), 14., p.accent).into_any_element()
                }
                "in_progress" => div().size(px(10.)).rounded_full().bg(p.accent).into_any_element(),
                _ => div().size(px(10.)).rounded_full().border_2().border_color(p.border_strong).into_any_element(),
            };
            let color = match status {
                "completed" => p.tertiary,
                "in_progress" => p.primary,
                _ => p.secondary,
            };

            div()
                .h_flex()
                .items_start()
                .gap(px(8.))
                .min_w_0()
                .child(div().w(px(16.)).h(px(20.)).flex_none().flex().items_center().justify_center().child(mark))
                .child(div().min_w_0().text_color(color).when(status == "completed", |s| s.line_through()).child(item.title.clone()))
        }));

        self.timeline_row(
            RowSpec {
                id: key.clone(),
                icon: icon("view-list", 16, p.secondary).into_any_element(),
                label: div()
                    .h_flex()
                    .items_baseline()
                    .gap(px(6.))
                    .child(t("agent.timeline.todos"))
                    .child(div().font_weight(FontWeight::NORMAL).text_color(p.tertiary).child(format!("{done} / {count}")))
                    .into_any_element(),
                body: Some(body.into_any_element()),
                connect,
                action: RowAction::Fold { key, default: !finished },
            },
            p,
            cx,
        )
    }

    /// 连续的思路与操作记录合成的一组：默认收起，标题为步骤数，收起时其后为最后一步的文字；展开后逐条列出
    pub(super) fn steps_row(&self, snap: &Snap, entry: &Entry, connect: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let steps: Vec<&Message> = entry.steps.iter().map(|index| &snap.messages[*index]).collect();
        let last = steps[steps.len() - 1];
        let latest = if last.kind == "thought" {
            last.text().unwrap_or_default().to_owned()
        } else {
            operation_text(last.text().unwrap_or_default())
        };
        let key = format!("steps-{}", entry.key);
        let open = self.is_open(&key, false);
        let count = steps.len();

        let body = div().v_flex().children(steps.iter().enumerate().map(|(index, message)| {
            let next = index + 1 < count;

            if message.kind == "thought" {
                self.thought_row(message.text().unwrap_or_default(), next, p).into_any_element()
            } else {
                self.operation_row(message, next, p, cx).into_any_element()
            }
        }));

        self.timeline_row(
            RowSpec {
                id: key.clone(),
                icon: icon("brain", 16, p.secondary).into_any_element(),
                label: div()
                    .h_flex()
                    .min_w_0()
                    .items_baseline()
                    .gap(px(6.))
                    .child(div().flex_none().child(t_with("agent.timeline.steps", &[("count", count.to_string())])))
                    .when(!open, |s| {
                        s.child(div().min_w_0().truncate().font_weight(FontWeight::NORMAL).text_color(p.tertiary).child(latest))
                    })
                    .into_any_element(),
                body: Some(body.into_any_element()),
                connect,
                action: RowAction::Fold { key, default: false },
            },
            p,
            cx,
        )
    }

    /// Agent 工作中：对话流末尾的一行，图标位为转圈，标题为当前步骤与本轮已用时间
    pub(super) fn working_row(&self, snap: &Snap, connect: bool, p: Palette) -> impl IntoElement {
        let step = snap.session.as_ref().map(|session| session.step.clone()).unwrap_or_default();
        let key = if ["thinking", "writing_script", "reading", "planning"].contains(&step.as_str()) { step } else { "thinking".to_owned() };
        let elapsed = ((super::time::now_millis() - snap.since) / 1000).max(0);

        div()
            .relative()
            .h_flex()
            .items_start()
            .gap(px(4.))
            .when(connect, |s| s.pb(px(24.)))
            .child(div().size(px(24.)).flex_none().flex().items_center().justify_center().child(spinner("working-spin", 16., p.accent)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(24.))
                    .py(px(4.))
                    .h_flex()
                    .items_baseline()
                    .gap(px(6.))
                    .t_caption_strong()
                    .text_color(p.secondary)
                    .child(super::widgets::pulse(
                        div().min_w_0().truncate().child(t(&format!("agent.steps.{key}"))),
                        SharedString::from(format!("working-{key}")),
                    ))
                    .child(div().flex_none().font_weight(FontWeight::NORMAL).text_color(p.disabled).child(duration_text(elapsed))),
            )
    }

    /// 事件：用户在工作台里做的事，标题位为 `tertiary` 的事件文字
    pub(super) fn event_row(&self, text: &str, connect: bool, p: Palette) -> impl IntoElement {
        div()
            .relative()
            .h_flex()
            .items_start()
            .gap(px(4.))
            .when(connect, |s| s.pb(px(24.)).child(div().absolute().top(px(28.)).left(px(11.)).w(px(1.)).bottom(px(4.)).bg(p.border)))
            .child(
                div()
                    .size(px(24.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(6.)).rounded_full().bg(p.border_strong)),
            )
            .child(div().flex_1().min_w_0().min_h(px(24.)).py(px(4.)).t_caption().text_color(p.tertiary).child(event_text(text)))
    }

    /// 目标名称：资产取名称，段落有名称时为 `01 名称`，没有时为 `EP01 · 镜头 03`
    pub(super) fn target_name(&self, asset: Option<&str>, shot: Option<&str>, cx: &App) -> String {
        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return t("agent.chat.missing") };

        if let Some(asset) = asset {
            return board.assets.iter().find(|item| item.key == asset).map_or_else(|| t("agent.chat.missing"), |item| item.name.clone());
        }

        let Some(shot) = board.shots.iter().find(|item| Some(item.key.as_str()) == shot) else { return t("agent.chat.missing") };

        if !shot.name.is_empty() {
            return format!("{:02} {}", shot.number, shot.name);
        }

        let episode = board.episodes.iter().find(|item| item.key == shot.episode).map_or(1, |item| item.number);

        t_with("agent.cards.shotTarget", &[("episode", format!("{episode:02}")), ("number", format!("{:02}", shot.number))])
    }

    /// 操作记录：图标随目标，标题为操作文字；改写剧本的下方为剧本小卡，资产与段落的下方列出涉及的各项，点击定位
    pub(super) fn operation_row(&self, message: &Message, connect: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let content: OperationContent = serde_json::from_value(message.content.clone()).unwrap_or_default();
        let target = content.target.clone();
        let kind = target.as_ref().map_or("script", |target| target.kind.as_str()).to_owned();
        let stage = match kind.as_str() {
            "asset" | "plan" => "assets",
            "shot" => "storyboard",
            _ => "script",
        };
        let label = operation_text(&content.text);
        let boxed = |p: Palette| div().v_flex().overflow_hidden().rounded(px(8.)).bg(p.surface).border_1().border_color(p.alpha2);
        let item_row = |id: String,
                        name: &'static str,
                        title: String,
                        trail: Option<AnyElement>,
                        key_kind: String,
                        key: String,
                        cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(id))
                .h(px(36.))
                .w_full()
                .min_w_0()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .t_caption()
                .text_color(p.secondary)
                .cursor_pointer()
                .hover(|s| s.bg(p.alpha1))
                .child(icon(name, 16, p.secondary))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .children(trail)
                .on_click(cx.listener(move |this, _, _, cx| this.locate(&key_kind, &key, None, cx)))
        };

        if kind == "script" {
            let body = self
                .store
                .read(cx)
                .board
                .as_ref()
                .and_then(|board| board.script.as_ref().map(|script| script.body.clone()))
                .unwrap_or_default();
            let title = script_preview(&body).title;
            let title = if title.is_empty() { t("agent.script.title") } else { title };
            let delta = content.delta.filter(|delta| *delta != 0).map(|delta| {
                div()
                    .flex_none()
                    .text_color(if delta > 0 { p.success } else { p.warning })
                    .child(format!("{} {}", if delta > 0 { "+" } else { "−" }, format_number(delta.abs())))
                    .into_any_element()
            });
            let key = target.map(|target| target.key).unwrap_or_default();
            let id = format!("op-{}", message.seq);

            return self
                .timeline_row(
                    RowSpec {
                        id: id.clone(),
                        icon: icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                        label: label.into_any_element(),
                        body: Some(
                            boxed(p)
                                .child(item_row(format!("{id}-item"), "agent-script", title, delta, "script".into(), key, cx))
                                .into_any_element(),
                        ),
                        connect,
                        action: RowAction::Fold { key: id, default: true },
                    },
                    p,
                    cx,
                )
                .into_any_element();
        }

        if content.targets.is_empty() {
            let action = match target.filter(|target| target.kind != "plan") {
                Some(target) => RowAction::Click(Box::new(move |this, cx| this.locate(&target.kind, &target.key, None, cx))),
                None => RowAction::None,
            };

            return self
                .timeline_row(
                    RowSpec {
                        id: format!("op-{}", message.seq),
                        icon: icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                        label: label.into_any_element(),
                        body: None,
                        connect,
                        action,
                    },
                    p,
                    cx,
                )
                .into_any_element();
        }

        let id = format!("op-{}", message.seq);
        let rows: Vec<AnyElement> = content
            .targets
            .iter()
            .enumerate()
            .map(|(index, item)| {
                let name = if item.kind == "asset" {
                    self.target_name(Some(&item.key), None, cx)
                } else {
                    self.target_name(None, Some(&item.key), cx)
                };
                let item_stage = match item.kind.as_str() {
                    "asset" | "plan" => "assets",
                    "shot" => "storyboard",
                    _ => "script",
                };

                div()
                    .when(index > 0, |s| s.border_t_1().border_color(p.alpha1))
                    .child(item_row(format!("{id}-{index}"), stage_icon(item_stage), name, None, item.kind.clone(), item.key.clone(), cx))
                    .into_any_element()
            })
            .collect();

        self.timeline_row(
            RowSpec {
                id: id.clone(),
                icon: icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                label: label.into_any_element(),
                body: Some(boxed(p).children(rows).into_any_element()),
                connect,
                action: RowAction::Fold { key: id, default: true },
            },
            p,
            cx,
        )
        .into_any_element()
    }

    /// 卡片在对话流里的时间线行：卡片待处理时固定在输入框上方，这里只留一行；处理后为结果
    pub(super) fn card_row(&self, snap: &Snap, message: &Message, connect: bool, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let ask = || icon("ask", 16, p.secondary).into_any_element();
        let done = || icon("check", 16, p.success).into_any_element();
        let id = format!("card-{}", message.seq);
        let text_body = |text: String| div().t_body().text_color(p.tertiary).child(text).into_any_element();

        match typed(message) {
            MessageContent::Question(content) => {
                if content.status == "open" {
                    return self.plain_row(id, ask(), t("agent.timeline.ask").into_any_element(), connect, p, cx).into_any_element();
                }

                let body = div().v_flex().gap(px(20.)).t_body().children(content.questions.iter().map(|question| {
                    let given = content.answers.get(&question.key).map(|values| values.join(", ")).unwrap_or_default();

                    div()
                        .v_flex()
                        .child(div().text_color(p.tertiary).child(question.question.clone()))
                        .child(div().text_color(p.disabled).child(if given.is_empty() { t("agent.cards.skipped") } else { given }))
                }));

                self.timeline_row(
                    RowSpec {
                        id: id.clone(),
                        icon: ask(),
                        label: t("agent.timeline.ask").into_any_element(),
                        body: Some(body.into_any_element()),
                        connect,
                        action: RowAction::Fold { key: id, default: true },
                    },
                    p,
                    cx,
                )
                .into_any_element()
            }
            MessageContent::Confirmation(content) => {
                let target = if content.target == "outline" { "outline" } else { "script" };

                match content.status.as_str() {
                    "confirmed" => self
                        .plain_row(id, done(), t(&format!("agent.timeline.confirmed.{target}")).into_any_element(), connect, p, cx)
                        .into_any_element(),
                    "superseded" => self
                        .plain_row(
                            id,
                            icon(stage_icon("script"), 16, p.secondary).into_any_element(),
                            t("agent.timeline.supersededConfirm").into_any_element(),
                            connect,
                            p,
                            cx,
                        )
                        .into_any_element(),
                    "declined" => self
                        .timeline_row(
                            RowSpec {
                                id,
                                icon: icon(stage_icon("script"), 16, p.secondary).into_any_element(),
                                label: t("agent.timeline.requestedChanges").into_any_element(),
                                body: content.reason.filter(|reason| !reason.is_empty()).map(text_body),
                                connect,
                                action: RowAction::None,
                            },
                            p,
                            cx,
                        )
                        .into_any_element(),
                    _ => self
                        .plain_row(
                            id,
                            icon(stage_icon("script"), 16, p.secondary).into_any_element(),
                            t(&format!("agent.timeline.confirm.{target}")).into_any_element(),
                            connect,
                            p,
                            cx,
                        )
                        .into_any_element(),
                }
            }
            MessageContent::Plan(content) => self.plan_row(&id, &content, connect, p, cx).into_any_element(),
            MessageContent::Results(content) => {
                let plan = snap
                    .messages
                    .iter()
                    .find(|item| item.kind == "plan" && item.content.get("key").and_then(|key| key.as_str()) == Some(content.plan.as_str()))
                    .and_then(|item| match typed(item) {
                        MessageContent::Plan(plan) => Some(*plan),
                        _ => None,
                    });
                let stage = plan.as_ref().map_or_else(
                    || if content.items.iter().any(|item| item.target.shot.is_some()) { "video" } else { "assets" },
                    plan_stage,
                );
                let noun = if stage == "assets" { "assets" } else { "video" };

                if content.status == "confirmed" {
                    self.plain_row(id, done(), t(&format!("agent.timeline.confirmed.{noun}")).into_any_element(), connect, p, cx)
                        .into_any_element()
                } else if content.status == "changes" {
                    self.plain_row(
                        id,
                        icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                        t("agent.timeline.requestedChanges").into_any_element(),
                        connect,
                        p,
                        cx,
                    )
                    .into_any_element()
                } else if results_superseded(message, &snap.messages) {
                    self.plain_row(
                        id,
                        icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                        t("agent.timeline.superseded").into_any_element(),
                        connect,
                        p,
                        cx,
                    )
                    .into_any_element()
                } else {
                    self.plain_row(
                        id,
                        icon(stage_icon(stage), 16, p.secondary).into_any_element(),
                        t(&format!("agent.timeline.confirm.{noun}")).into_any_element(),
                        connect,
                        p,
                        cx,
                    )
                    .into_any_element()
                }
            }
            _ => div().into_any_element(),
        }
    }

    /// 计划卡：待执行为「提问」；执行中为「正在生成」与模型小字；结束后为「生成」与成功、失败、跳过的统计；拒绝后为原因，撤回的为撤回说明
    fn plan_row(&self, id: &str, content: &PlanContent, connect: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ask = || icon("ask", 16, p.secondary).into_any_element();
        let id = id.to_owned();

        match content.status.as_str() {
            "pending" => self.plain_row(id, ask(), t("agent.timeline.ask").into_any_element(), connect, p, cx).into_any_element(),
            "declined" => self
                .timeline_row(
                    RowSpec {
                        id,
                        icon: ask(),
                        label: t(if content.withdrawn { "agent.timeline.withdrewPlan" } else { "agent.timeline.declinedPlan" })
                            .into_any_element(),
                        body: content
                            .reason
                            .clone()
                            .filter(|reason| !reason.is_empty())
                            .map(|reason| div().t_body().text_color(p.tertiary).child(reason).into_any_element()),
                        connect,
                        action: RowAction::None,
                    },
                    p,
                    cx,
                )
                .into_any_element(),
            "running" => {
                let body =
                    div().v_flex().gap(px(4.)).child(div().t_body().text_color(p.tertiary).child(t("agent.cards.startedFinish"))).children(
                        model_lines(&content.items).into_iter().map(|item| {
                            div()
                                .h_flex()
                                .items_center()
                                .gap(px(4.))
                                .t_caption()
                                .text_color(p.disabled)
                                .child(super::widgets::model_icon(self.store.read(cx), &item.model, &item.kind, 16., p))
                                .child(div().min_w_0().truncate().child(format!("{} · {}", item.model_name, plan_params(item, true))))
                        }),
                    );

                self.timeline_row(
                    RowSpec {
                        id,
                        icon: ask(),
                        label: t("agent.timeline.generating").into_any_element(),
                        body: Some(body.into_any_element()),
                        connect,
                        action: RowAction::None,
                    },
                    p,
                    cx,
                )
                .into_any_element()
            }
            _ => {
                let counted = |status: &str| content.items.iter().filter(|item| item.status == status).count() as i64;
                let (succeeded, failed, skipped) = match &content.summary {
                    Some(summary) => (summary.succeeded, summary.failed, summary.skipped),
                    None => (
                        counted("succeeded"),
                        counted("failed"),
                        counted("skipped") + content.items.iter().filter(|item| item.status == "cancelled").count() as i64,
                    ),
                };
                let body = div()
                    .v_flex()
                    .gap(px(4.))
                    .child(div().t_body().text_color(p.tertiary).child(t_with(
                        "agent.cards.summaryCounts",
                        &[("succeeded", succeeded.to_string()), ("failed", failed.to_string()), ("skipped", skipped.to_string())],
                    )))
                    .children(content.summary.as_ref().map(|summary| {
                        div().t_caption().text_color(p.disabled).child(t_with(
                            "agent.cards.summaryCredits",
                            &[
                                ("planned", format_number(summary.planned)),
                                ("charged", format_number(summary.charged)),
                                ("refunded", format_number(summary.refunded)),
                                ("balance", format_number(summary.balance)),
                            ],
                        ))
                    }));

                self.timeline_row(
                    RowSpec {
                        id,
                        icon: ask(),
                        label: t("agent.timeline.generated").into_any_element(),
                        body: Some(body.into_any_element()),
                        connect,
                        action: RowAction::None,
                    },
                    p,
                    cx,
                )
                .into_any_element()
            }
        }
    }
}
