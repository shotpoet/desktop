//! 同一会话的连续步骤、回合用时与待办进度

use std::collections::BTreeSet;

use crate::chat::time::{duration_text, now_millis, parse_millis};

use super::*;

#[derive(Default)]
pub(in crate::canvas::assistant) struct Log {
    expanded: BTreeSet<i64>,
    since: Option<i64>,
    pub(super) active_todo: Option<i64>,
}

pub(in crate::canvas::assistant) fn rows<'a>(history: &'a [&'a Message]) -> impl Iterator<Item = &'a [&'a Message]> {
    let step = |message: &Message| matches!(message.kind.as_str(), "thought" | "operation");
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
        // 页首的步骤可能和上一页合成一行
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
        Some(div().v_flex().gap(px(4.)).text_color(p.secondary).children(items.map(|title| {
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
    pub(in crate::canvas::assistant) fn chat_row(&self, row: &[&Message], p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if row.len() == 1 {
            return self.chat_message(row[0], p, cx);
        }
        let first = row[0].seq;
        let last = row[row.len() - 1];
        let latest = last.text().unwrap_or_default();
        let latest = if last.kind == "operation" { operation(latest) } else { latest.to_owned() };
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
