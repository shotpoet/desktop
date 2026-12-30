//! 对话栏的状态与云端动作：对话与消息的读取、发送、回退、重发、卡片回应与排队

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    sync::Arc,
    time::Duration,
};

use gpui_kit::*;
use serde::Serialize;
use shotpoet_core::{
    agent::{AgentSkill, Attachment, Message, MessageInput, PlanContent, PlanError, Session, TextContent},
    api::{Error, library::Upload, models::Model},
};

use super::{AppStore, StoreEvent};

mod catalog;
mod protection;
use crate::{
    chat::time::now_millis,
    i18n::{t, translate_server},
    images::{self, Thumb},
    theme::ThemeExt,
};
pub use protection::HistoryTarget;

/// 最近一页的消息数
pub const PAGE: u32 = 50;

#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Conversation {
    pub project: String,
    pub session: String,
}

impl Conversation {
    /// 删除项目时覆盖项目内所有对话和首次发送前的草稿
    pub fn covers(&self, other: &Self) -> bool {
        self.project == other.project && (self.session.is_empty() || self.session == other.session)
    }
}

/// 消息页前面可附带早期未结束的卡片，翻页从连续消息的起点开始
pub(crate) fn page_start(messages: &[Message], more: bool, limit: u32) -> i64 {
    if !more {
        return 0;
    }
    let index = messages.len().saturating_sub(limit as usize);
    messages.get(index).map_or(0, |m| m.seq)
}

/// 本机文件的格式与单个上限，合计不超过 40 MB，与后端一致
pub const MAX_TOTAL: usize = 40 << 20;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FileKind {
    Image,
    Video,
    Audio,
    Text,
}

impl FileKind {
    pub fn of(name: &str, mime: &str) -> Option<Self> {
        let lower = name.to_lowercase();

        if ["image/png", "image/jpeg", "image/webp"].contains(&mime)
            || [".png", ".jpg", ".jpeg", ".webp"].iter().any(|ext| lower.ends_with(ext))
        {
            Some(Self::Image)
        } else if ["video/mp4", "video/webm"].contains(&mime) || [".mp4", ".webm"].iter().any(|ext| lower.ends_with(ext)) {
            Some(Self::Video)
        } else if [".mp3", ".wav", ".ogg"].iter().any(|ext| lower.ends_with(ext)) {
            Some(Self::Audio)
        } else if [".txt", ".md"].iter().any(|ext| lower.ends_with(ext)) {
            Some(Self::Text)
        } else {
            None
        }
    }

    pub fn limit(self) -> usize {
        match self {
            Self::Image => 20 << 20,
            Self::Video | Self::Audio => 30 << 20,
            Self::Text => 1 << 20,
        }
    }

    pub fn mime(name: &str) -> String {
        let lower = name.to_lowercase();
        let found = [
            (".png", "image/png"),
            (".jpg", "image/jpeg"),
            (".jpeg", "image/jpeg"),
            (".webp", "image/webp"),
            (".mp4", "video/mp4"),
            (".webm", "video/webm"),
            (".mp3", "audio/mpeg"),
            (".wav", "audio/wav"),
            (".ogg", "audio/ogg"),
            (".txt", "text/plain"),
            (".md", "text/markdown"),
        ];

        found.iter().find(|(ext, _)| lower.ends_with(ext)).map_or("application/octet-stream", |(_, mime)| mime).to_owned()
    }
}

/// 输入框上方的本机文件：图片带解码后的预览，其余只显示图标与文件名
#[derive(Clone)]
pub struct Attached {
    pub id: u64,
    pub name: String,
    pub kind: FileKind,
    pub data: Arc<Vec<u8>>,
    pub image: Option<Arc<Image>>,
}

/// 输入框内容的快照：文字与其中的引用（字节范围、标识与名称）、本机文件与技能，发送失败或排队后编辑时放回输入框
#[derive(Clone, Default)]
pub struct Draft {
    pub text: String,
    pub tokens: Vec<(std::ops::Range<usize>, String, String)>,
    pub files: Vec<Attached>,
    pub skill: Option<String>,
    pub selection: super::Selection,
}

/// 排队的消息：Agent 工作时选择排队的消息，会话空闲后依次发出
#[derive(Clone)]
pub struct Queued {
    pub id: u64,
    pub input: MessageInput,
    pub draft: Draft,
}

/// 乐观插入的用户消息：请求成功后换成服务端的消息
#[derive(Clone)]
pub struct LocalMessage {
    pub id: u64,
    pub message: Message,
}

/// Agent 运行中发出的用户消息：记下它们的序号与发出时会话的状态和步骤，状态或步骤变化后不再标「下一步读取」
#[derive(Clone)]
pub struct ReadNext {
    pub seqs: Vec<i64>,
    pub status: String,
    pub step: String,
}

#[derive(Clone)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub ok: bool,
}

/// 对话栏的状态，放在 `AppStore::chat`
#[derive(Default)]
pub struct ChatState {
    history: History,
    pub loading_older: bool,
    pub local: Vec<LocalMessage>,
    /// 服务端消息序号到乐观消息条目键的对应，替换后元素原位保留
    pub aliases: HashMap<i64, String>,
    pub skills: Option<Vec<AgentSkill>>,
    skills_loading: bool,
    pub models: Vec<Model>,
    /// 账户启用了自带渠道的产品模型与启用的自定义模型
    pub own_models: HashSet<String>,
    models_loading: bool,
    pub library: Vec<Upload>,
    library_loading: bool,
    pub read_next: HashMap<String, ReadNext>,
    turn_starts: RefCell<HashMap<String, i64>>,
    pub queues: HashMap<String, Vec<Queued>>,
    queue_projects: HashMap<String, String>,
    pub(super) catalog_version: Option<i64>,
    removed: HashSet<Conversation>,
    creating: HashSet<String>,
    pending: usize,
    pub(crate) file_reads: usize,
    dispatching: HashSet<String>,
    /// 正在汇总批注的项目，以及已送达但尚未从项目移除的批注
    pub(super) note_requests: HashSet<String>,
    pub(super) delivered_notes: HashSet<(String, String)>,
    stalled: HashSet<String>,
    pub toasts: Vec<Toast>,
    seq: u64,
    /// 回退、编辑重发等请求进行中
    pub busy: bool,
    /// 本机文件随消息发出时的预览，键为乐观消息的文件占位名
    pub previews: HashMap<String, Option<Arc<Image>>>,
    /// 停止请求进行中
    stopping: bool,
}

#[derive(Default)]
struct History {
    before: i64,
    after: i64,
    rewinds: Option<i64>,
}

impl ChatState {
    pub(crate) fn loaded(&self) -> bool {
        self.history.rewinds.is_some()
    }

    pub(crate) fn creating(&self, project: &str) -> bool {
        self.creating.contains(project)
    }

    pub(crate) fn before(&self) -> i64 {
        self.history.before
    }

    fn next_id(&mut self) -> u64 {
        self.seq += 1;

        self.seq
    }

    pub(super) fn pause_queues(&mut self) {
        self.stalled.extend(self.queues.keys().cloned());
    }

    pub(super) fn sending(&self) -> bool {
        self.pending != 0 || self.file_reads != 0 || !self.local.is_empty() || !self.dispatching.is_empty()
    }

    /// 排进队列：重新排队后允许再次自动发出
    pub fn queue_push(&mut self, session: &str, item: Queued) {
        self.stalled.remove(session);
        self.queues.entry(session.to_owned()).or_default().push(item);
    }

    pub fn queue_remove(&mut self, session: &str, id: u64) -> Option<Queued> {
        let items = self.queues.get_mut(session)?;
        let index = items.iter().position(|item| item.id == id)?;

        Some(items.remove(index))
    }

    pub fn queue_take_first(&mut self, session: &str) -> Option<Queued> {
        self.queues.get_mut(session).filter(|items| !items.is_empty()).map(|items| items.remove(0))
    }

    /// 发送失败：放回队首，队列没有变化时不再自动发出
    pub fn queue_requeue(&mut self, session: &str, item: Queued) {
        self.stalled.insert(session.to_owned());
        self.queues.entry(session.to_owned()).or_default().insert(0, item);
    }

    /// 可以发出排队消息的对话：有排队消息，不在发送中、没有停住，且对话空闲
    pub fn queues_ready(&self, sessions: &[Session]) -> Vec<String> {
        let mut ready: Vec<String> = self
            .queues
            .iter()
            .filter(|(key, items)| {
                !items.is_empty()
                    && !self.dispatching.contains(*key)
                    && !self.stalled.contains(*key)
                    && sessions.iter().any(|session| &session.key == *key && session.status == "idle" && !session.pending)
            })
            .map(|(key, _)| key.clone())
            .collect();

        ready.sort();

        ready
    }
}

fn model_icon_key(model: &str, dark: bool) -> String {
    format!("model-icon:{model}:{dark}")
}

/// 单色的 SVG 图标把根元素的填充换成文字颜色；其余格式按文件头识别
pub fn decode_model_icon(bytes: Vec<u8>, content_type: Option<&str>, mono: bool, color: &str) -> Option<Arc<Image>> {
    let is_svg = content_type.is_some_and(|value| value.contains("svg")) || bytes.starts_with(b"<svg") || bytes.starts_with(b"<?xml");

    if !is_svg {
        return images::decode(bytes, content_type);
    }

    let text = String::from_utf8(bytes).ok()?;
    let text = if mono { text.replacen("<svg", &format!("<svg fill=\"{color}\""), 1).replace("currentColor", color) } else { text };

    Some(Arc::new(Image::from_bytes(ImageFormat::Svg, text.into_bytes())))
}

/// 合并读到的消息：同一序号的换掉，没有的加入并按序号排列；返回是否有新消息
pub fn merge_messages(messages: &mut Vec<Message>, incoming: Vec<Message>) -> bool {
    let mut added = false;

    for message in incoming {
        match messages.iter_mut().find(|item| item.seq == message.seq) {
            Some(item) => *item = message,
            None => {
                messages.push(message);
                added = true;
            }
        }
    }

    messages.sort_by_key(|message| message.seq);

    added
}

/// 本机文件的校验失败原因
#[derive(Debug, PartialEq, Eq)]
pub enum AttachError {
    Unsupported,
    /// 超出上限，`mb` 为提示里的上限（MB）
    TooLarge {
        mb: usize,
    },
}

/// 校验一个要添加的本机文件：格式、单个上限、合计不超过 40 MB，文本文件合计同样不超过单个的上限
pub fn check_attachment(name: &str, size: usize, total: usize, texts: usize) -> Result<FileKind, AttachError> {
    let kind = FileKind::of(name, &FileKind::mime(name)).ok_or(AttachError::Unsupported)?;

    if size > kind.limit() || total + size > MAX_TOTAL || (kind == FileKind::Text && texts + size > FileKind::Text.limit()) {
        return Err(AttachError::TooLarge { mb: (if total + size > MAX_TOTAL { MAX_TOTAL } else { kind.limit() }) >> 20 });
    }

    Ok(kind)
}

/// 失败的原因：站点给出了原因时为译文，否则为 `fallback`
pub fn failure_text(error: &Error, fallback: &str) -> String {
    match error {
        Error::Server(message)
        | Error::Status { message, .. }
        | Error::RateLimited { message, .. }
        | Error::PaymentRequired { message }
            if !message.is_empty() =>
        {
            translate_server(message)
        }
        _ => fallback.to_owned(),
    }
}

/// 计划卡上的操作
pub enum PlanOp {
    Run { selected: Vec<String>, expected: i64 },
    Decline { reason: String },
    Model { item: String, model: String },
    Sound { item: String, sound: bool },
    Retry { item: String, model: Option<String>, expected: Option<i64> },
    Skip { item: String },
}

impl AppStore {
    pub fn chat_toast(&mut self, text: impl Into<String>, ok: bool, cx: &mut Context<Self>) {
        let id = self.chat.next_id();

        self.chat.toasts.push(Toast { id, text: text.into(), ok });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(3500)).await;
            let _ = this.update(cx, |this, cx| {
                this.chat.toasts.retain(|toast| toast.id != id);
                cx.notify();
            });
        })
        .detach();
    }

    // ---------- 对话 ----------

    pub(crate) fn conversation(&self) -> Option<Conversation> {
        self.board.as_ref()?;
        Some(Conversation {
            project: self.project.clone()?,
            session: self.session.as_ref().map(|item| item.key.clone()).unwrap_or_default(),
        })
    }

    pub(super) fn shift_conversation(&mut self, cx: &mut Context<Self>) {
        cx.emit(StoreEvent::ConversationChanged(Box::new(std::mem::take(&mut self.selection))));
    }

    pub(super) fn discard_conversation(&mut self, key: Conversation, cx: &mut Context<Self>) {
        self.chat.queue_projects.retain(|session, project| {
            if *project == key.project && (key.session.is_empty() || *session == key.session) {
                self.chat.queues.remove(session);
                self.chat.stalled.remove(session);
                return false;
            }
            true
        });
        self.chat.removed.insert(key.clone());
        cx.emit(StoreEvent::DiscardConversation(key));
    }

    pub fn create_session(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if self.chat.creating(&project) || self.agent_exit_pending() {
            return;
        }
        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_session(&project, "").await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(session)) => {
                        let key = session.key.clone();
                        if let Some(mut origin) = this.conversation().filter(|c| c.session.is_empty()) {
                            origin.session = key.clone();
                            cx.emit(StoreEvent::FirstConversation(origin));
                        }
                        this.sessions.retain(|item| item.key != key);
                        this.sessions.insert(0, session);
                        this.select_session(&key, cx);
                    }
                    Ok(Err(error)) => this.chat_toast(failure_text(&error, &t("agent.chat.createFailed")), false, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn reset_session(&mut self) {
        self.epoch += 1;
        self.session = None;
        self.reset_messages();
        self.chat.local.clear();
        self.chat.previews.clear();
        self.chat.busy = false;
        self.chat.stopping = false;
        self.follow = true;
    }

    pub fn select_session(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.sessions.iter().any(|item| item.key == key) {
            return;
        }
        self.shift_conversation(cx);
        self.reset_session();
        self.session = self.sessions.iter().find(|session| session.key == key).cloned();
        cx.notify();

        self.fetch(self.epoch, 0, cx);
    }

    pub fn rename_session(&mut self, key: &str, title: &str, cx: &mut Context<Self>) {
        let Some(old) = self.sessions.iter().find(|item| item.key == key).map(|item| item.title.clone()) else { return };
        let title = title.trim().to_owned();

        if title.is_empty() || title == old {
            return;
        }

        self.set_title(key, &title);
        cx.notify();

        let client = self.client.clone();
        let session = key.to_owned();
        let sent = title.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.rename_session(&session, &sent).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(next)) => {
                    this.set_title(&next.key, &next.title);
                    cx.notify();
                }
                Ok(Err(error)) => {
                    let key = title_key(&this.sessions, &old, &title);
                    if let Some(key) = key {
                        this.set_title(&key, &old);
                    }
                    this.chat_toast(failure_text(&error, &t("agent.chat.renameFailed")), false, cx);
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    fn set_title(&mut self, key: &str, title: &str) {
        for item in self.sessions.iter_mut().filter(|item| item.key == key) {
            item.title = title.to_owned();
        }

        if let Some(session) = self.session.as_mut().filter(|session| session.key == key) {
            session.title = title.to_owned();
        }
    }

    pub fn delete_session(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        if !self.sessions.iter().any(|item| item.key == key) {
            return;
        }
        let client = self.client.clone();
        let session = key.to_owned();

        cx.spawn(async move |this, cx| {
            let target = session.clone();
            let result = shotpoet_core::spawn(async move { client.delete_session(&target).await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(())) => {
                    this.sessions.retain(|item| item.key != session);

                    if this.session.as_ref().is_some_and(|item| item.key == session) {
                        match this.sessions.first().map(|item| item.key.clone()) {
                            Some(next) => this.select_session(&next, cx),
                            None => {
                                this.shift_conversation(cx);
                                this.reset_session();
                            }
                        }
                    }
                    this.discard_conversation(Conversation { project, session }, cx);
                    cx.notify();
                }
                Ok(Err(error)) => this.chat_toast(failure_text(&error, &t("agent.chat.deleteFailed")), false, cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };

        // 停止请求进行中时不再重复发送
        if self.chat.stopping {
            return;
        }
        let epoch = self.epoch;
        self.chat.stopping = true;

        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.stop_session(&session).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.chat.stopping = false;

                match result {
                    Ok(Ok(next)) => {
                        this.apply_session(next);
                        this.poke(cx);
                    }
                    Ok(Err(error)) => this.chat_toast(failure_text(&error, &t("agent.chat.stopFailed")), false, cx),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 用服务端给出的对话状态更新列表与当前对话
    pub fn apply_session(&mut self, next: Session) {
        if let Some(entry) = self.sessions.iter_mut().find(|item| item.key == next.key) {
            *entry = next.clone();
        }

        if self.session.as_ref().is_some_and(|session| session.key == next.key) {
            self.session = Some(next);
        }
    }

    // ---------- 消息 ----------

    fn reset_messages(&mut self) {
        self.messages.clear();
        self.chat.aliases.clear();
        self.chat.history = History::default();
        self.chat.loading_older = false;
        if let Some(session) = &self.session {
            self.chat.read_next.remove(&session.key);
        }
    }

    // 其他成员回退或替换消息后，同一序号可能对应另一条消息
    fn accept_page(&mut self, session: &Session, cx: &mut Context<Self>) -> bool {
        if self.session.as_ref().is_none_or(|current| current.key != session.key) {
            return false;
        }
        if self.chat.history.rewinds.is_some_and(|known| known != session.rewinds) {
            self.reset_messages();
            self.fetch(self.epoch, 0, cx);
            cx.notify();
            return false;
        }
        self.chat.history.rewinds = Some(session.rewinds);
        true
    }

    /// 读取消息并合并：`after` 为 0 时取最近一页，否则读取新消息与状态变化的卡片
    pub fn fetch(&mut self, epoch: u64, after: i64, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();
        let watched: Vec<i64> = self.messages.iter().filter(|message| message.card_open()).map(|message| message.seq).collect();
        // 单独收到的发送回执不能跳过期间由队友写入的消息
        let after = after.min(self.chat.history.after);
        let rewinds = self.chat.history.rewinds;
        let limit = if after == 0 { PAGE } else { 0 };
        let queued = self.queue_head(&session);

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.messages(&session, after, limit, &watched).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || this.chat.history.rewinds != rewinds || this.chat.history.after != after {
                    return;
                }

                match result {
                    Ok(Ok(page)) => {
                        if !this.accept_page(&page.session, cx) {
                            return;
                        }
                        if after == 0 {
                            this.chat.history.before = page_start(&page.messages, page.has_more, PAGE);
                        }
                        this.chat.history.after = page.messages.last().map_or(after, |m| after.max(m.seq));

                        let changed = merge_messages(&mut this.messages, page.messages);

                        let key = page.session.key.clone();
                        this.apply_session(page.session);
                        if let Some(id) = queued {
                            this.dispatch_queue(&key, id, cx);
                        }
                        this.error = None;

                        if changed && this.follow {
                            cx.emit(StoreEvent::ScrollToBottom);
                        }
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// 立即读取一次新消息与状态变化的卡片
    pub fn poke(&mut self, cx: &mut Context<Self>) {
        if self.session.is_none() {
            return;
        }

        let after = self.messages.last().map_or(0, |message| message.seq);
        let epoch = self.epoch;

        self.fetch(epoch, after, cx);
    }

    /// 从头重新读取当前对话的消息
    pub fn reload_messages(&mut self, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;

        self.reset_messages();
        cx.notify();

        self.fetch(epoch, 0, cx);
    }

    /// 向上翻页，读取连续消息之前的一页
    pub fn load_older(&mut self, cx: &mut Context<Self>) {
        if self.chat.history.before == 0 || self.chat.loading_older {
            return;
        }

        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let first = self.chat.history.before;
        let rewinds = self.chat.history.rewinds;
        let client = self.client.clone();
        let epoch = self.epoch;

        self.chat.loading_older = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.messages_before(&session, first, PAGE).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch || this.chat.history.rewinds != rewinds || this.chat.history.before != first {
                    return;
                }
                this.chat.loading_older = false;

                match result {
                    Ok(Ok(page)) => {
                        if !this.accept_page(&page.session, cx) {
                            return;
                        }
                        this.chat.history.before = page_start(&page.messages, page.has_more, PAGE);
                        merge_messages(&mut this.messages, page.messages);
                        cx.emit(StoreEvent::OlderLoaded);
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// 定时刷新当前对话：工作中每 1.5 秒一次，空闲时每 5 秒一次；顺带发出排队的消息
    pub fn poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let busy = this.update(cx, |this, _| this.session.as_ref().is_some_and(Session::busy)).unwrap_or(false);
                cx.background_executor().timer(Duration::from_millis(if busy { 1500 } else { 5000 })).await;

                let alive = this.update(cx, |this, cx| {
                    if !this.agent_available() {
                        return;
                    }
                    this.poke(cx);
                    this.check_board(cx);
                    this.watch_queues(cx);
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 仅在发起状态查询前就位于队首的消息可以自动发出
    fn queue_head(&self, key: &str) -> Option<u64> {
        if self.chat.busy
            || self.chat.dispatching.contains(key)
            || self.chat.stalled.contains(key)
            || self.chat.queue_projects.get(key) != self.project.as_ref()
            || !self.sessions.iter().any(|s| s.key == key)
        {
            return None;
        }
        self.chat.queues.get(key)?.first().map(|item| item.id)
    }

    /// 同一项目里其他会话也要等到成功读回空闲状态，读取失败时保留队列
    fn watch_queues(&mut self, cx: &mut Context<Self>) {
        let current = self.session.as_ref().map(|session| session.key.as_str());
        let epoch = self.epoch;
        for key in self.chat.queues.keys().filter(|k| Some(k.as_str()) != current) {
            let Some(id) = self.queue_head(key) else { continue };
            let key = key.clone();
            let client = self.client.clone();
            cx.spawn(async move |this, cx| {
                let target = key.clone();
                let result = shotpoet_core::spawn(async move { client.messages(&target, i64::MAX / 2, 0, &[]).await }).await;
                let _ = this.update(cx, |this, cx| {
                    if this.epoch == epoch
                        && this.queue_head(&key) == Some(id)
                        && let Ok(Ok(page)) = result
                        && page.session.key == key
                    {
                        this.apply_session(page.session);
                        this.dispatch_queue(&key, id, cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn dispatch_queue(&mut self, key: &str, id: u64, cx: &mut Context<Self>) {
        if !self.agent_available()
            || self.acct.changing_team
            || self.agent_exit_pending()
            || self.queue_head(key) != Some(id)
            || !self.chat.queues_ready(&self.sessions).iter().any(|ready| ready == key)
        {
            return;
        }
        let Some(item) = self.chat.queue_take_first(key) else { return };
        self.chat.dispatching.insert(key.to_owned());
        self.deliver_to(Some(key.to_owned()), item.input.clone(), None, Some(item), None, cx);
    }

    /// 排进队列
    pub fn enqueue(&mut self, session: &str, input: MessageInput, draft: Draft, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        self.chat.queue_projects.insert(session.to_owned(), project);
        let id = self.chat.next_id();

        self.chat.queue_push(session, Queued { id, input, draft });
        cx.notify();
    }

    pub fn dequeue(&mut self, session: &str, id: u64, cx: &mut Context<Self>) -> Option<Queued> {
        if self.session.as_ref().is_none_or(|current| current.key != session)
            || self.chat.queue_projects.get(session) != self.project.as_ref()
            || self.agent_exit_pending()
        {
            return None;
        }
        let item = self.chat.queue_remove(session, id)?;

        cx.notify();

        Some(item)
    }

    /// 立即发出排队的一条（插话）
    pub fn send_queued_now(&mut self, session: &str, id: u64, cx: &mut Context<Self>) {
        if self.agent_available()
            && let Some(item) = self.dequeue(session, id, cx)
        {
            self.deliver_to(Some(session.to_owned()), item.input, Some(item.draft), None, None, cx);
        }
    }

    /// 发送一条纯文字消息（其他区域的「问 Agent」等入口使用）
    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }

        self.deliver(MessageInput { text, ..Default::default() }, None, cx);
    }

    /// 发送时先显示本地消息，失败的草稿归入原对话
    pub fn deliver(&mut self, input: MessageInput, draft: Option<Draft>, cx: &mut Context<Self>) {
        let target = self.session.as_ref().map(|session| session.key.clone());

        self.deliver_to(target, input, draft, None, None, cx);
    }

    pub(super) fn deliver_script_notes(&mut self, text: String, cx: &mut Context<Self>) -> futures::channel::oneshot::Receiver<()> {
        let (sent, receipt) = futures::channel::oneshot::channel();
        let target = self.session.as_ref().map(|session| session.key.clone());
        self.deliver_to(target, MessageInput { text, ..Default::default() }, None, None, Some(sent), cx);
        receipt
    }

    fn deliver_to(
        &mut self,
        target: Option<String>,
        input: MessageInput,
        draft: Option<Draft>,
        requeue: Option<Queued>,
        receipt: Option<futures::channel::oneshot::Sender<()>>,
        cx: &mut Context<Self>,
    ) {
        let mut origin = Conversation { project: self.project.clone().unwrap_or_default(), session: target.clone().unwrap_or_default() };
        let issue = self.mention_issue(&input);
        if !self.agent_available()
            || self.agent_exit_pending()
            || issue.is_some()
            || target.is_none() && self.chat.creating(&origin.project)
        {
            if let Some(draft) = draft {
                cx.emit(StoreEvent::SendFailed(origin, Box::new(draft)));
            }
            if let (Some(item), Some(key)) = (requeue, target) {
                self.chat.dispatching.remove(&key);
                self.chat.queue_requeue(&key, item);
            }
            if let Some(issue) = issue {
                self.chat_toast(issue, false, cx);
            }
            return;
        }
        let client = self.client.clone();
        let project = self.project.clone();
        let epoch = self.epoch;
        let id = self.chat.next_id();
        self.chat.pending += 1;
        if target.is_none() {
            self.chat.creating.insert(origin.project.clone());
        }
        let files =
            draft.as_ref().or_else(|| requeue.as_ref().map(|item| &item.draft)).map(|draft| draft.files.clone()).unwrap_or_default();

        let visible = target.as_deref() == self.session.as_ref().map(|session| session.key.as_str());
        let mut placeholders = Vec::new();
        if visible {
            for (index, file) in files.iter().enumerate() {
                let name = format!("local:{id}:{index}");
                self.chat.previews.insert(name.clone(), file.image.clone());
                placeholders.push(name);
            }

            let mut content = serde_json::json!({ "text": input.text, "local": true });
            if !input.mentions.is_empty() {
                content["mentions"] = serde_json::to_value(&input.mentions).unwrap_or_default();
            }
            if !input.scope.is_empty() {
                content["scope"] = serde_json::json!(input.scope);
            }
            if !placeholders.is_empty() {
                content["files"] = serde_json::json!(placeholders);
            }
            if !input.skill.is_empty() {
                let name = self
                    .chat
                    .skills
                    .as_ref()
                    .and_then(|skills| skills.iter().find(|skill| skill.key == input.skill))
                    .map(|skill| skill.name.clone())
                    .unwrap_or_default();
                content["skill"] = serde_json::json!({ "key": input.skill, "name": name });
            }
            if !input.results.is_empty() {
                content["results"] = serde_json::json!(input.results);
            }

            let last = self.messages.last().map_or(0, |message| message.seq);
            let message = Message { seq: last + 1, role: "user".into(), kind: "text".into(), created_at: String::new(), content };

            self.chat.local.push(LocalMessage { id, message });
            self.follow = true;
            cx.emit(StoreEvent::ScrollToBottom);
            cx.notify();
        }

        let status = target
            .as_ref()
            .and_then(|key| self.sessions.iter().find(|session| &session.key == key))
            .map(|session| (session.status.clone(), session.step.clone()));

        cx.spawn(async move |this, cx| {
            let destination = target.clone();
            let project_key = project.clone();
            let bounded = receipt.is_some();
            let result = shotpoet_core::spawn(async move {
                let post = async move {
                    let session = match destination {
                        Some(key) => key,
                        None => {
                            let project = project_key.ok_or_else(|| Error::Server(String::new()))?;
                            client.create_session(&project, "").await?.key
                        }
                    };
                    let attachments = files
                        .iter()
                        .map(|file| Attachment {
                            name: file.name.clone(),
                            mime: FileKind::mime(&file.name),
                            data: file.data.as_ref().clone(),
                        })
                        .collect();
                    let message = client.post_message(&session, &input, attachments).await;
                    Ok::<_, Error>((session, message))
                };
                if bounded {
                    tokio::time::timeout(Duration::from_secs(45), post).await.unwrap_or_else(|_| Err(Error::Server(String::new())))
                } else {
                    post.await
                }
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));

            let _ = this.update(cx, |this, cx| {
                this.chat.pending -= 1;
                if target.is_none() {
                    this.chat.creating.remove(&origin.project);
                }
                cx.notify();
                if requeue.is_some()
                    && let Some(key) = &target
                {
                    this.chat.dispatching.remove(key);
                }
                for name in placeholders {
                    this.chat.previews.remove(&name);
                }
                this.chat.local.retain(|local| local.id != id);

                if let Ok((session, _)) = &result {
                    origin.session = session.clone();
                }
                if this.chat.removed.iter().any(|key| key.covers(&origin)) {
                    return;
                }
                let active = visible && this.epoch == epoch;
                if target.is_none()
                    && let Ok((session, posted)) = &result
                {
                    cx.emit(StoreEvent::FirstConversation(origin.clone()));
                    if this.project == project {
                        if !this.sessions.iter().any(|item| item.key == *session) {
                            let created = Session {
                                key: session.clone(),
                                title: String::new(),
                                status: if posted.is_ok() { "running".into() } else { "idle".into() },
                                step: String::new(),
                                pending: false,
                                updated_at: String::new(),
                                rewinds: 0,
                                context: 0,
                            };
                            this.sessions.insert(0, created);
                        }
                        if active {
                            this.select_session(session, cx);
                        }
                    }
                }
                let (session, message) = match result.and_then(|(session, message)| message.map(|m| (session, m))) {
                    Ok(sent) => sent,
                    Err(error) => {
                        if matches!(error, Error::Status { status: 403 | 404, .. }) {
                            this.recheck_agent_access(cx);
                        }
                        if let (Some(item), Some(key)) = (requeue, target) {
                            this.chat.queue_requeue(&key, item);
                        }
                        if receipt.is_none() && this.conversation().as_ref() == Some(&origin) {
                            this.chat_toast(failure_text(&error, &t("agent.composer.sendFailed")), false, cx);
                        }
                        if let Some(draft) = draft {
                            cx.emit(StoreEvent::SendFailed(origin, Box::new(draft)));
                        }
                        return;
                    }
                };

                if let Some(sent) = receipt {
                    let _ = sent.send(());
                }
                if this.project != project || active && target.is_none() {
                    return;
                }

                let current = this.session.as_ref().is_some_and(|item| item.key == session);
                if current {
                    if active {
                        this.chat.aliases.insert(message.seq, format!("local-{id}"));
                    }
                    if !this.messages.iter().any(|item| item.seq == message.seq) {
                        this.messages.push(message.clone());
                        this.messages.sort_by_key(|item| item.seq);
                    }
                }

                let running = status.as_ref().is_some_and(|(status, _)| status == "running");
                if running {
                    if let Some((status, step)) = status {
                        let entry = this.chat.read_next.entry(session.clone()).or_insert_with(|| ReadNext {
                            seqs: Vec::new(),
                            status: status.clone(),
                            step: step.clone(),
                        });
                        if entry.status != status || entry.step != step {
                            *entry = ReadNext { seqs: Vec::new(), status, step };
                        }
                        entry.seqs.push(message.seq);
                    }
                } else if let Some(entry) = this.sessions.iter_mut().find(|item| item.key == session) {
                    entry.status = "running".into();
                    if let Some(current) = this.session.as_mut().filter(|item| item.key == session) {
                        current.status = "running".into();
                    }
                }

                if current {
                    this.chat_load_library(cx);
                    if active {
                        cx.emit(StoreEvent::ScrollToBottom);
                    }
                    this.poke(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 回退、重发与卡片操作只更新发起请求时的对话
    fn chat_action<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        request: impl Future<Output = T> + Send + 'static,
        apply: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) {
        if self.agent_exit_pending() {
            return;
        }
        let epoch = self.epoch;
        self.chat.busy = true;
        self.chat.pending += 1;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(request).await;
            let _ = this.update(cx, |this, cx| {
                this.chat.pending -= 1;
                cx.notify();
                if this.epoch != epoch {
                    return;
                }
                this.chat.busy = false;
                if let Ok(result) = result {
                    apply(this, result, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 回退到一条用户消息之前，它的内容放回输入框（`Restore` 事件）
    fn apply_rewind(&mut self, seq: i64, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();

        self.chat_action(cx, async move { client.rewind_session(&session, seq).await }, move |this, result, cx| match result {
            Ok(rewound) => {
                this.messages.retain(|message| message.seq < seq);
                this.apply_session(rewound.session);
                let content: TextContent = serde_json::from_value(rewound.message.content).unwrap_or_default();
                cx.emit(StoreEvent::Restore(Box::new(content)));
                this.reload_messages(cx);
                this.force_board(cx);
            }
            Err(error) => this.chat_toast(failure_text(&error, &t("agent.chat.rewindFailed")), false, cx),
        });
    }

    /// 替换一条用户消息重新发出：重试时原样，编辑后换成新的文字；一次请求完成回退与发送
    fn apply_replace(&mut self, seq: i64, text: Option<String>, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let Some(original) = self.messages.iter().find(|message| message.seq == seq) else { return };
        let content: TextContent = serde_json::from_value(original.content.clone()).unwrap_or_default();
        let input = MessageInput {
            text: text.unwrap_or_else(|| content.text.clone()),
            mentions: content.mentions.clone(),
            files: content.files.clone(),
            skill: content.skill.as_ref().map(|skill| skill.key.clone()).unwrap_or_default(),
            mode: content.mode.clone().unwrap_or_default(),
            scope: content.scope.clone().unwrap_or_default(),
            results: content.results.clone().unwrap_or_default(),
            replace: seq,
            ..MessageInput::default()
        };
        if let Some(issue) = self.mention_issue(&input) {
            self.chat_toast(issue, false, cx);
            return;
        }
        let client = self.client.clone();

        let submitted = input.text.clone();
        let target = session.clone();
        self.chat_action(cx, async move { client.post_message(&target, &input, Vec::new()).await }, move |this, result, cx| match result {
            Ok(_) => {
                this.messages.retain(|message| message.seq < seq);
                if let Some(entry) = this.sessions.iter_mut().find(|item| item.key == session) {
                    entry.status = "running".into();
                    entry.rewinds += 1;
                }
                if let Some(current) = this.session.as_mut().filter(|item| item.key == session) {
                    current.status = "running".into();
                }
                this.follow = true;
                this.reload_messages(cx);
                this.force_board(cx);
                cx.emit(StoreEvent::ReplaceDone(seq, submitted));
            }
            Err(error) => this.chat_toast(failure_text(&error, &t("agent.composer.sendFailed")), false, cx),
        });
    }

    /// 画布被回退或改动后重新读取工作台
    fn force_board(&mut self, cx: &mut Context<Self>) {
        self.check_board(cx);
    }

    // ---------- 卡片 ----------

    /// 用接口返回的新内容替换卡片消息：同一序号的消息整体换掉
    pub fn put_card<T: Serialize>(&mut self, seq: i64, content: &T) {
        if let (Some(message), Ok(value)) = (self.messages.iter_mut().find(|message| message.seq == seq), serde_json::to_value(content)) {
            message.content = value;
        }
    }

    /// 用接口返回的计划卡替换计划消息，按计划标识找
    pub fn put_plan(&mut self, content: &PlanContent) {
        if let (Some(message), Ok(value)) = (
            self.messages.iter_mut().find(|message| {
                message.kind == "plan" && message.content.get("key").and_then(|key| key.as_str()) == Some(content.key.as_str())
            }),
            serde_json::to_value(content),
        ) {
            message.content = value;
        }
    }

    /// 回答问答卡：`answers` 以题目的标识为键，`defaulted` 为按没有改动的预选项作答的题目
    pub fn answer_question(
        &mut self,
        seq: i64,
        card: String,
        answers: std::collections::BTreeMap<String, Vec<String>>,
        defaulted: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();
        self.chat_action(
            cx,
            async move { client.answer_question(&card, &answers, &defaulted).await },
            move |this, result, cx| match result {
                Ok(content) => {
                    this.put_card(seq, &content);
                    this.poke(cx);
                }
                Err(error) => this.chat_toast(failure_text(&error, &t("agent.cards.answerFailed")), false, cx),
            },
        );
    }

    /// 回应确认卡：确认，或要求修改并附原因
    pub fn respond_confirmation(&mut self, seq: i64, card: String, confirm: bool, reason: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.chat_action(
            cx,
            async move { client.respond_confirmation(&card, confirm, &reason).await },
            move |this, result, cx| match result {
                Ok(content) => {
                    this.put_card(seq, &content);
                    this.poke(cx);
                }
                Err(error) => this.chat_toast(failure_text(&error, &t("agent.cards.respondFailed")), false, cx),
            },
        );
    }

    /// 确认结果组卡里采用的媒体
    pub fn confirm_results(&mut self, seq: i64, card: String, adopted: Vec<String>, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.chat_action(cx, async move { client.confirm_results(&card, &adopted).await }, move |this, result, cx| match result {
            Ok(content) => {
                this.put_card(seq, &content);
                this.poke(cx);
                this.force_board(cx);
            }
            Err(error) => this.chat_toast(failure_text(&error, &t("agent.cards.adoptFailed")), false, cx),
        });
    }

    /// 计划卡上的操作：返回的计划卡替换原计划卡；积分重算不一致时换上服务端带回的计划卡，用户按新价格再点一次
    pub fn plan_action(&mut self, plan: String, op: PlanOp, fallback: &'static str, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.chat_action(
            cx,
            async move {
                match op {
                    PlanOp::Run { selected, expected } => client.run_plan(&plan, &selected, expected).await,
                    PlanOp::Decline { reason } => client.decline_plan(&plan, &reason).await,
                    PlanOp::Model { item, model } => client.change_plan_item_model(&plan, &item, &model).await,
                    PlanOp::Sound { item, sound } => client.change_plan_item_sound(&plan, &item, sound).await,
                    PlanOp::Retry { item, model, expected } => {
                        client.retry_plan_item(&plan, &item, model.as_deref(), expected).await.map(|retried| retried.plan)
                    }
                    PlanOp::Skip { item } => client.skip_plan_item(&plan, &item).await,
                }
            },
            move |this, result, cx| match result {
                Ok(content) => {
                    this.put_plan(&content);
                    this.poke(cx);
                }
                Err(PlanError::Changed { message, plan }) => {
                    this.put_plan(&plan);
                    let text = if message.is_empty() { t("agent.cards.planChanged") } else { translate_server(&message) };
                    this.chat_toast(text, false, cx);
                    cx.emit(StoreEvent::PlanChanged);
                }
                Err(PlanError::Api(error)) => this.chat_toast(failure_text(&error, &t(fallback)), false, cx),
            },
        );
    }

    /// 保存项目的图片与视频模型：先改本地，失败时还原并提示
    pub fn save_models(&mut self, patch: shotpoet_core::agent::ProjectPatch, cx: &mut Context<Self>) {
        let (Some(project), Some(board)) = (self.project.clone(), self.board.as_mut()) else { return };
        let before = (board.project.image_model.clone(), board.project.video_model.clone());

        if let Some(model) = &patch.image_model {
            board.project.image_model = model.clone();
        }
        if let Some(model) = &patch.video_model {
            board.project.video_model = model.clone();
        }
        cx.notify();

        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let target = project.clone();
            let result = shotpoet_core::spawn(async move { client.update_project(&target, &patch).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.project.as_ref() == Some(&project)
                    && let Ok(Err(error)) = result
                {
                    if let Some(board) = this.board.as_mut() {
                        board.project.image_model = before.0;
                        board.project.video_model = before.1;
                    }
                    this.chat_toast(failure_text(&error, &t("agent.workspace.settingsFailed")), false, cx);
                }
            });
        })
        .detach();
    }

    // ---------- 资料 ----------

    /// 启用的技能：第一次用到时读取一次，读取失败时下次用到再读
    pub fn load_skills(&mut self, cx: &mut Context<Self>) {
        if !self.agent_available() || self.chat.skills.is_some() || self.chat.skills_loading {
            return;
        }
        self.chat.skills_loading = true;

        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.skills().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.chat.skills_loading = false;
                if let Ok(Ok(skills)) = result {
                    this.chat.skills = Some(skills);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn skill_name(&self, key: &str) -> String {
        self.chat
            .skills
            .as_ref()
            .and_then(|skills| skills.iter().find(|skill| skill.key == key))
            .map(|skill| skill.name.clone())
            .unwrap_or_default()
    }

    /// 模型目录
    pub fn chat_load_models(&mut self, cx: &mut Context<Self>) {
        if !self.chat.models.is_empty() || self.chat.models_loading {
            return;
        }
        self.chat.models_loading = true;

        let client = self.client.clone();
        let owner = self.client.clone();

        cx.spawn(async move |this, cx| {
            let own = shotpoet_core::spawn(async move {
                let channels = owner.channels().await.unwrap_or_default();
                let own = owner.own_models().await.unwrap_or_default();

                channels
                    .into_iter()
                    .filter(|channel| channel.enabled)
                    .map(|channel| channel.model)
                    .chain(own.into_iter().filter(|model| model.enabled).map(|model| model.id))
                    .collect::<HashSet<String>>()
            });
            let result = shotpoet_core::spawn(async move { client.models().await }).await;
            let own = own.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                this.chat.models_loading = false;
                this.chat.own_models = own;
                if let Ok(Ok(models)) = result {
                    this.chat.models = models;
                    this.load_model_icons(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取各模型的厂商图标：单色图标按当前主题的文字颜色着色后缓存，彩色图标按原色
    fn load_model_icons(&mut self, cx: &mut Context<Self>) {
        let dark = cx.theme().dark;
        let color = format!(
            "#{:02X}{:02X}{:02X}",
            (cx.theme().primary.r * 255.) as u8,
            (cx.theme().primary.g * 255.) as u8,
            (cx.theme().primary.b * 255.) as u8
        );

        for model in self.chat.models.clone() {
            let Some(icon) = model.icon.clone() else { continue };
            let key = model_icon_key(&model.id, dark);

            if !self.images.claim(&key) {
                continue;
            }

            let client = self.client.clone();
            let id = model.id.clone();
            let url = icon.url.clone();
            let mono = icon.mono;
            let color = color.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move {
                    let token = url.split_once("key=").map(|(_, key)| key.split('&').next().unwrap_or_default().to_owned());

                    client.model_icon(&id, token.as_deref()).await
                })
                .await;
                let image = match result {
                    Ok(Ok((bytes, content_type))) => decode_model_icon(bytes, content_type.as_deref(), mono, &color),
                    _ => None,
                };

                let _ = this.update(cx, |this, cx| {
                    this.images.finish(&key, image);
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// 模型的厂商图标，没读到时为空（显示按类型的通用图标）
    pub fn model_icon(&self, model: &str, dark: bool) -> Option<Arc<Image>> {
        self.image(&model_icon_key(model, dark))
    }

    /// 资源库的上传文件：消息里的附件与资源库引用在这里，发出文件后重新读取
    pub fn chat_load_library(&mut self, cx: &mut Context<Self>) {
        if self.chat.library_loading {
            return;
        }
        self.chat.library_loading = true;

        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.uploads().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.chat.library_loading = false;
                if let Ok(Ok(uploads)) = result {
                    this.chat.library = uploads;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取一张站内预览图（已在读取或已读到时不重复读取）
    pub fn ensure_image(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.images.claim(path) {
            return;
        }

        let client = self.client.clone();
        let key = path.to_owned();
        let path = path.to_owned();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.bytes(&key).await }).await;
            let image = match result {
                Ok(Ok((bytes, content_type))) => images::decode(bytes, content_type.as_deref()),
                _ => None,
            };

            let _ = this.update(cx, |this, cx| {
                this.images.finish(&path, image);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn image(&self, path: &str) -> Option<Arc<Image>> {
        match self.images.get(path) {
            Some(Thumb::Ready(image)) => Some(image),
            _ => None,
        }
    }

    // ---------- 本轮用时与「下一步读取」 ----------

    /// 本轮开始的时间（毫秒时间戳）：第一次看到对话在工作时取最后一条用户消息或事件的时间（不早于 5 分钟前，也不晚于此刻），之后沿用到对话停下
    pub fn turn_start(&self, session: &Session) -> Option<i64> {
        let mut starts = self.chat.turn_starts.borrow_mut();

        if session.status != "running" {
            starts.remove(&session.key);
            return None;
        }

        if let Some(start) = starts.get(&session.key) {
            return Some(*start);
        }

        let now = now_millis();

        if self.messages.is_empty() {
            return Some(now);
        }

        let at = self
            .messages
            .iter()
            .rev()
            .find(|message| message.role == "user" || message.role == "event")
            .and_then(|message| crate::chat::time::parse_millis(&message.created_at));
        let start = at.map_or(now, |at| at.max(now - 5 * 60_000).min(now));

        starts.insert(session.key.clone(), start);

        Some(start)
    }

    /// 对话仍是发出时的状态与步骤时返回这些消息的序号，变化后为空
    pub fn read_next(&self) -> Vec<i64> {
        let Some(session) = self.session.as_ref() else { return Vec::new() };

        self.chat
            .read_next
            .get(&session.key)
            .filter(|entry| entry.status == session.status && entry.step == session.step)
            .map(|entry| entry.seqs.clone())
            .unwrap_or_default()
    }
}

fn title_key(sessions: &[Session], _old: &str, new: &str) -> Option<String> {
    sessions.iter().find(|item| item.title == new).map(|item| item.key.clone())
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;

    use super::*;

    fn message(seq: i64, text: &str) -> Message {
        Message { seq, role: "agent".into(), kind: "text".into(), created_at: String::new(), content: serde_json::json!({ "text": text }) }
    }

    fn session(key: &str, status: &str) -> Session {
        Session {
            key: key.into(),
            title: String::new(),
            status: status.into(),
            step: String::new(),
            pending: false,
            updated_at: String::new(),
            rewinds: 0,
            context: 0,
        }
    }

    fn queued(id: u64) -> Queued {
        Queued { id, input: MessageInput::default(), draft: Draft::default() }
    }

    #[test]
    fn merging_replaces_cards_and_pages_older_messages() {
        let mut messages = vec![message(3, "c"), message(4, "d")];

        // 更新已有的卡片：不算新消息
        assert!(!merge_messages(&mut messages, vec![message(4, "d2")]));
        assert_eq!(messages[1].text(), Some("d2"));

        // 新消息加在后面，向上翻页的消息按序号排在前面
        assert!(merge_messages(&mut messages, vec![message(5, "e"), message(1, "a"), message(2, "b")]));
        assert_eq!(messages.iter().map(|message| message.seq).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);

        // 重复读到同一页不会重复
        assert!(!merge_messages(&mut messages, vec![message(1, "a"), message(2, "b")]));
        assert_eq!(messages.len(), 5);
    }

    #[test]
    fn queue_sends_only_when_idle_and_stalls_after_failure() {
        let mut chat = ChatState::default();
        let sessions = [session("a", "idle"), session("b", "running"), session("c", "idle")];

        chat.queue_push("a", queued(1));
        chat.queue_push("a", queued(2));
        chat.queue_push("b", queued(3));

        // 工作中的对话不发，空闲且有排队的发
        assert_eq!(chat.queues_ready(&sessions), ["a"]);

        // 发出第一条，其余留着
        assert_eq!(chat.queue_take_first("a").map(|item| item.id), Some(1));
        assert_eq!(chat.queues["a"].len(), 1);

        // 发送失败：放回队首并停住，队列有新内容后才再发
        let first = queued(1);
        chat.queue_requeue("a", first);
        assert_eq!(chat.queues["a"].iter().map(|item| item.id).collect::<Vec<_>>(), [1, 2]);
        assert!(chat.queues_ready(&sessions).is_empty());
        chat.queue_push("a", queued(4));
        assert_eq!(chat.queues_ready(&sessions), ["a"]);

        // 移除排队的一条
        assert_eq!(chat.queue_remove("a", 2).map(|item| item.id), Some(2));
        assert!(chat.queue_remove("a", 99).is_none());

        // 发送中的对话不重复发
        chat.dispatching.insert("a".into());
        assert!(chat.queues_ready(&sessions).is_empty());
    }

    #[test]
    fn attachments_follow_format_and_size_limits() {
        assert_eq!(check_attachment("a.png", 1 << 20, 0, 0), Ok(FileKind::Image));
        assert_eq!(check_attachment("a.MP4", 5 << 20, 0, 0), Ok(FileKind::Video));
        assert_eq!(check_attachment("a.mp3", 1, 0, 0), Ok(FileKind::Audio));
        assert_eq!(check_attachment("a.gif", 1, 0, 0), Err(AttachError::Unsupported));
        assert_eq!(check_attachment("a.png", 21 << 20, 0, 0), Err(AttachError::TooLarge { mb: 20 }));
        assert_eq!(check_attachment("a.mp4", 31 << 20, 0, 0), Err(AttachError::TooLarge { mb: 30 }));
        // 合计不超过 40 MB
        assert_eq!(check_attachment("a.png", 10 << 20, 35 << 20, 0), Err(AttachError::TooLarge { mb: 40 }));
        // 文本文件合计不超过 1 MB
        assert_eq!(check_attachment("a.md", 600 << 10, 0, 600 << 10), Err(AttachError::TooLarge { mb: 1 }));
        assert_eq!(check_attachment("a.txt", 600 << 10, 0, 0), Ok(FileKind::Text));
    }

    #[test]
    fn card_contents_round_trip_through_messages() {
        use shotpoet_core::agent::{MessageContent, PlanContent, PlanItem};

        let plan = PlanContent {
            key: "p1".into(),
            status: "pending".into(),
            total: 24,
            items: vec![PlanItem { key: "i1".into(), credits: 24, depends_on: vec!["i0".into()], muted: true, ..PlanItem::default() }],
            ..PlanContent::default()
        };
        // 409 带回的计划卡写回消息后再按卡片读出，字段不丢
        let mut stored = message(1, "");
        stored.kind = "plan".into();
        stored.content = serde_json::to_value(&plan).unwrap();

        match stored.card().unwrap() {
            MessageContent::Plan(read) => assert_eq!(
                (read.key.as_str(), read.total, read.items[0].depends_on.clone(), read.items[0].muted),
                ("p1", 24, vec!["i0".to_owned()], true)
            ),
            other => panic!("{other:?}"),
        }
    }
}
