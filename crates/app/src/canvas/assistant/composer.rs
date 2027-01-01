//! 输入区的画布引用与本机会话草稿

use super::*;
use crate::store::chat::{Attached, Draft};
use crate::ui::popup::{Align, BoundsCell, Place, Side, popup};
use crate::ui::wash::Wash as _;
use gpui_kit::component::input::InlineToken;

const MENTIONS: usize = 20;

pub(super) struct Queued {
    pub(super) id: u64,
    after: i64,
    unconfirmed: bool,
    input: MessageInput,
    draft: Draft,
    pub(super) references: context::References,
}

/// 输入框上方打开的菜单
#[derive(Default)]
pub(super) struct Menu {
    pub(super) open: bool,
    anchor: BoundsCell,
}

#[derive(Default)]
pub(super) struct Composer {
    pub(super) input: Option<Entity<TextareaState>>,
    pub(super) answers: BTreeMap<String, questions::Questions>,
    pub(super) decline: Option<(String, Entity<InputState>)>,
    pub(super) unsent_replies: Vec<String>,
    pub(super) files: Vec<Attached>,
    pub(super) skill: Option<String>,
    pub(super) reading: bool,
    pub(super) attachment_request: u64,
    pub(super) queue: Vec<Queued>,
    pub(super) paused: Option<&'static str>,
    pub(super) picker: references::Picker,
    pub(super) file_issues: Vec<(String, String)>,
    placeholder: String,
}

/// 发送方式的按键文字
fn send_keys(modifier: bool) -> &'static str {
    match (modifier, cfg!(target_os = "macos")) {
        (false, true) => "↩",
        (true, true) => "⇧↩ / ⌘↩",
        (false, false) => "Enter",
        (true, false) => "Shift+Enter / Ctrl+Enter",
    }
}

impl Assistant {
    pub(super) fn observe_queue(&mut self, messages: &[Message]) {
        let Some(first) = self.composer.queue.first() else { return };
        if first.after == 0 || first.after > self.after {
            self.composer.pause_queue();
            return;
        }
        // 游标之前的消息可能是旧卡片。游标之后已在本机出现的用户消息来自发送回执
        for message in messages.iter().filter(|m| m.seq > self.after) {
            if message.role == "event" && message.text() == Some("The user stopped the agent") {
                self.composer.pause_queue();
            }
            if message.role == "user" && !self.messages.iter().any(|old| old.seq == message.seq && old.role == "user") {
                self.composer.paused = Some("canvasAgent.recovery.interrupted");
                return;
            }
        }
    }
}

impl Composer {
    pub(super) fn mark_unconfirmed(&mut self, id: Option<u64>) {
        if let Some(item) = self.queue.iter_mut().find(|item| Some(item.id) == id) {
            item.unconfirmed = true;
        }
    }

    pub(super) fn remove_queued(&mut self, id: u64) -> Option<Queued> {
        let index = self.queue.iter().position(|q| q.id == id)?;
        let item = self.queue.remove(index);
        if self.queue.is_empty() {
            self.paused = None;
        }
        Some(item)
    }

    pub(super) fn unsent(&self, cx: &App) -> bool {
        !self.empty(cx)
            || !self.queue.is_empty()
            || self.reading
            || !self.unsent_replies.is_empty()
            || self.answers.values().any(|card| card.changed(cx))
            || self.decline.as_ref().is_some_and(|(_, input)| !input.read(cx).value().trim().is_empty())
    }

    pub(super) fn texts(&self, cx: &App) -> Vec<String> {
        let mut texts: Vec<_> = self.queue.iter().map(|item| item.input.text.clone()).collect();
        texts.extend(self.unsent_replies.iter().cloned());
        texts.extend(self.decline.iter().map(|(_, input)| input.read(cx).value().to_string()));
        texts.extend(self.input.iter().map(|input| input.read(cx).value().to_string()));
        texts
    }

    pub(super) fn empty(&self, cx: &App) -> bool {
        self.files.is_empty() && self.skill.is_none() && self.blank(cx)
    }

    fn blank(&self, cx: &App) -> bool {
        self.input.as_ref().is_none_or(|i| i.read(cx).value().trim().is_empty())
    }

    pub(super) fn file_refs(&self, cx: &App) -> std::collections::HashSet<String> {
        self.input
            .as_ref()
            .map(|input| {
                input.read(cx).tokens().iter().filter_map(|token| token.token().id().strip_prefix("file:").map(str::to_owned)).collect()
            })
            .unwrap_or_default()
    }

    pub(super) fn query(&self, cx: &App) -> Option<(usize, String)> {
        let editor = self.input.as_ref()?.read(cx);
        let text = editor.value();
        let before = text.get(..editor.cursor())?;
        let at = before.rfind('@')?;
        let query = &before[at + 1..];
        if self.picker.hidden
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
            "canvasAgent.composer.placeholder"
        });
        if placeholder != chat.composer.placeholder {
            self.assistant.composer.placeholder = placeholder.clone();
            input.update(cx, |i, cx| i.set_placeholder(placeholder, window, cx));
        }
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
        let modifier = self.assistant.layout.modifier;
        if keystroke.key == "enter" {
            input.clone().update(cx, |editor, cx| editor.set_submit_on_enter(!modifier, cx));
        }
        if modifier && keystroke.key == "enter" && !modifiers.alt && (modifiers.shift || modifiers.platform || modifiers.control) {
            self.ask_assistant(window, cx);
            return true;
        }
        if modifiers.alt || modifiers.platform || modifiers.control || modifiers.shift {
            return false;
        }
        let key = keystroke.key.as_str();
        if self.mention_key(key, window, cx) {
            return true;
        }
        let chat = &mut self.assistant;
        // 引用面板没有打开时 Esc 停止 Agent
        if key == "escape"
            && chat.busy()
            && let Some(turn) = context::Turn::capture(chat)
        {
            self.assistant_action(ChatAction::Stop(turn), window, cx);
            return true;
        }
        // 输入框为空时输入「/」打开技能菜单
        if key == "/" && chat.composer.blank(cx) && self.store.read(cx).chat.skills.as_ref().is_some_and(|skills| !skills.is_empty()) {
            chat.skills.open = true;
            cx.notify();
            return true;
        }
        false
    }

    pub(super) fn assistant_skills_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.assistant.skills.open {
            return None;
        }
        let p = cx.theme();
        let skills = self.store.read(cx).chat.skills.clone().unwrap_or_default();
        let this = cx.weak_entity();
        let close = this.clone();
        let menu = crate::chat::skill_menu(&skills, self.assistant.composer.skill.as_deref(), p, move |skill, window, cx| {
            let _ = this.update(cx, |this, cx| {
                if !this.assistant.saving {
                    this.assistant.composer.skill = skill;
                }
                this.dismiss_menus(window, cx);
            });
        });
        let place = Place::new(Side::Above, Align::Start, 8.).menu();
        Some(popup(window, cx, self.assistant.skills.anchor.get(), place, menu, move |window, cx| {
            let _ = close.update(cx, |this, cx| this.dismiss_menus(window, cx));
        }))
    }

    fn send_key_button(&self, p: Palette, cx: &Context<Self>) -> impl IntoElement {
        div()
            .id("canvas-chat-send-key")
            .relative()
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer()
            .wash(p.surface_hover)
            .child(icon("keyboard", 20, p.secondary))
            .child(self.assistant.send_key.anchor.track())
            .tooltip(tooltip::text(format!("{}  {}", t("composer.sendKey"), send_keys(self.assistant.layout.modifier))))
            .on_click(cx.listener(|this, _, _, cx| {
                this.assistant.send_key.open = true;
                cx.notify();
            }))
    }

    pub(super) fn send_key_popup(&self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.assistant.send_key.open {
            return None;
        }
        let p = cx.theme();
        let options = [false, true].map(|modifier| {
            let label = t_with("composer.sendWith", &[("key", send_keys(modifier).to_owned())]);
            crate::chat::menu_item(("canvas-chat-send-with", usize::from(modifier)), None, label, p)
                .when(self.assistant.layout.modifier == modifier, |d| d.child(icon("check", 16, p.accent)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.assistant.layout.modifier = modifier;
                    this.assistant.layout.save(this.chat_open);
                    this.dismiss_menus(window, cx);
                }))
        });
        let menu = div()
            .v_flex()
            .p(px(8.))
            .min_w(px(200.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .occlude()
            .child(div().px(px(8.)).pt(px(4.)).pb(px(8.)).t_caption().text_color(p.tertiary).child(t("composer.sendKey")))
            .children(options);
        let this = cx.weak_entity();
        let place = Place::new(Side::Above, Align::End, 8.).menu();
        Some(popup(window, cx, self.assistant.send_key.anchor.get(), place, menu, move |window, cx| {
            let _ = this.update(cx, |this, cx| this.dismiss_menus(window, cx));
        }))
    }

    fn dismiss_menus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.assistant.skills.open = false;
        self.assistant.send_key.open = false;
        if let Some(input) = &self.assistant.composer.input {
            input.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.notify();
    }

    fn skill_name(&self, key: &str, cx: &App) -> String {
        let name = self.store.read(cx).skill_name(key);
        if name.is_empty() { key.to_owned() } else { name }
    }

    fn compose(&self, cx: &mut Context<Self>) -> Option<(MessageInput, Draft)> {
        let composer = &self.assistant.composer;
        let input = composer.input.as_ref()?.read(cx);
        if self.assistant_saving() || composer.reading || composer.empty(cx) || input.is_composing() || !self.can_import(cx) {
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
            skill: composer.skill.clone(),
            ..Default::default()
        };
        let mut mentions = vec![];
        for token in draft.tokens.iter().map(|(_, id, _)| id.as_str()) {
            let item = if let Some(id) = token.strip_prefix("node:") {
                Mention { node: Some(id.to_owned()), ..Default::default() }
            } else if let Some(id) = token.strip_prefix("model:") {
                Mention { model: Some(id.to_owned()), ..Default::default() }
            } else if let Some(id) = token.strip_prefix("file:") {
                Mention { file: Some(id.to_owned()), ..Default::default() }
            } else {
                continue;
            };
            if !mentions.contains(&item) {
                mentions.push(item);
            }
        }
        for id in self.selected.iter().take(MENTIONS) {
            let item = Mention { node: Some(id.clone()), ..Default::default() };
            if !mentions.contains(&item) {
                mentions.push(item);
            }
        }
        if mentions.iter().filter_map(|m| m.node.as_deref()).any(|id| self.node(id).is_none()) {
            toast::error(cx, t("canvas.chat.nodesGone"));
            return None;
        }
        if mentions.iter().filter(|m| m.file.is_some()).count() + draft.files.len() > attachments::LIMIT {
            toast::error(cx, attachments::too_many());
            return None;
        }
        if let Some(issue) = self.mention_issue(&mentions, cx) {
            toast::error(cx, t(issue));
            return None;
        }
        if mentions.len() > MENTIONS {
            toast::error(cx, t_with("canvasAgent.composer.tooManyMentions", &[("count", MENTIONS.to_string())]));
            return None;
        }
        let skill = draft.skill.clone().unwrap_or_default();
        Some((MessageInput { text: draft.text.trim().to_owned(), mentions, skill, ..Default::default() }, draft))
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
        let references = context::References::capture(self, &input);
        let chat = &mut self.assistant;
        let composer = &mut chat.composer;
        chat.queue_id += 1;
        composer.queue.push(Queued { id: chat.queue_id, after: chat.after, unconfirmed: false, input, draft, references });
        if chat.after == 0 || chat.failed || chat.activity.list_failed || chat.activity.limited() {
            composer.pause_queue();
        }
        composer.files.clear();
        composer.skill = None;
        composer.file_issues.clear();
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
        let Some(editor) = composer.input.clone() else { return };
        let Some(item) = composer.remove_queued(id) else { return };
        let mut content = gpui_kit::component::input::InputContent::new(item.draft.text.clone());
        for (range, key, name) in &item.draft.tokens {
            let token = InlineToken::new(key.clone(), item.draft.text[range.clone()].to_owned()).with_label(name.clone());
            if let Ok(value) = content.clone().with_token(range.clone(), token) {
                content = value;
            }
        }
        composer.files = item.draft.files;
        composer.skill = item.draft.skill;
        composer.file_issues.clear();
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
        let hint = if composer.queue.iter().any(|item| item.unconfirmed) {
            "canvasAgent.recovery.unconfirmed"
        } else {
            composer.paused.unwrap_or("agent.composer.queued")
        };
        div()
            .id("assistant-queue")
            .max_h(px(104.))
            .overflow_y_scroll()
            .t_caption()
            .child(div().text_color(if composer.paused.is_some() { p.warning } else { p.secondary }).child(t(hint)))
            .children(composer.queue.iter().map(|item| {
                let id = item.id;
                let text = if !item.input.text.is_empty() {
                    item.input.text.clone()
                } else if !item.draft.files.is_empty() {
                    item.draft.files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
                } else {
                    self.skill_name(&item.input.skill, cx)
                };
                let label = div().flex_1().min_w_0().truncate().when(item.unconfirmed, |d| d.text_color(p.warning)).child(text);
                div().h_flex().items_center().gap(px(4.)).min_w_0().child(label).when(!self.assistant.saving, |d| {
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
                        live::action(("assistant-queue-remove", id as usize), "close", "agent.composer.unqueue", p).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if !this.assistant.saving {
                                    this.assistant.composer.remove_queued(id);
                                    cx.notify();
                                }
                            },
                        )),
                    )
                })
            }))
            .into_any_element()
    }

    pub(super) fn assistant_composer(&self, editor: &Entity<TextareaState>, running: bool, p: Palette, cx: &mut Context<Self>) -> Div {
        let composer = &self.assistant.composer;
        let mut wrapper = div()
            .relative()
            .m(px(11.))
            .v_flex()
            .gap(px(6.))
            .flex_none()
            .p(px(7.))
            .rounded(px(16.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow(p.field());
        if let Some(choices) = self.mention_picker(p, cx) {
            wrapper = wrapper.child(choices);
        } else {
            if !composer.unsent_replies.is_empty() {
                wrapper = wrapper.child(self.unsent_replies(p, cx));
            }
            if !composer.queue.is_empty() {
                wrapper = wrapper.child(self.assistant_queue(p, cx));
            }
        }
        if !composer.file_issues.is_empty() {
            wrapper = wrapper.child(self.attachment_issues(p, cx));
        }
        if !composer.files.is_empty() {
            wrapper = wrapper.child(self.attachments(p, cx));
        }
        if let Some(key) = &composer.skill {
            let name = self.skill_name(key, cx);
            let label = t_with("agent.composer.remove", &[("name", name.clone())]);
            wrapper = wrapper.child(
                div().h_flex().child(
                    crate::chat::skill_chip(name, p).pr(px(2.)).child(
                        div()
                            .id("canvas-chat-skill-remove")
                            .size(px(20.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(6.))
                            .cursor_pointer()
                            .wash(p.accent.opacity(0.16))
                            .tooltip(tooltip::text(label))
                            .child(icon("close", 12, p.accent))
                            .on_click(cx.listener(|this, _, _, cx| {
                                if !this.assistant.saving {
                                    this.assistant.composer.skill = None;
                                    cx.notify();
                                }
                            })),
                    ),
                ),
            );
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
                    .when_some(self.node_preview(&id), |d, image| d.tooltip(crate::chat::preview(self.store.clone(), image)))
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
        let send = !locked && !self.assistant.models.pending && !composer.empty(cx);
        let mut bar = div()
            .h_flex()
            .items_center()
            .gap(px(4.))
            .child(
                live::action("canvas-chat-attach", "plus", "agent.composer.attach", p)
                    .size(px(36.))
                    .rounded(px(8.))
                    .when(locked, |d| d.opacity(0.35))
                    .when(!locked, |d| d.on_click(cx.listener(|this, _, _, cx| this.attach_files(None, cx)))),
            )
            .children(self.assistant_models_button(p, cx))
            .child(div().flex_1());
        if running {
            let turn = context::Turn::capture(&self.assistant);
            bar = bar
                .child(
                    button::outline("canvas-chat-stop", t("agent.chat.stop"))
                        .small()
                        .disabled(self.assistant.saving || turn.is_none())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if let Some(turn) = &turn {
                                this.assistant_action(ChatAction::Stop(turn.clone()), window, cx);
                            }
                        })),
                )
                .when(send, |d| {
                    d.child(
                        live::action("canvas-chat-queue", "history", "agent.composer.queue", p)
                            .on_click(cx.listener(|this, _, window, cx| this.enqueue_assistant(window, cx))),
                    )
                });
        }
        bar = bar.children(crate::chat::context_usage(self.assistant.session().map_or(0, |s| s.context), p));
        if !running && send {
            bar = bar.child(self.send_key_button(p, cx));
        }
        let paste_target = cx.entity().downgrade();
        let input = Textarea::new(editor)
            .disabled(self.assistant.saving)
            .appearance(false)
            .bordered(false)
            .p(px(0.))
            .on_paste(move |item, _, cx| paste_target.update(cx, |this, cx| this.paste_attachment(item, cx)).unwrap_or(false));
        wrapper.child(self.assistant.skills.anchor.track()).child(div().min_h(px(58.)).child(input)).child(
            bar.child(
                div()
                    .id("canvas-chat-send")
                    .size(px(36.))
                    .rounded(px(12.))
                    .bg(if send { p.accent } else { p.disabled })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon("arrow-up", 24, if send { p.on_image } else { p.surface }))
                    .tooltip(tooltip::text(format!(
                        "{}  {}",
                        t(if running { "agent.composer.steer" } else { "agent.composer.send" }),
                        send_keys(self.assistant.layout.modifier)
                    )))
                    .when(send, |el| {
                        el.cursor_pointer()
                            .hover(|el| el.opacity(0.9))
                            .on_click(cx.listener(|this, _, window, cx| this.ask_assistant(window, cx)))
                    }),
            ),
        )
    }
}
