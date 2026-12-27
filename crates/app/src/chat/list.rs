//! 对话流：按序号排列的用户消息、Agent 文字与时间线行，滚动跟随、回到底部、吸顶的用户消息、复制、编辑、回退与重试

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Message, TextContent};

use super::{
    ChatPanel, Confirm, Editing, Snap,
    text::event_covered,
    visuals::{self, Visual},
    widgets::{Tip, alpha, copy_text, thumb},
};
use crate::{
    i18n::{t, t_with},
    theme::{Palette, Typography},
    ui::icon,
};

/// 列表距底部这个距离以内视为在底部，新消息到来时自动跟随
const FOLLOW_SLOP: f32 = 32.;

/// 吸顶的用户消息与顶行的间距，下一条用户消息进入这个范围时不再吸顶
const PIN_GAP: f32 = 48.;

/// 消息正文的上限：6 万个字符（按 Unicode 码点计），与服务端一致
const MAX_TEXT: usize = 60_000;

struct MessageReference {
    key: String,
    visual: Visual,
    image: Option<std::sync::Arc<Image>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    User,
    Text,
    Timeline,
}

/// 对话流里的一条：用户消息、Agent 的文字或时间线行（思路、操作记录、事件与卡片）；`steps` 为合成一组的连续步骤，键沿用第一步的键；`working` 为 Agent 工作中的一行
pub struct Entry {
    pub key: String,
    pub kind: Kind,
    pub index: Option<usize>,
    pub steps: Vec<usize>,
    pub working: bool,
}

fn is_event(message: &Message) -> bool {
    message.role == "event" || message.kind == "event"
}

fn is_step(message: &Message) -> bool {
    message.kind == "thought" || message.kind == "operation"
}

fn text_of(message: &Message) -> String {
    message.content.get("text").and_then(|text| text.as_str()).unwrap_or_default().to_owned()
}

fn flag(message: &Message, name: &str) -> bool {
    message.content.get(name).and_then(|value| value.as_bool()).unwrap_or(false)
}

fn message_key(snap: &Snap, message: &Message) -> String {
    if let Some(key) = snap.aliases.get(&message.seq) {
        return key.clone();
    }

    match message.content.get("entry").and_then(|entry| entry.as_str()) {
        Some(entry) => entry.to_owned(),
        None => message.seq.to_string(),
    }
}

/// 对话流的各条：画布上的编辑事件与已由卡片的时间线行表示的事件不显示；连续的步骤合成一组；Agent 工作时末尾加一行当前步骤
pub fn entries_of(snap: &Snap) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();

    for (index, message) in snap.messages.iter().enumerate() {
        if is_event(message) && (flag(message, "edit") || event_covered(&text_of(message))) {
            continue;
        }

        if is_step(message)
            && let Some(previous) = entries.last_mut()
        {
            if !previous.steps.is_empty() {
                previous.steps.push(index);
                continue;
            }

            if let Some(first) = previous.index.filter(|first| is_step(&snap.messages[*first])) {
                let key = previous.key.clone();
                *previous = Entry { key, kind: Kind::Timeline, index: None, steps: vec![first, index], working: false };
                continue;
            }
        }

        let kind = if message.role == "user" {
            Kind::User
        } else if message.kind == "text" && !is_event(message) {
            Kind::Text
        } else {
            Kind::Timeline
        };

        entries.push(Entry { key: message_key(snap, message), kind, index: Some(index), steps: Vec::new(), working: false });
    }

    if snap.session.as_ref().is_some_and(|session| session.status == "running") {
        entries.push(Entry { key: "working".into(), kind: Kind::Timeline, index: None, steps: Vec::new(), working: true });
    }

    entries
}

/// 与上一条的间距：用户消息之后为 8，其后是时间线行时为 24；Agent 的文字之后紧接下一条，其后是用户消息时为 8；
/// 连续的时间线行由行自己的留白与竖线衔接，时间线行之后是 Agent 的文字时为 20，其余为 36
fn gap(previous: &Entry, entry: &Entry) -> f32 {
    match previous.kind {
        Kind::User => {
            if entry.kind == Kind::Timeline {
                24.
            } else {
                8.
            }
        }
        Kind::Text => {
            if entry.kind == Kind::User {
                8.
            } else {
                0.
            }
        }
        Kind::Timeline => match entry.kind {
            Kind::Timeline => 0.,
            Kind::Text => 20.,
            Kind::User => 36.,
        },
    }
}

impl ChatPanel {
    pub(super) fn render_list(&mut self, snap: &Snap, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let _ = window;
        let entries = entries_of(snap);

        // 打开对话或首次读到消息时已有的各条不算新到的；之后新到的 Agent 文字显现一次
        match self.known.as_mut() {
            Some((session, keys)) if Some(session.as_str()) == snap.session.as_ref().map(|item| item.key.as_str()) => {
                for entry in &entries {
                    if keys.insert(entry.key.clone()) && entry.kind == Kind::Text {
                        self.fresh.insert(entry.key.clone());
                    }
                }
            }
            _ => {
                self.known = snap.session.as_ref().map(|item| (item.key.clone(), entries.iter().map(|entry| entry.key.clone()).collect()));
                self.fresh.clear();
            }
        }
        let running = snap.session.as_ref().is_some_and(|session| session.status == "running");
        let idle = !running && !snap.busy;
        let session = snap.session.clone();

        // 新的一页插到前面后，保持原来正在阅读的第一条连续消息可见
        let viewport = self.scroll.bounds();
        let offset = self.scroll.offset();
        let max = self.scroll.max_offset();
        let at_bottom = max.y.as_f32() + offset.y.as_f32() <= FOLLOW_SLOP;
        let at_top = offset.y.as_f32() >= -2.0;

        if self.following {
            self.scroll.scroll_to_bottom();
            self.behind = false;
        } else {
            self.behind = !at_bottom;
        }
        let before = snap.before;
        if !snap.loading_older
            && let Some(anchor) = self.older_anchor.take()
            && before < anchor
            && at_top
            && !self.following
            && let Some(index) = entries
                .iter()
                .position(|entry| entry.index.or_else(|| entry.steps.last().copied()).is_some_and(|i| snap.messages[i].seq >= anchor))
        {
            self.scroll.scroll_to_top_of_item(index);
        }

        // 吸顶的用户消息：完全翻过顶部的最后一条，下一条进入顶部 `PIN_GAP` 以内时不吸顶
        let mut pinned: Option<String> = None;
        for (index, entry) in entries.iter().enumerate() {
            if entry.kind != Kind::User {
                continue;
            }

            let Some(bounds) = self.scroll.bounds_for_item(index) else { continue };

            if bounds.bottom() <= viewport.top() {
                pinned = Some(entry.key.clone());
                continue;
            }

            if bounds.top() < viewport.top() + px(PIN_GAP) {
                pinned = None;
            }

            break;
        }
        self.pinned = pinned.clone().filter(|key| {
            entries.iter().any(|entry| &entry.key == key && entry.index.is_some_and(|index| !text_of(&snap.messages[index]).is_empty()))
        });

        // 可以重试的一轮：最后一条有快照的用户消息，其后有 Agent 的文字时在最后一条文字下方显示重试
        let last_user = snap.messages.iter().rev().find(|message| message.role == "user" && message.kind == "text");
        let retry_seq = last_user
            .filter(|message| {
                idle && message.content.get("checkpoint").and_then(|value| value.as_str()).is_some_and(|value| !value.is_empty())
            })
            .map(|message| message.seq);
        let last_text = entries.iter().rposition(|entry| entry.kind == Kind::Text);

        let mut wanted: Vec<String> = Vec::new();
        let rows: Vec<AnyElement> = entries
            .iter()
            .enumerate()
            .map(|(position, entry)| {
                let connect = entry.kind == Kind::Timeline && entries.get(position + 1).is_some_and(|next| next.kind == Kind::Timeline);
                let message = entry.index.map(|index| &snap.messages[index]);
                let editing = message.is_some_and(|message| self.editing.as_ref().is_some_and(|editing| editing.seq == message.seq));

                let body: AnyElement = if entry.working {
                    self.working_row(snap, connect, p).into_any_element()
                } else if !entry.steps.is_empty() {
                    self.steps_row(snap, entry, connect, p, cx).into_any_element()
                } else if editing {
                    self.edit_bubble(p, snap.busy, cx).into_any_element()
                } else if let Some(message) = message {
                    self.message_row(snap, entry, message, connect, running, &mut wanted, p, cx)
                } else {
                    div().into_any_element()
                };

                let actions = message
                    .filter(|message| message.kind == "text" && !editing && matches!(entry.kind, Kind::User | Kind::Text))
                    .map(|message| {
                        let content: TextContent = serde_json::from_value(message.content.clone()).unwrap_or_default();
                        let has_checkpoint = content.checkpoint.as_deref().is_some_and(|value| !value.is_empty());
                        let seq = message.seq;
                        let user = entry.kind == Kind::User;
                        let show_retry = Some(position) == last_text && retry_seq.is_some_and(|retry| seq > retry);

                        self.message_actions(
                            &entry.key,
                            content.text.clone(),
                            seq,
                            user,
                            idle && has_checkpoint,
                            show_retry.then(|| retry_seq.unwrap_or(0)),
                            p,
                            cx,
                        )
                    });
                let read_next = message
                    .filter(|message| message.role == "user" && snap.read_next.contains(&message.seq))
                    .map(|_| div().mt(px(4.)).self_end().t_caption().text_color(p.tertiary).child(t("agent.chat.readNext")));

                div()
                    .id(SharedString::from(format!("entry-{}", entry.key)))
                    .group("message")
                    .v_flex()
                    .flex_none()
                    .when(position == 0, |s| s.mt_auto())
                    .when(position > 0, |s| s.mt(px(gap(&entries[position - 1], entry))))
                    .child(body)
                    .children(actions)
                    .children(read_next)
                    .into_any_element()
            })
            .collect();

        self.store.update(cx, |store, cx| {
            for path in wanted {
                store.ensure_image(&path, cx);
            }
        });

        let pinned_message = self
            .pinned
            .as_ref()
            .and_then(|key| entries.iter().find(|entry| &entry.key == key))
            .and_then(|entry| entry.index)
            .map(|index| text_of(&snap.messages[index]));
        let _ = session;

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .child(
                div()
                    .id("messages")
                    .track_scroll(&self.scroll)
                    .size_full()
                    .v_flex()
                    .overflow_y_scroll()
                    .px(px(24.))
                    .pt(px(8.))
                    .pb(px(16.))
                    .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                        // 向上滚离开底部后不再跟随，滚回底部后恢复
                        let delta = event.delta.pixel_delta(px(20.)).y.as_f32();

                        if delta > 0. {
                            this.following = false;
                            if before > 0 && this.older_anchor.is_none() && this.scroll.offset().y.as_f32() + delta >= -2. {
                                this.older_anchor = Some(before);
                                this.store.update(cx, |store, cx| store.load_older(cx));
                            }
                        } else {
                            let at_bottom = this.scroll.max_offset().y.as_f32() + this.scroll.offset().y.as_f32() <= FOLLOW_SLOP + (-delta);

                            this.following = at_bottom;
                        }
                        this.store.update(cx, |store, _| store.follow = this.following);
                        cx.notify();
                    }))
                    .when(snap.loading_older, |s| {
                        s.child(div().h(px(24.)).flex_none().flex().justify_center().child(super::widgets::spinner(
                            "older-spin",
                            14.,
                            p.accent,
                        )))
                    })
                    .children(rows),
            )
            .when_some(pinned_message, |panel, text| panel.child(self.pinned_bubble(&text, p, cx)))
            .child(self.jump_button(p, cx))
    }

    fn pinned_bubble(&self, text: &str, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div().absolute().top(px(8.)).left(px(24.)).right(px(24.)).flex().justify_end().pl(px(24.)).child(
            div()
                .id("pinned")
                .max_w_full()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(18.))
                .bg(p.background)
                .shadow(p.popover())
                .t_body()
                .text_color(p.primary)
                .cursor_pointer()
                .line_clamp(2)
                .child(text.to_owned())
                .on_click(cx.listener(|this, _, _, cx| {
                    this.following = false;
                    this.store.update(cx, |store, _| store.follow = false);
                    cx.notify();
                })),
        )
    }

    fn jump_button(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div().absolute().bottom(px(8.)).left_0().right_0().flex().justify_center().when(!self.behind, |s| s.invisible()).child(
            div()
                .id("jump")
                .h(px(32.))
                .flex()
                .items_center()
                .gap(px(4.))
                .pl(px(8.))
                .pr(px(12.))
                .rounded_full()
                .bg(p.surface)
                .shadow(p.popover())
                .t_caption()
                .text_color(p.primary)
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .child(div().child(icon("arrow-up", 16, p.primary).with_transformation(Transformation::rotate(percentage(0.5)))))
                .child(t("agent.chat.jumpToLatest"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.following = true;
                    this.store.update(cx, |store, _| store.follow = true);
                    this.behind = false;
                    cx.notify();
                })),
        )
    }

    /// 一条消息的正文：时间线行、用户气泡或 Agent 的 Markdown 文字
    #[allow(clippy::too_many_arguments)]
    fn message_row(
        &self,
        snap: &Snap,
        entry: &super::list::Entry,
        message: &Message,
        connect: bool,
        running: bool,
        wanted: &mut Vec<String>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if matches!(message.kind.as_str(), "question" | "confirmation" | "plan" | "results") {
            return self.card_row(snap, message, connect, p, cx).into_any_element();
        }

        if message.kind == "thought" {
            return self.thought_row(&text_of(message), connect, p).into_any_element();
        }

        if message.kind == "todo" {
            let latest = snap.messages.iter().rev().find(|item| item.kind == "todo").map(|item| item.seq);
            let active = running && latest == Some(message.seq);

            return self.todo_row(message, active, connect, p, cx).into_any_element();
        }

        if message.kind == "operation" {
            return self.operation_row(message, connect, p, cx).into_any_element();
        }

        if is_event(message) {
            return self.event_row(&text_of(message), connect, p).into_any_element();
        }

        if message.role == "user" {
            let content: TextContent = serde_json::from_value(message.content.clone()).unwrap_or_default();

            return self.user_bubble(snap, &entry.key, &content, wanted, p, cx);
        }

        let text = text_of(message);
        let body = div()
            .min_w_0()
            .t_body()
            .text_color(p.primary)
            .child(TextView::markdown(SharedString::from(format!("md-{}", entry.key)), text.clone()));

        if self.fresh.contains(&entry.key) {
            let lines = text.split('\n').map(|line| (line.chars().count() / 40 + 1) as u64).sum::<u64>();

            return body
                .with_animation(
                    SharedString::from(format!("reveal-{}", entry.key)),
                    Animation::new(std::time::Duration::from_millis((lines * 90).clamp(500, 1500))),
                    |element, delta| element.opacity(delta),
                )
                .into_any_element();
        }

        body.into_any_element()
    }

    /// 用户消息：`background` 底、圆角 18、内边距 12 x 8 的气泡，右对齐，左侧至少留 24；附件缩略图在文字之上，
    /// 要求修改的结果卡、技能与文字里找不到的引用为文字之下的胶囊
    fn user_bubble(
        &self,
        snap: &Snap,
        key: &str,
        content: &TextContent,
        wanted: &mut Vec<String>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let store = self.store.read(cx);
        let (inline, loose): (Vec<_>, Vec<_>) = content
            .mentions
            .iter()
            .map(|mention| {
                let key = visuals::mention_key(mention);
                let visual = visuals::visual(store, &key);
                if let Some(path) = &visual.image {
                    wanted.push(path.clone());
                }
                let image = visual.image.as_deref().and_then(|path| store.image(path));
                MessageReference { key, visual, image }
            })
            .partition(|item| !item.visual.name.is_empty() && content.text.contains(&format!("@{}", item.visual.name)));

        let files: Vec<(Option<std::sync::Arc<Image>>, &'static str)> = content
            .files
            .iter()
            .map(|name| {
                if let Some(Some(image)) = store.chat.previews.get(name) {
                    return (Some(image.clone()), "type-image");
                }

                let visual = visuals::visual(store, &format!("file:{name}"));
                if let Some(path) = &visual.image {
                    wanted.push(path.clone());
                }

                (visual.image.as_deref().and_then(|path| store.image(path)), visual.icon)
            })
            .collect();

        let results = content.results.as_ref().map(|results| self.results_title(snap, results, cx));
        let skill = content.skill.as_ref().map(|skill| if skill.name.is_empty() { skill.key.clone() } else { skill.name.clone() });
        let scoped = content.scope.as_deref() == Some("mentions");

        let pill = |label: String, name: &'static str, image: Option<std::sync::Arc<Image>>| {
            div()
                .h(px(24.))
                .max_w_full()
                .h_flex()
                .items_center()
                .gap(px(4.))
                .rounded_full()
                .bg(alpha(p.accent, 0.08))
                .pr(px(8.))
                .pl(px(if image.is_some() || name == "type-image" { 4. } else { 6. }))
                .t_caption()
                .text_color(p.accent)
                .child(match image {
                    Some(image) => {
                        img(ImageSource::Image(image)).size(px(16.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
                    }
                    None => icon(name, 16, p.accent).into_any_element(),
                })
                .child(div().min_w_0().truncate().child(label))
        };

        div()
            .ml(px(24.))
            .self_end()
            .max_w_full()
            .v_flex()
            .gap(px(8.))
            .rounded(px(18.))
            .bg(p.background)
            .px(px(12.))
            .py(px(8.))
            .t_body()
            .text_color(p.primary)
            .when(!files.is_empty(), |bubble| {
                bubble.child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .children(files.into_iter().map(|(image, fallback)| thumb(image, px(64.), px(64.), 8., fallback, p))),
                )
            })
            .when(!content.text.is_empty(), |bubble| bubble.child(self.inline_text(key, &content.text, &inline, p, cx)))
            .when(!loose.is_empty() || skill.is_some() || results.is_some() || scoped, |bubble| {
                bubble.child(
                    div()
                        .h_flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .children(results.map(|(label, name)| pill(label, name, None)))
                        .children(skill.map(|name| pill(name, "skill", None)))
                        .children(loose.into_iter().enumerate().map(|(index, item)| {
                            let chip = pill(format!("@{}", item.visual.name), item.visual.icon, item.image);
                            self.reference_link(format!("pill-{key}-{index}"), &item.key, chip, p, cx)
                        }))
                        .when(scoped, |row| row.child(pill(t("agentSelection.scope"), "lock", None))),
                )
            })
            .into_any_element()
    }

    /// 用户消息的文字：文字里的 @ 名称换成引用的胶囊（16 缩略图加 `accent` 8% 底的名称），其余文字按字或词换行排列
    fn inline_text(&self, key: &str, text: &str, mentions: &[MessageReference], p: Palette, cx: &Context<Self>) -> impl IntoElement {
        let mut pieces: Vec<AnyElement> = Vec::new();
        let mut rest = text;

        let push_text = |pieces: &mut Vec<AnyElement>, chunk: &str| {
            for unit in super::text::wrap_units(chunk) {
                if unit == "\n" {
                    pieces.push(div().w_full().h(px(0.)).into_any_element());
                } else {
                    pieces.push(div().flex_none().whitespace_nowrap().child(unit).into_any_element());
                }
            }
        };

        while !rest.is_empty() {
            let next = mentions
                .iter()
                .filter_map(|item| rest.find(&format!("@{}", item.visual.name)).map(|at| (at, item)))
                .min_by_key(|(at, item)| (*at, std::cmp::Reverse(item.visual.name.len())));
            let Some((at, item)) = next else {
                push_text(&mut pieces, rest);
                break;
            };

            push_text(&mut pieces, &rest[..at]);
            let name = &item.visual.name;
            let chip = div()
                .flex_none()
                .max_w(px(240.))
                .h_flex()
                .items_center()
                .gap(px(2.))
                .mx(px(2.))
                .child(match &item.image {
                    Some(image) => {
                        img(ImageSource::Image(image.clone())).size(px(16.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
                    }
                    None => div()
                        .size(px(16.))
                        .flex_none()
                        .rounded(px(4.))
                        .bg(p.surface)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(item.visual.icon, 12, p.secondary))
                        .into_any_element(),
                })
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .rounded(px(4.))
                        .px(px(2.))
                        .bg(alpha(p.accent, 0.08))
                        .text_color(p.accent)
                        .child(name.clone()),
                );
            pieces.push(self.reference_link(format!("inline-{key}-{}", pieces.len()), &item.key, chip, p, cx));
            rest = &rest[at + 1 + name.len()..];
        }

        div().min_w_0().flex().flex_wrap().items_center().children(pieces)
    }

    fn reference_link(&self, id: String, key: &str, chip: Div, p: Palette, cx: &Context<Self>) -> AnyElement {
        let Some((kind @ ("asset" | "shot"), target)) = key.split_once(':') else { return chip.into_any_element() };
        let project = self.store.read(cx).project.clone();
        let kind = kind.to_owned();
        let target = target.to_owned();
        chip.id(SharedString::from(id))
            .cursor_pointer()
            .hover(|el| el.bg(alpha(p.accent, 0.16)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let store = this.store.read(cx);
                if store.project != project || !store.agent_available() {
                    return;
                }
                let Some(board) = &store.board else { return };
                let exists = if kind == "asset" {
                    board.assets.iter().any(|asset| asset.key == target)
                } else {
                    board.shots.iter().any(|shot| shot.key == target)
                };
                if exists {
                    this.locate(&kind, &target, None, cx);
                } else {
                    this.store.update(cx, |store, cx| store.chat_toast(t("agent.chat.missing"), false, cx));
                }
            }))
            .into_any_element()
    }

    /// 消息下方的操作按钮：24 的圆形，悬停这条消息时淡入；用户消息的在右侧，Agent 文字的在左侧
    #[allow(clippy::too_many_arguments)]
    fn message_actions(
        &self,
        key: &str,
        text: String,
        seq: i64,
        user: bool,
        can_edit: bool,
        retry: Option<i64>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let copied = self.copied.as_ref().is_some_and(|(copied, _)| copied == key);
        let button = |id: String, name: &'static str, color: Rgba, label: String| {
            div()
                .id(SharedString::from(id))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .child(icon(name, 16, color))
                .tip(label)
        };
        let owned = text.clone();
        let copy_key = key.to_owned();

        div()
            .mt(px(4.))
            .h_flex()
            .when(user, |s| s.self_end())
            .when(!user, |s| s.self_start().ml(px(-4.)))
            .when(!copied, |s| s.invisible().group_hover("message", |s| s.visible()))
            .when(!owned.is_empty(), |row| {
                row.child(
                    button(
                        format!("copy-{key}"),
                        if copied { "check" } else { "copy" },
                        if copied { p.success } else { p.tertiary },
                        t(if copied { "agent.chat.copied" } else { "agent.chat.copy" }),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        copy_text(&owned, cx);
                        this.copied = Some((copy_key.clone(), std::time::Instant::now()));
                        cx.notify();
                    })),
                )
            })
            .when(user && can_edit, |row| {
                let original = text.clone();

                row.child(
                    button(format!("edit-{key}"), "edit", p.tertiary, t("agent.chat.edit"))
                        .on_click(cx.listener(move |this, _, window, cx| this.start_edit(seq, &original, window, cx))),
                )
                .child(button(format!("rewind-{key}"), "history", p.tertiary, t("agent.chat.rewind")).on_click(
                    cx.listener(move |this, _, _, cx| {
                        let Some(target) = this.store.read(cx).history_target(seq) else {
                            this.store.update(cx, |store, cx| store.history_changed(cx));
                            return;
                        };
                        this.confirm = Some(Confirm::Rewind(Box::new(target)));
                        cx.notify();
                    }),
                ))
            })
            .when_some(retry, |row, retry_seq| {
                row.child(button(format!("retry-{key}"), "retry", p.tertiary, t("agent.chat.retry")).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| {
                            let Some(target) = store.history_target(retry_seq) else {
                                store.history_changed(cx);
                                return;
                            };
                            store.retry_message(target, cx);
                        })
                    },
                )))
            })
    }

    fn start_edit(&mut self, seq: i64, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.store.read(cx).history_target(seq) else {
            self.store.update(cx, |store, cx| store.history_changed(cx));
            return;
        };
        let value = text.to_owned();
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 10));

        editor.update(cx, |editor, cx| {
            editor.set_value(value, window, cx);
            editor.focus(window, cx);
        });

        // ⌘↩ 发送，Esc 取消
        cx.subscribe_in(&editor, window, |this, _, event: &gpui_kit::component::input::InputEvent, _, cx| {
            if let gpui_kit::component::input::InputEvent::PressEnter { secondary: true, .. } = event {
                this.send_edit(cx);
            }
        })
        .detach();

        self.editing = Some(Editing { seq, editor, original: text.to_owned(), target, review: false });
        cx.notify();
    }

    fn send_edit(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_ref() else { return };
        let value = editing.editor.read(cx).value().trim().to_owned();
        let original = self.store.read(cx).messages.iter().find(|message| message.seq == editing.seq).map(text_of).unwrap_or_default();

        if value.is_empty() || value == original.trim() || original != editing.original || self.store.read(cx).chat.busy {
            return;
        }

        if value.chars().count() > MAX_TEXT {
            self.store
                .update(cx, |store, cx| store.chat_toast(t_with("agent.chat.editTooLong", &[("count", MAX_TEXT.to_string())]), false, cx));
            return;
        }

        let target = editing.target.clone();
        let editor = editing.editor.entity_id();
        let panel = cx.weak_entity();
        self.store.update(cx, |store, cx| {
            store.edit_message(
                target,
                value,
                move |cx, submitted| {
                    panel.upgrade().is_some_and(|panel| {
                        panel.read(cx).editing.as_ref().is_some_and(|current| {
                            current.editor.entity_id() == editor && current.editor.read(cx).value().trim() == submitted
                        })
                    })
                },
                cx,
            )
        });
    }

    /// 就地编辑用户消息：`background` 底、圆角 18 的气泡占满一行，其下为说明与取消、发送按钮
    fn edit_bubble(&self, p: Palette, busy: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(editing) = self.editing.as_ref() else { return div().into_any_element() };
        let value = editing.editor.read(cx).value().trim().to_owned();
        let original = self.store.read(cx).messages.iter().find(|message| message.seq == editing.seq).map(text_of).unwrap_or_default();
        let ready = !value.is_empty() && value != original.trim() && !busy;

        div()
            .ml(px(24.))
            .v_flex()
            .gap(px(8.))
            .rounded(px(18.))
            .bg(p.background)
            .px(px(12.))
            .py(px(8.))
            .child(
                div()
                    .max_h(px(200.))
                    .mx(px(-8.))
                    .t_body()
                    .text_color(p.primary)
                    .child(Textarea::new(&editing.editor).appearance(false).bordered(false).small()),
            )
            .when(editing.review, |bubble| bubble.child(div().t_caption().text_color(p.warning).child(t("agentDrafts.review"))))
            .child(div().t_caption().text_color(p.tertiary).child(t("agent.chat.editHint")))
            .child(
                div()
                    .h_flex()
                    .justify_end()
                    .gap(px(4.))
                    .child(
                        div()
                            .id("edit-cancel")
                            .h(px(32.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .t_caption_strong()
                            .text_color(p.secondary)
                            .cursor_pointer()
                            .hover(|s| s.bg(p.surface_hover).text_color(p.primary))
                            .child(t("common.cancel"))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.editing = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        div()
                            .id("edit-send")
                            .h(px(32.))
                            .px(px(12.))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(p.primary)
                            .t_caption_strong()
                            .text_color(p.inverse)
                            .when(!ready, |s| s.opacity(0.4))
                            .when(ready, |s| s.cursor_pointer())
                            .child(t("agent.composer.send"))
                            .on_click(cx.listener(|this, _, _, cx| this.send_edit(cx))),
                    ),
            )
            .into_any_element()
    }
}
