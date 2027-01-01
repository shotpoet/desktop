//! 同一会话的连续思路、回合用时与待办进度

use crate::ui::wash::Wash as _;
use std::collections::BTreeSet;

use crate::chat::time::{duration_text, now_millis, parse_millis};

use super::*;

#[derive(Default)]
pub(in crate::canvas::assistant) struct Log {
    expanded: BTreeSet<i64>,
    // 与默认的展开状态相反的待办，全部完成后重新按默认收起
    todos: BTreeSet<(i64, bool)>,
    copied: Option<(i64, Task<()>)>,
    since: Option<i64>,
    pub(super) active_todo: Option<i64>,
}

pub(in crate::canvas::assistant) fn rows<'a>(history: &'a [&'a Message]) -> impl Iterator<Item = &'a [&'a Message]> {
    let step = |message: &Message| message.kind == "thought";
    history.chunk_by(move |a, b| step(a) && step(b))
}

pub(super) fn spinner(id: impl Into<ElementId>, color: Rgba) -> impl IntoElement {
    svg().path("icons/progress-ring.svg").size(px(14.)).flex_none().text_color(color).with_animation(
        id,
        Animation::new(Duration::from_millis(900)).repeat(),
        |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
    )
}

impl Assistant {
    pub(in crate::canvas::assistant) fn history(&self) -> Vec<&Message> {
        self.messages.iter().filter(|m| m.seq >= self.before && in_log(m)).collect()
    }

    pub(in crate::canvas::assistant) fn anchor_history(&mut self, before: i64) {
        if self.before >= before || self.scroll.offset().y < px(-2.) {
            return;
        }
        // 页首的思路可能和上一页合成一行
        let anchor = rows(&self.history()).position(|row| row.last().is_some_and(|m| m.seq >= before));
        if let Some(index) = anchor {
            self.reading = true;
            self.scroll.scroll_to_top_of_item(index + usize::from(self.before > 0));
        }
    }

    pub(in crate::canvas::assistant) fn sync_log(&mut self) {
        self.log.active_todo = self
            .session()
            .filter(|s| s.status == "running")
            .and_then(|_| self.messages.iter().rev().find(|m| m.kind == "todo").map(|m| m.seq));
        if !self.busy() {
            self.log.since = None;
        } else if self.log.since.is_none() && !self.messages.is_empty() {
            let now = now_millis();
            let sent =
                self.messages.iter().rev().find(|m| matches!(m.role.as_str(), "user" | "event")).and_then(|m| parse_millis(&m.created_at));
            self.log.since = Some(sent.unwrap_or(now).clamp(now - 300_000, now));
        }
    }

    pub(in crate::canvas::assistant) fn working_row(&self, session: &Session, p: Palette) -> Div {
        let elapsed = self.log.since.map_or(0, |start| (now_millis() - start).max(0) / 1000);
        div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .py(px(10.))
            .t_caption()
            .text_color(p.secondary)
            .child(spinner("canvas-chat-working", p.accent))
            .child(div().min_w_0().truncate().child(step(session)))
            .child(div().flex_none().text_color(p.tertiary).child(duration_text(elapsed)))
    }

    pub(super) fn unfinished(&self, seq: i64, end: &str, p: Palette) -> Option<Div> {
        if !matches!(end, "steps" | "duration" | "repeating") {
            return None;
        }
        let todo = self
            .messages
            .iter()
            .rev()
            .filter(|m| m.seq < seq)
            .take_while(|m| m.role != "user" && m.seq >= self.before)
            .find(|m| m.kind == "todo")?;
        let items =
            array(&todo.content["items"]).iter().filter(|item| item["status"] != "completed").filter_map(|item| item["title"].as_str());
        let mut items = items.peekable();
        items.peek()?;
        let heading = div().t_caption().text_color(p.tertiary).child(t("agent.end.unfinished"));
        Some(div().v_flex().gap(px(4.)).text_color(p.secondary).child(heading).children(items.map(|title| {
            div()
                .h_flex()
                .items_center()
                .gap(px(6.))
                .child(icon("checkbox", 14, p.secondary))
                .child(div().flex_1().min_w_0().child(title.to_owned()))
        })))
    }
}

impl Canvas {
    /// 消息下方的复制按钮：悬停这条消息时显示，复制后变为对勾 1.5 秒
    pub(super) fn copy_action(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let text = m.text().filter(|text| !text.is_empty())?.to_owned();
        let seq = m.seq;
        let copied = self.assistant.log.copied.as_ref().is_some_and(|(id, _)| *id == seq);
        let button = div()
            .id(("canvas-chat-copy", seq as usize))
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .wash(p.surface_hover)
            .child(icon(if copied { "check" } else { "copy" }, 16, if copied { p.success } else { p.tertiary }))
            .tooltip(tooltip::text(t(if copied { "agent.chat.copied" } else { "agent.chat.copy" })))
            .on_click(cx.listener(move |this, _, _, cx| {
                crate::chat::copy_text(&text, cx);
                let reset = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(Duration::from_millis(1500)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.assistant.log.copied = None;
                        cx.notify();
                    });
                });
                this.assistant.log.copied = Some((seq, reset));
                cx.notify();
            }));
        Some(div().h_flex().when(!copied, |d| d.invisible().group_hover("canvas-message", |d| d.visible())).child(button))
    }

    pub(super) fn todo_row(&self, m: &Message, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let items = array(&m.content["items"]);
        let completed = items.iter().filter(|v| v["status"] == "completed").count();
        let key = (m.seq, completed == items.len());
        let open = self.assistant.log.todos.contains(&key) == key.1;
        let header = div()
            .id(("canvas-todos", m.seq as usize))
            .h_flex()
            .items_center()
            .gap(px(6.))
            .text_color(p.secondary)
            .hover(move |style| style.text_color(p.accent))
            .cursor_pointer()
            .child(div().min_w_0().child(format!("{}  {completed}/{}", t("agent.timeline.todos"), items.len())))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }, 14, p.secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                let todos = &mut this.assistant.log.todos;
                if !todos.remove(&key) {
                    todos.insert(key);
                }
                cx.notify();
            }));
        let rows = items.iter().enumerate().filter_map(|(index, item)| {
            let title = item["title"].as_str()?;
            let mark = match item["status"].as_str() {
                Some("completed") => icon("checkbox-checked", 14, p.success).into_any_element(),
                Some("in_progress") if self.assistant.log.active_todo == Some(m.seq) => {
                    spinner(("canvas-todo", index), p.accent).into_any_element()
                }
                _ => icon("checkbox", 14, p.secondary).into_any_element(),
            };
            Some(div().h_flex().gap(px(6.)).items_center().child(mark).child(div().min_w_0().child(title.to_owned())))
        });
        div().v_flex().gap(px(5.)).my(px(8.)).t_caption().child(header).when(open, |d| d.children(rows)).into_any_element()
    }

    /// 吸顶的用户消息：完全翻过顶部的最后一条，下一条进入顶部 48 以内时不显示。点击回到原处
    pub(in crate::canvas::assistant) fn pinned_message(&self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let state = &self.assistant;
        let edge = state.scroll.bounds().top() - state.scroll.offset().y;
        let first = usize::from(state.before > 0);
        let mut pinned = None;
        for (index, row) in rows(&state.history()).enumerate().filter(|(_, row)| row[0].role == "user") {
            let bounds = state.scroll.bounds_for_item(index + first)?;
            if bounds.bottom() > edge {
                if bounds.top() < edge + px(48.) {
                    return None;
                }
                break;
            }
            pinned = Some((index + first, row[0].text().unwrap_or_default().to_owned()));
        }
        let (index, text) = pinned.filter(|(_, text)| !text.is_empty())?;
        let bubble = div()
            .id("canvas-chat-pinned")
            .max_w_full()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(16.))
            .bg(p.background)
            .shadow(p.popover())
            .t_body()
            .cursor_pointer()
            .child(div().line_clamp(2).text_ellipsis().child(text))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.assistant.reading = true;
                this.assistant.scroll.scroll_to_top_of_item(index);
                cx.notify();
            }));
        Some(div().absolute().top(px(8.)).left(px(34.)).right(px(14.)).flex().justify_end().child(bubble))
    }

    pub(in crate::canvas::assistant) fn chat_row(&self, row: &[&Message], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if row.len() == 1 {
            return self.chat_message(row[0], p, cx);
        }
        let first = row[0].seq;
        let last = row[row.len() - 1];
        let latest = last.text().unwrap_or_default().to_owned();
        let seq = last.seq;
        let open = self.assistant.log.expanded.range(first..=seq).next().is_some();
        let session = self.assistant.current.clone();
        let header = div()
            .id(("canvas-steps", first as usize))
            .h_flex()
            .gap(px(6.))
            .items_center()
            .py(px(6.))
            .t_caption()
            .text_color(p.secondary)
            .hover(move |style| style.text_color(p.accent))
            .cursor_pointer()
            .child(icon("brain", 16, p.secondary))
            .child(div().flex_none().child(t_with("agent.timeline.steps", &[("count", row.len().to_string())])))
            .child(div().flex_1().min_w_0().truncate().text_color(p.tertiary).when(!open, |d| d.child(latest)))
            .child(icon(if open { "chevron-down" } else { "chevron-right" }, 14, p.secondary))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !this.agent_enabled(cx) || !this.chat_open || this.assistant.current != session {
                    return;
                }
                let expanded = &mut this.assistant.log.expanded;
                if open {
                    expanded.retain(|n| *n < first || *n > seq);
                } else {
                    expanded.insert(first);
                    this.assistant.reading = true;
                }
                let session = session.clone();
                cx.on_next_frame(window, move |this, _, cx| {
                    if this.assistant.current == session && this.assistant.reading && !this.assistant.reading_history() {
                        this.assistant.reading = false;
                        cx.notify();
                    }
                });
                cx.notify();
            }));
        div()
            .v_flex()
            .child(header)
            .when(open, |d| d.child(div().v_flex().pl(px(22.)).children(row.iter().map(|m| self.chat_message(m, p, cx)))))
            .into_any_element()
    }
}
