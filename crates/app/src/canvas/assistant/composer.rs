//! 输入区的画布引用与本机会话草稿

use super::*;
use crate::store::chat::{Attached, Draft, Queued};
use gpui_kit::component::input::InlineToken;

const MENTIONS: usize = 20;

#[derive(Default)]
pub(super) struct Composer {
    pub(super) input: Option<Entity<TextareaState>>,
    pub(super) answers: BTreeMap<String, questions::Questions>,
    pub(super) decline: Option<(String, Entity<InputState>)>,
    pub(super) files: Vec<Attached>,
    pub(super) reading: bool,
    pub(super) attachment_request: u64,
    pub(super) queue: Vec<Queued>,
    pub(super) paused: bool,
    next: u64,
    highlight: usize,
    hidden: bool,
    placeholder: String,
}

impl Composer {
    pub(super) fn unsent(&self, cx: &App) -> bool {
        !self.empty(cx)
            || !self.queue.is_empty()
            || self.reading
            || self.answers.values().any(|card| card.changed(cx))
            || self.decline.as_ref().is_some_and(|(_, input)| !input.read(cx).value().trim().is_empty())
    }

    pub(super) fn empty(&self, cx: &App) -> bool {
        self.files.is_empty() && self.input.as_ref().is_none_or(|i| i.read(cx).value().trim().is_empty())
    }

    pub(super) fn reset_picker(&mut self) {
        self.highlight = 0;
        self.hidden = false;
    }

    fn query(&self, cx: &App) -> Option<(usize, String)> {
        let editor = self.input.as_ref()?.read(cx);
        let text = editor.value();
        let before = text.get(..editor.cursor())?;
        let at = before.rfind('@')?;
        let query = &before[at + 1..];
        if self.hidden
            || editor.is_composing()
            || query.chars().count() > 24
            || query.contains(char::is_whitespace)
            || before[..at].chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
            || editor.tokens().iter().any(|span| span.range().contains(&at))
        {
            return None;
        }
        Some((at, query.to_lowercase()))
    }
}

impl Canvas {
    pub(super) fn update_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chat = &self.assistant;
        let Some(input) = chat.composer.input.clone() else { return };
        let last = chat.messages.iter().rev().find(|m| m.content["edit"] != true);
        let placeholder = t(if chat.busy() {
            "agent.composer.steer"
        } else if last.is_some_and(|m| m.role == "event" && m.text() == Some("The user stopped the agent")) {
            "agent.composer.next"
        } else if last.is_some_and(|m| m.content["end"] == "repeating") {
            "canvasAgent.composer.clarify"
        } else {
            "canvas.chat.placeholder"
        });
        if placeholder != chat.composer.placeholder {
            self.assistant.composer.placeholder = placeholder.clone();
            input.update(cx, |i, cx| i.set_placeholder(placeholder, window, cx));
        }
    }

    fn suggestions(&self, cx: &App) -> Vec<String> {
        let Some((_, query)) = self.assistant.composer.query(cx) else { return vec![] };
        self.nodes
            .iter()
            .rev()
            .map(key)
            .filter(|id| !id.is_empty() && (query.is_empty() || self.assistant_node_name(id).to_lowercase().contains(&query)))
            .take(5)
            .map(str::to_owned)
            .collect()
    }

    fn choose_reference(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.saving {
            return;
        }
        let composer = &self.assistant.composer;
        let Some((start, _)) = composer.query(cx) else { return };
        let Some(editor) = &composer.input else { return };
        let name = self.assistant_node_name(id);
        let token = InlineToken::new(format!("node:{id}"), format!("@{name}")).with_label(name);
        editor.update(cx, |editor, cx| {
            if editor.replace_range_with_token(start..editor.cursor(), token, window, cx).is_ok() {
                editor.insert(" ", window, cx);
                editor.focus(window, cx);
            }
        });
        self.assistant.composer.reset_picker();
        cx.notify();
    }

    pub(super) fn assistant_key(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let chat = &self.assistant;
        let Some(input) = &chat.composer.input else { return false };
        let editor = input.read(cx);
        if !self.chat_open
            || !self.owner()
            || !editor.focus_handle(cx).is_focused(window)
            || editor.is_composing()
            || chat.menu
            || chat.saving
        {
            return false;
        }
        let modifiers = keystroke.modifiers;
        if modifiers.alt && keystroke.key == "enter" && chat.busy() {
            self.enqueue_assistant(window, cx);
            return true;
        }
        if modifiers.alt || modifiers.platform || modifiers.control || modifiers.shift {
            return false;
        }
        let choices = self.suggestions(cx);
        if choices.is_empty() {
            return false;
        }
        let index = chat.composer.highlight.min(choices.len() - 1);
        match keystroke.key.as_str() {
            "up" => self.assistant.composer.highlight = (index + choices.len() - 1) % choices.len(),
            "down" => self.assistant.composer.highlight = (index + 1) % choices.len(),
            "enter" | "tab" => self.choose_reference(&choices[index], window, cx),
            "escape" => self.assistant.composer.hidden = true,
            _ => return false,
        }
        cx.notify();
        true
    }

    fn compose(&self, cx: &mut Context<Self>) -> Option<(MessageInput, Draft)> {
        let composer = &self.assistant.composer;
        let input = composer.input.as_ref()?.read(cx);
        if self.assistant.saving || composer.reading || composer.empty(cx) || input.is_composing() || !self.owner() {
            return None;
        }
        let draft = Draft {
            text: input.value().to_string(),
            tokens: input
                .tokens()
                .iter()
                .map(|span| (span.range(), span.token().id().to_string(), span.token().label().to_string()))
                .collect(),
            files: composer.files.clone(),
            skill: None,
        };
        let mut mentions = vec![];
        for id in draft
            .tokens
            .iter()
            .filter_map(|(_, k, _)| k.strip_prefix("node:"))
            .chain(self.selected.iter().take(MENTIONS).map(String::as_str))
        {
            if self.node(id).is_none() {
                toast::error(cx, t("canvas.chat.nodesGone"));
                return None;
            }
            let item = Mention { node: Some(id.to_owned()), ..Default::default() };
            if !mentions.contains(&item) {
                mentions.push(item);
            }
        }
        if mentions.len() > MENTIONS {
            toast::error(cx, t_with("canvasAgent.composer.tooManyMentions", &[("count", MENTIONS.to_string())]));
            return None;
        }
        Some((MessageInput { text: draft.text.trim().to_owned(), mentions, ..Default::default() }, draft))
    }

    pub(super) fn ask_assistant(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some((input, draft)) = self.compose(cx) {
            self.assistant_action(ChatAction::Send(Box::new(input), draft.files, None), window, cx);
        }
    }

    fn enqueue_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.assistant.busy() {
            return;
        }
        let Some((input, draft)) = self.compose(cx) else { return };
        let composer = &mut self.assistant.composer;
        composer.next += 1;
        composer.queue.push(Queued { id: composer.next, input, draft });
        composer.files.clear();
        if let Some(editor) = &composer.input {
            editor.update(cx, |e, cx| e.set_value(String::new(), window, cx));
        }
        cx.notify();
    }

    pub(super) fn send_queued(&mut self, id: u64, window: &Window, cx: &mut Context<Self>) {
        let Some(item) = self.assistant.composer.queue.iter().find(|q| q.id == id) else { return };
        self.assistant_action(ChatAction::Send(Box::new(item.input.clone()), item.draft.files.clone(), Some(id)), window, cx);
    }

    fn edit_queued(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let composer = &mut self.assistant.composer;
        if self.assistant.saving || composer.reading || !composer.empty(cx) {
            return;
        }
        let Some(index) = composer.queue.iter().position(|q| q.id == id) else { return };
        let Some(editor) = &composer.input else { return };
        let item = composer.queue.remove(index);
        if composer.queue.is_empty() {
            composer.paused = false;
        }
        let mut content = gpui_kit::component::input::InputContent::new(item.draft.text.clone());
        for (range, key, name) in &item.draft.tokens {
            let token = InlineToken::new(key.clone(), item.draft.text[range.clone()].to_owned()).with_label(name.clone());
            if let Ok(value) = content.clone().with_token(range.clone(), token) {
                content = value;
            }
        }
        composer.files = item.draft.files;
        editor.update(cx, |e, cx| {
            e.set_value(content, window, cx);
            let text = e.value();
            let position = gpui_kit::component::input::Position {
                line: text.matches('\n').count() as u32,
                character: text.rsplit('\n').next().unwrap_or_default().encode_utf16().count() as u32,
            };
            e.set_cursor_position(position, window, cx);
            e.focus(window, cx);
        });
        let selected = item
            .input
            .mentions
            .into_iter()
            .filter_map(|m| m.node)
            .filter(|id| self.boxes.contains_key(id) && !item.draft.tokens.iter().any(|(_, key, _)| key.strip_prefix("node:") == Some(id)))
            .collect();
        self.select(selected, cx);
    }

    fn assistant_queue(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let composer = &self.assistant.composer;
        let can_edit = composer.empty(cx) && !composer.reading;
        let hint = if composer.paused { "agent.composer.sendFailed" } else { "agent.composer.queued" };
        div()
            .id("assistant-queue")
            .max_h(px(104.))
            .overflow_y_scroll()
            .t_caption()
            .child(div().text_color(if composer.paused { p.warning } else { p.secondary }).child(t(hint)))
            .children(composer.queue.iter().map(|item| {
                let id = item.id;
                let text = if item.input.text.is_empty() {
                    item.draft.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
                } else {
                    item.input.text.clone()
                };
                div().h_flex().items_center().gap(px(4.)).min_w_0().child(div().flex_1().min_w_0().truncate().child(text)).when(
                    !self.assistant.saving,
                    |d| {
                        d.child(
                            live::action(("assistant-queue-send", id as usize), "arrow-up", "agent.composer.sendNow", p)
                                .on_click(cx.listener(move |this, _, window, cx| this.send_queued(id, window, cx))),
                        )
                        .when(can_edit, |d| {
                            d.child(
                                live::action(("assistant-queue-edit", id as usize), "edit", "agent.composer.edit", p)
                                    .on_click(cx.listener(move |this, _, window, cx| this.edit_queued(id, window, cx))),
                            )
                        })
                        .child(
                            live::action(("assistant-queue-remove", id as usize), "close", "agent.composer.unqueue", p).on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let composer = &mut this.assistant.composer;
                                    composer.queue.retain(|q| q.id != id);
                                    if composer.queue.is_empty() {
                                        composer.paused = false;
                                    }
                                    cx.notify();
                                }),
                            ),
                        )
                    },
                )
            }))
            .into_any_element()
    }

    pub(super) fn assistant_composer(&self, editor: &Entity<TextareaState>, running: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let composer = &self.assistant.composer;
        let mut wrapper = div().m(px(12.)).v_flex().gap(px(6.)).flex_none().bg(p.background).rounded(px(18.)).p(px(8.));
        let suggestions = self.suggestions(cx);
        if !suggestions.is_empty() {
            let index = composer.highlight.min(suggestions.len() - 1);
            wrapper = wrapper.child(div().id("assistant-suggestions").max_h(px(140.)).overflow_y_scroll().children(
                suggestions.into_iter().enumerate().map(|(idx, id)| {
                    div()
                        .id(("chat-suggest", idx))
                        .h_flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(6.))
                        .py(px(4.))
                        .t_caption()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .when(idx == index, |d| d.bg(p.surface))
                        .hover(move |style| style.bg(p.surface_hover))
                        .child(self.mention_image(&id, p, cx))
                        .child(div().min_w_0().truncate().child(self.assistant_node_name(&id)))
                        .on_click(cx.listener(move |this, _, window, cx| this.choose_reference(&id, window, cx)))
                }),
            ));
        } else if !composer.queue.is_empty() {
            wrapper = wrapper.child(self.assistant_queue(p, cx));
        }
        if !composer.files.is_empty() {
            wrapper = wrapper.child(self.attachments(p, cx));
        }
        if !self.selected.is_empty() {
            let refs = self.selected.iter().take(20).enumerate().map(|(i, id)| {
                let id = id.clone();
                div()
                    .id(("chat-selection", i))
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .max_w(px(130.))
                    .rounded(px(8.))
                    .bg(p.surface_hover)
                    .px(px(6.))
                    .py(px(4.))
                    .cursor_pointer()
                    .t_caption()
                    .child(self.mention_image(&id, p, cx))
                    .child(div().min_w_0().truncate().child(self.assistant_node_name(&id)))
                    .child(icon("close", 12, p.secondary))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.select(this.selected.iter().filter(|key| *key != &id).cloned().collect(), cx);
                    }))
            });
            wrapper = wrapper.child(
                div().id("canvas-refs").max_h(px(75.)).overflow_y_scroll().child(div().h_flex().flex_wrap().gap(px(4.)).children(refs)),
            );
            if self.selected.len() > 20 {
                wrapper = wrapper
                    .child(div().t_caption().text_color(p.warning).child(t_with("canvas.chat.referenceLimit", &[("count", "20".into())])));
            }
        }
        let locked = self.assistant.saving || composer.reading || (self.assistant.current.is_empty() && self.assistant.loading);
        let send = !locked && !composer.empty(cx);
        let mut bar = div()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .child(
                live::action("canvas-chat-attach", "plus", "agent.composer.attach", p)
                    .when(locked, |d| d.opacity(0.35))
                    .when(!locked, |d| d.on_click(cx.listener(|this, _, _, cx| this.attach_files(None, cx)))),
            )
            .child(div().flex_1());
        if running {
            bar = bar
                .child(
                    button::outline("canvas-chat-stop", t("agent.chat.stop"))
                        .small()
                        .disabled(self.assistant.saving)
                        .on_click(cx.listener(|this, _, window, cx| this.assistant_action(ChatAction::Stop, window, cx))),
                )
                .when(send, |d| {
                    d.child(
                        live::action("canvas-chat-queue", "history", "agent.composer.queue", p)
                            .on_click(cx.listener(|this, _, window, cx| this.enqueue_assistant(window, cx))),
                    )
                });
        }
        let paste_target = cx.entity().downgrade();
        let input = Textarea::new(editor)
            .disabled(self.assistant.saving)
            .appearance(false)
            .bordered(false)
            .on_paste(move |item, _, cx| paste_target.update(cx, |this, cx| this.paste_attachment(item, cx)).unwrap_or(false));
        wrapper.child(input).child(
            bar.child(
                div()
                    .id("canvas-chat-send")
                    .size(px(32.))
                    .rounded_full()
                    .bg(p.primary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("arrow-up", 16, p.inverse))
                    .tooltip(tooltip::text(t(if running { "agent.composer.steer" } else { "agent.composer.send" })))
                    .when(!send, |el| el.opacity(0.35))
                    .when(send, |el| el.cursor_pointer().on_click(cx.listener(|this, _, window, cx| this.ask_assistant(window, cx)))),
            ),
        )
    }
}
