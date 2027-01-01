//! 画布对话按画布和会话隔离消息、输入草稿与 Agent 的操作记录

mod activity;
mod attachments;
mod cards;
mod composer;
mod context;
mod models;
mod questions;
mod recovery;
mod references;
mod resize;
mod sessions;
mod timeline;

use std::{collections::BTreeMap, rc::Rc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::{
    input::{Input, InputEvent, InputState, Textarea, TextareaState},
    text::TextView,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use shotpoet_core::agent::{Mention, Message, MessageInput, Session};
use shotpoet_core::api::Error;

use super::{
    Canvas, SessionExpired,
    layout::{array, key, prompt},
    live,
};
use crate::chat::Large;
use crate::chat::text::{event_text, operation_text};
use crate::i18n::{t, t_with};
use crate::store::chat::{failure_text, merge_messages, page_start};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{ai_label, button, dialog, icon, toast, tooltip};

const MESSAGE_PAGE: u32 = 40;

#[derive(Default)]
pub(super) struct Assistant {
    layout: resize::Layout,
    models: models::Models,
    skills: composer::Menu,
    send_key: composer::Menu,
    sessions: Vec<Session>,
    activity: activity::Activity,
    current: String,
    messages: Vec<Message>,
    log: timeline::Log,
    files: timeline::ChatFiles,
    composer: composer::Composer,
    drafts: BTreeMap<String, composer::Composer>,
    saved: BTreeMap<String, recovery::Saved>,
    queue_ready: bool,
    queue_id: u64,
    queue_epoch: u64,
    rename: Option<Entity<InputState>>,
    scroll: ScrollHandle,
    reading: bool,
    read_next: Vec<i64>,
    watch: Option<Task<()>>,
    shortcuts: Option<Subscription>,
    menu: bool,
    loading: bool,
    saving: bool,
    failed: bool,
    older: bool,
    instance: Option<EntityId>,
    epoch: u64,
    // 只有从站点读到的连续消息才能推进游标
    before: i64,
    after: i64,
    locate: Option<(Vec<timeline::Target>, Vec<String>, super::XY)>,
}

impl Assistant {
    pub(super) fn docked(&self) -> bool {
        self.layout.docked
    }

    pub(super) fn pause_current_queue(&mut self) {
        self.locate = None;
        self.models.tab = None;
        self.skills.open = false;
        self.send_key.open = false;
        self.queue_ready = false;
        self.queue_epoch += 1;
        self.composer.pause_queue();
    }

    fn session(&self) -> Option<&Session> {
        self.sessions.iter().find(|item| item.key == self.current)
    }

    fn busy(&self) -> bool {
        self.session().is_some_and(Session::busy)
    }

    fn reading_history(&self) -> bool {
        self.reading && f32::from(self.scroll.max_offset().y + self.scroll.offset().y) > 32.
    }

    fn reset_history(&mut self) {
        self.loading = false;
        self.failed = false;
        self.older = false;
        self.epoch += 1;
        self.locate = None;
        self.log = Default::default();
        self.messages.clear();
        self.before = 0;
        self.after = 0;
        self.scroll = ScrollHandle::new();
        self.reading = false;
        self.read_next.clear();
        self.queue_ready = false;
    }

    fn request_id(&self) -> (u64, Option<EntityId>) {
        (self.epoch, self.instance)
    }
}

impl Canvas {
    fn queue_visible(&self, cx: &App) -> bool {
        self.chat_open
            && !self.assistant.menu
            && self.assistant.models.tab.is_none()
            && !self.assistant.skills.open
            && !self.assistant.send_key.open
            && !self.assistant.models.pending
            && !self.closing
            && !self.store.read(cx).agent_exit_pending()
            && !self.studio.editing()
            && !self.cut.full()
            && self.viewer.is_none()
            && dialog::current(cx).is_none()
    }

    pub(super) fn agent_enabled(&self, cx: &App) -> bool {
        self.owner() && !self.denied && self.store.read(cx).agent_available()
    }

    pub(super) fn sync_agent_access(&mut self, cx: &App) {
        if self.agent_enabled(cx) {
            if let Some(open) = self.assistant.layout.restore.take() {
                self.chat_open = open;
            }
            return;
        }
        self.title.open_agent = None;
        self.chat_open = false;
        self.cancel_chat_resize();
        let chat = &mut self.assistant;
        chat.locate = None;
        chat.files = Default::default();
        if chat.watch.take().is_some() {
            chat.pause_queues();
            chat.shortcuts = None;
            chat.menu = false;
            chat.rename = None;
            chat.loading = false;
            if !chat.saving {
                chat.epoch += 1;
            }
        }
    }

    pub(super) fn assistant_saving(&self) -> bool {
        self.assistant.saving || self.assistant.models.pending
    }

    pub(super) fn unsent_assistant(&self, cx: &App) -> bool {
        !self.assistant.saved.is_empty()
            || self.assistant.composer.unsent(cx)
            || self.assistant.drafts.values().any(|draft| draft.unsent(cx))
    }

    pub(super) fn collect_assistant_text(&self, notes: &mut crate::canvas::guest::Notes, cx: &App) {
        let chat = &self.assistant;
        for composer in std::iter::once(&chat.composer).chain(chat.drafts.values()).chain(chat.saved.values().map(|draft| &draft.composer))
        {
            for text in composer.texts(cx) {
                notes.add("nav.agent", &text);
            }
        }
    }

    fn init_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.board.is_empty() || !self.agent_enabled(cx) {
            return;
        }
        if self.assistant.composer.input.is_none() {
            let input = cx.new(|cx| {
                TextareaState::new(window, cx).auto_grow(2, 6).submit_on_enter(true).placeholder(t("canvasAgent.composer.placeholder"))
            });
            cx.subscribe_in(&input, window, |this, editor, event: &InputEvent, window, cx| {
                if this.assistant.composer.input.as_ref() != Some(editor) || !this.chat_open {
                    return;
                }
                match event {
                    InputEvent::PressEnter { shift: false, secondary } if *secondary || !this.assistant.layout.modifier => {
                        this.ask_assistant(window, cx)
                    }
                    InputEvent::Change => {
                        this.update_mention_query(cx);
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            self.assistant.composer.input = Some(input);
        }
        self.update_placeholder(window, cx);
        self.store.update(cx, |store, cx| store.load_skills(cx));
        if self.assistant.watch.is_some() {
            return;
        }
        let this = cx.weak_entity();
        self.assistant.shortcuts = Some(cx.intercept_keystrokes(move |event, window, app| {
            let key = &event.keystroke;
            if !matches!(key.key.as_str(), "enter" | "escape" | "tab" | "up" | "down" | "/") {
                return;
            }
            if this.update(app, |this, cx| this.assistant_key(key, window, cx)).unwrap_or(false) {
                app.stop_propagation();
            }
        }));
        self.assistant.instance = self.assistant.composer.input.as_ref().map(|input| input.entity_id());
        self.assistant.watch = Some(cx.spawn_in(window, async move |this, cx| {
            let mut ticks = 0u64;
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                ticks += 1;
                if this
                    .update_in(cx, |this, window, cx| {
                        let chat = &this.assistant;
                        if !this.agent_enabled(cx) || this.closing {
                            return;
                        }
                        if this.chat_open && !chat.menu && chat.busy() {
                            cx.notify();
                        }
                        if chat.saving || chat.loading || chat.activity.limited() {
                            return;
                        }
                        if chat.queue_ready
                            && chat.composer.paused.is_none()
                            && !chat.failed
                            && !chat.activity.list_failed
                            && !this.busy
                            && this.writes.is_empty()
                            && chat.after > 0
                            && chat.session().is_some_and(|s| s.status == "idle" && !s.pending)
                            && let Some(first) = chat.composer.queue.first()
                            && this.queue_visible(cx)
                        {
                            this.send_queued(first.id, window, cx);
                            return;
                        }
                        if this.chat_open && ticks.is_multiple_of(5) {
                            this.read_conversations(cx);
                        } else if chat.busy() && !chat.failed {
                            this.poll_assistant(false, cx);
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
        self.read_conversations(cx);
    }

    fn choose_conversation(&mut self, id: String, cx: &mut Context<Self>) {
        if !self.owner() || self.assistant.saving {
            return;
        }
        let chat = &mut self.assistant;
        chat.menu = false;
        chat.rename = None;
        if chat.current != id {
            chat.pause_current_queue();
            if !chat.current.is_empty() {
                if chat.session().is_some() && chat.composer.unsent(cx) {
                    chat.composer.reading = false;
                    chat.drafts.insert(chat.current.clone(), std::mem::take(&mut chat.composer));
                }
            } else if chat.composer.unsent(cx) {
                chat.keep_draft("", t("agent.chat.newSession"), cx);
            }
            chat.composer = chat.drafts.remove(&id).unwrap_or_default();
            chat.current = id;
            chat.reset_history();
        }
        self.poll_assistant(false, cx);
        cx.notify();
    }

    fn assistant_error(&mut self, error: Option<&Error>, session_request: bool, cx: &mut Context<Self>) {
        self.assistant.pause_queues();
        match error {
            Some(Error::Unauthorized) => self.store.update(cx, |_, cx| cx.emit(SessionExpired)),
            Some(Error::Status { status: 403 | 404, .. }) => {
                self.store.update(cx, |store, cx| store.recheck_agent_access(cx));
                if session_request {
                    self.assistant.failed = true;
                    self.fetch_conversations(false, cx);
                }
                self.load(true, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn read_conversations(&mut self, cx: &mut Context<Self>) {
        self.fetch_conversations(true, cx);
    }

    fn fetch_conversations(&mut self, check_messages: bool, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || self.closing || self.assistant.saving || self.assistant.activity.limited() {
            return;
        }
        let client = self.client(cx);
        let path = self.endpoint("sessions");
        let chat = &mut self.assistant;
        chat.epoch += 1;
        chat.queue_ready = false;
        chat.loading = true;
        chat.older = false;
        let request = chat.request_id();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.get::<Vec<Session>>(&path).await }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner() || this.assistant.request_id() != request {
                    return;
                }
                let chat = &mut this.assistant;
                chat.loading = false;
                let Ok(Ok(sessions)) = result else {
                    let error = result.ok().and_then(Result::err);
                    // 会话列表故障时，已打开的对话仍可独立读取最新消息
                    let read_current = check_messages
                        && !chat.current.is_empty()
                        && matches!(error, Some(Error::Status { status: 408 | 500.., .. } | Error::Decode(_) | Error::Network(_)));
                    chat.failed = !read_current;
                    chat.activity.list_failed = true;
                    chat.activity.failed(error.as_ref());
                    this.assistant_error(error.as_ref(), false, cx);
                    if read_current {
                        this.poll_assistant(false, cx);
                    }
                    return;
                };
                this.update_conversations(sessions, check_messages, cx);
            });
        })
        .detach();
    }

    fn update_conversations(&mut self, sessions: Vec<Session>, check_messages: bool, cx: &mut Context<Self>) {
        let chat = &mut self.assistant;
        let mut refresh = chat.activity.observe_list(&chat.current, &chat.sessions, &sessions);
        if let Some(next) = sessions.iter().find(|s| s.key == chat.current)
            && (next.status != "running" || chat.session().is_none_or(|s| s.step != next.step))
        {
            chat.read_next.clear();
        }
        let rewinds = chat.session().map(|s| s.rewinds);
        chat.reconcile(sessions, cx);
        chat.failed = false;
        if let Some(current) = chat.session() {
            let rewound = rewinds != Some(current.rewinds);
            if rewound {
                chat.composer.pause_queue();
                chat.reset_history();
                refresh = true;
            }
            // 消息页暂时不可见时只核对会话是否存在，避免立即重试同一页
            if rewound || check_messages {
                self.poll_assistant(false, cx);
            } else {
                chat.failed = true;
            }
        } else if !chat.current.is_empty() || (!chat.sessions.is_empty() && !chat.composer.unsent(cx)) {
            let menu = chat.menu;
            let key = chat.sessions.first().map(|s| s.key.clone()).unwrap_or_default();
            self.choose_conversation(key, cx);
            self.assistant.menu = menu;
        }
        if refresh && !self.failed {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn poll_assistant(&mut self, older: bool, cx: &mut Context<Self>) {
        if !self.agent_enabled(cx) || self.closing || self.assistant.activity.limited() {
            return;
        }
        let state = &mut self.assistant;
        if state.current.is_empty() || state.saving || state.loading || (older && state.before == 0) {
            return;
        }
        let session = state.current.clone();
        let after = state.after;
        let before = state.before;
        let watched: Vec<_> = state
            .messages
            .iter()
            .rev()
            .filter(|m| m.content["status"] == "running" || m.content["status"] == "open" || (m.kind == "todo" && m.card_open()))
            .map(|m| m.seq)
            .take(100)
            .collect();
        let client = self.store.read(cx).client.clone();
        let request = state.request_id();
        state.queue_ready = false;
        state.loading = true;
        state.older = older;
        cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move {
                if older {
                    client.messages_before(&session, before, MESSAGE_PAGE).await
                } else {
                    client.messages(&session, after, if after == 0 { MESSAGE_PAGE } else { 0 }, &watched).await
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner() || this.assistant.request_id() != request {
                    return;
                }
                let chat = &mut this.assistant;
                chat.loading = false;
                chat.older = false;
                let Ok(Ok(page)) = reply else {
                    chat.failed = true;
                    let error = reply.ok().and_then(Result::err);
                    chat.activity.failed(error.as_ref());
                    this.assistant_error(error.as_ref(), true, cx);
                    return;
                };
                chat.failed = false;
                if page.session.key != chat.current {
                    chat.failed = true;
                    chat.pause_queues();
                    cx.notify();
                    return;
                }
                if page.session.status != "running" || chat.session().is_none_or(|s| s.step != page.session.step) {
                    chat.read_next.clear();
                }
                let rewound = chat.session().is_some_and(|s| s.rewinds != page.session.rewinds);
                if let Some(record) = chat.sessions.iter_mut().find(|item| item.key == page.session.key) {
                    *record = page.session;
                }
                if rewound {
                    chat.activity.rewind(&chat.current);
                    chat.composer.pause_queue();
                }
                if rewound && !chat.messages.is_empty() {
                    chat.reset_history();
                    this.poll_assistant(false, cx);
                    this.refresh(cx);
                    return;
                }
                let writes = if older { None } else { chat.activity.observe_page(&chat.current, &page.messages) };
                if older || after == 0 {
                    chat.before = page_start(&page.messages, page.has_more, MESSAGE_PAGE);
                }
                if !older {
                    chat.observe_queue(&page.messages);
                    chat.queue_ready = true;
                    chat.after = page.messages.iter().map(|m| m.seq).max().unwrap_or(after).max(after);
                }
                let mut updates = page.messages;
                // 开始连续生成前发起的读取可能在确认回执之后返回
                updates.retain(|m| {
                    if m.kind != "confirmation"
                        || m.content["target"] != "run"
                        || !matches!(m.content["status"].as_str(), Some("open" | "running"))
                    {
                        return true;
                    }
                    !chat.messages.iter().any(|old| {
                        old.seq == m.seq
                            && key(&old.content) == key(&m.content)
                            && (old.content["status"] == "done" || (pending(m) && !pending(old)))
                    })
                });
                let completed = !older
                    && after > 0
                    && updates.iter().any(|m| {
                        m.kind == "confirmation"
                            && m.content["target"] == "run"
                            && m.content["status"] == "done"
                            && !chat.messages.iter().any(|old| old.seq == m.seq && old.content["status"] == "done")
                    });
                merge_messages(&mut chat.messages, updates);
                chat.composer.keep_closed_replies(&chat.messages, cx);
                if older {
                    chat.anchor_history(before);
                }
                this.ensure_chat_files(cx);
                if (writes.is_some() || rewound || completed) && !this.failed {
                    if let Some(writes) = writes {
                        this.agent_frame_writes(writes.frames);
                        if let Some((id, added)) = writes.cut
                            && (added || !this.cut.open())
                        {
                            this.request_cut(id, cx);
                        }
                    }
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 空对话的四条建议，点击后写入输入框
    fn openings(&self, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        [
            ("breakdown", "agent-script", "desktop.canvas.chat.breakdown"),
            ("extract", "cube", "desktop.canvas.chat.extract"),
            ("style", "palette", "desktop.canvas.chat.style"),
            ("storyboard", "clapper", "desktop.canvas.chat.storyboard"),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (id, glyph, label))| {
            let text = t(label);

            crate::ui::motion::enter(
                ("canvas-chat-opening", index),
                index + 1,
                div()
                    .id(SharedString::from(format!("canvas-chat-opening-{id}")))
                    .h_flex()
                    .items_center()
                    .h(px(36.))
                    .px(px(12.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .t_body()
                    .cursor_pointer()
                    .hover(|item| item.bg(p.surface_hover))
                    .active(|item| item.bg(p.surface_pressed))
                    .child(icon(glyph, 20, p.tertiary))
                    .child(text.clone())
                    .child(icon("suggestion", 20, p.tertiary))
                    .on_click(cx.listener(move |this, _, window, cx| this.draft_opening(&text, window, cx))),
            )
            .into_any_element()
        })
        .collect()
    }

    fn draft_opening(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.assistant.composer.input.clone().filter(|_| !self.assistant.saving) else { return };
        editor.update(cx, |editor, cx| {
            editor.set_value(text.to_owned(), window, cx);
            editor.set_cursor_position(
                gpui_kit::component::input::Position { line: 0, character: text.encode_utf16().count() as u32 },
                window,
                cx,
            );
            editor.focus(window, cx);
        });
        cx.notify();
    }

    pub(super) fn assistant_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.init_assistant(window, cx);
        self.finish_locate(cx);
        self.assistant.sync_log();
        let p = cx.theme();
        let state = &self.assistant;
        let width = self.chat_panel_width(window);
        let grip = self.chat_grip(width, cx);
        let title =
            state.session().filter(|session| !session.title.is_empty()).map_or_else(|| t("desktop.canvas.chat.title"), session_title);
        let unread = !state.activity.unread.is_empty();
        let history = if unread { "canvasAgent.activity.sessions" } else { "agent.chat.sessions" };
        let docked = state.docked();
        let action = |id: &'static str, glyph: &str, tip: String, on: bool| {
            div()
                .id(id)
                .relative()
                .size(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .when(on, |button| button.bg(p.surface_hover))
                .hover(|button| button.bg(p.surface_hover))
                .active(|button| button.bg(p.surface_pressed))
                .child(icon(glyph, 20, if on { p.primary } else { p.secondary }))
                .tooltip(tooltip::text(tip))
        };
        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
            this.assistant.menu = !this.assistant.menu;
            if this.assistant.menu {
                this.read_conversations(cx);
            }
            cx.notify();
        });
        let toggle = Rc::new(toggle);
        let open = toggle.clone();
        let mut panel = div()
            .id("canvas-assistant")
            .relative()
            .size_full()
            .v_flex()
            .rounded(px(20.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .when(!docked, |panel| panel.shadow(p.rail()))
            .text_color(p.primary)
            .occlude()
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                this.attach_files(Some(paths.paths().to_vec()), cx);
            }))
            .on_scroll(cx.listener(|_, _, _, cx| {
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .flex_none()
                    .h(px(59.))
                    .px(px(11.))
                    .gap(px(8.))
                    .child(
                        div().flex_1().min_w_0().h_flex().child(
                            div()
                                .id("canvas-chat-title")
                                .h_flex()
                                .items_center()
                                .min_w_0()
                                .h(px(36.))
                                .px(px(8.))
                                .gap(px(8.))
                                .rounded(px(6.))
                                .cursor_pointer()
                                .hover(|title| title.bg(p.surface_hover))
                                .child(div().min_w_0().truncate().t_heading().child(title))
                                .child(icon("chevron-down", 16, p.primary))
                                .on_click(move |event, window, cx| open(event, window, cx)),
                        ),
                    )
                    .child(
                        action("canvas-chat-add", "chat-plus", t("agent.chat.newSession"), false)
                            .on_click(cx.listener(|this, _, window, cx| this.assistant_action(ChatAction::Create, window, cx))),
                    )
                    .child(
                        action("canvas-chat-menu", "history", t(history), state.menu)
                            .when(unread, |d| d.child(div().absolute().top(px(6.)).right(px(6.)).size(px(6.)).rounded_full().bg(p.accent)))
                            .on_click(move |event, window, cx| toggle(event, window, cx)),
                    )
                    .child(
                        action(
                            "canvas-chat-dock",
                            "panel-right",
                            t(if docked { "desktop.canvas.chat.float" } else { "desktop.canvas.chat.dock" }),
                            docked,
                        )
                        .on_click(cx.listener(|this, _, _, cx| this.dock_assistant(cx))),
                    )
                    .child(action("canvas-chat-hide", "minus", t("agent.chat.collapse"), false).on_click(cx.listener(
                        |this, _, window, cx| {
                            this.toggle_assistant(cx);
                            this.focus.focus(window, cx);
                        },
                    ))),
            );
        let limited = state.activity.limited();
        if state.failed || limited || (state.menu && state.activity.list_failed) {
            panel = panel.child(
                div()
                    .h_flex()
                    .items_center()
                    .p(px(12.))
                    .gap(px(8.))
                    .child(div().flex_1().t_caption().text_color(p.warning).child(t(if limited {
                        "canvasAgent.activity.wait"
                    } else {
                        "canvas.chat.loadFailed"
                    })))
                    .child(button::outline("canvas-chat-retry", t("common.retry")).small().disabled(limited).on_click(cx.listener(
                        |this, _, _, cx| {
                            if this.assistant.menu || this.assistant.current.is_empty() {
                                this.read_conversations(cx);
                            } else {
                                this.poll_assistant(false, cx);
                            }
                        },
                    ))),
            );
        }
        if state.menu {
            return panel.child(self.conversations(cx)).child(grip).into_any_element();
        }
        panel = panel.children(self.saved_drafts(cx));
        let running = state.busy();
        if !state.reading {
            state.scroll.scroll_to_bottom();
        }
        let mut list = div()
            .id("canvas-chat-log")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&state.scroll)
            .px(px(14.))
            .pb(px(8.))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                let delta = f32::from(event.delta.pixel_delta(px(20.)).y);
                let scroll = &this.assistant.scroll;
                this.assistant.reading = delta > 0. || f32::from(scroll.max_offset().y + scroll.offset().y) + delta > 32.;
                if delta > 0. && f32::from(scroll.offset().y) + delta >= -2. && !this.assistant.failed {
                    this.poll_assistant(true, cx);
                }
                cx.notify();
            }));
        if state.before > 0 {
            list = list.child(
                button::outline("canvas-chat-older", t("common.more"))
                    .small()
                    .busy(state.older)
                    .on_click(cx.listener(|this, _, _, cx| this.poll_assistant(true, cx))),
            );
        }
        if state.messages.is_empty() && !state.loading && !state.failed && !limited {
            list = list.child(
                div()
                    .size_full()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .pt(px(38.))
                    .child(
                        img(if p.dark { "illustrations/quill-dark.webp" } else { "illustrations/quill-light.webp" }).w(px(72.)).h(px(70.)),
                    )
                    .child(div().mt(px(15.)).t_display().text_center().child(t("desktop.canvas.chat.start")))
                    .child(div().mt(px(24.)).v_flex().items_center().gap(px(8.)).children(self.openings(p, cx))),
            );
        }
        for row in timeline::rows(&state.history()) {
            list = list.child(self.chat_row(row, p, cx));
        }
        if let Some(session) = state.session().filter(|s| s.busy()) {
            list = list.child(state.working_row(session, p));
        }
        let log = div().relative().flex_1().min_h_0().v_flex().child(list).children(self.pinned_message(p, cx));
        panel = panel.child(log).children(self.chat_files_notice(p, cx));
        if state.reading_history() {
            panel = panel.child(div().h_flex().justify_center().child(
                button::outline("assistant-latest", t("agent.chat.jumpToLatest")).small().on_click(cx.listener(|this, _, _, cx| {
                    this.assistant.reading = false;
                    cx.notify();
                })),
            ));
        }
        let pending = state.messages.iter().filter(|m| pending(m)).collect::<Vec<_>>();
        if !pending.is_empty() {
            panel = panel.child(
                div()
                    .id("assistant-pending")
                    .flex_none()
                    .px(px(12.))
                    .max_h(px((self.size.1 * 0.45).max(100.)))
                    .overflow_y_scroll()
                    .children(pending.into_iter().map(|message| self.assistant_card(message, p, cx))),
            );
        }
        if let Some(editor) = &state.composer.input {
            panel = panel.child(self.assistant_composer(editor, running, p, cx));
        }
        if self.client(cx).is_com() {
            panel = panel.child(ai_label::assistant(p).mt(px(-4.)).mb(px(12.)));
        }
        panel
            .child(grip)
            .children(self.assistant_models_popup(window, cx))
            .children(self.assistant_skills_popup(window, cx))
            .children(self.send_key_popup(window, cx))
            .into_any_element()
    }
}

fn session_title(session: &Session) -> String {
    if session.title.is_empty() { t("agent.chat.sessionTitle") } else { session.title.clone() }
}

enum ChatAction {
    Create,
    Restore(String),
    Send(Box<MessageInput>, Vec<crate::store::chat::Attached>, Option<u64>),
    Continue,
    Stop(context::Turn),
    Delete(Session),
    Answer(String, BTreeMap<String, Vec<String>>, Vec<String>),
    Rename(Session, String),
    Decline(String, String),
    Open(String),
}

enum ChatReply {
    Session(Session),
    Sent(Option<Session>, Result<Message, Error>),
    Deleted,
    Changed(Option<Vec<Session>>),
    Card(String, Value),
}

fn pending(message: &Message) -> bool {
    message.content["status"] == "open"
        && (message.kind == "question"
            || (message.kind == "confirmation" && matches!(message.content["target"].as_str(), Some("run" | "refine"))))
}

fn in_log(message: &Message) -> bool {
    message.content["edit"] != true
        && ((message.role != "event" && message.kind != "event") || !crate::chat::text::event_covered(message.text().unwrap_or_default()))
}

fn step(session: &Session) -> String {
    match session.step.as_str() {
        "reading" | "planning" | "writing_script" => t(&format!("agent.steps.{}", session.step)),
        "editing_canvas" => t("canvasAgent.steps.editing_canvas"),
        _ => t("agent.steps.thinking"),
    }
}
