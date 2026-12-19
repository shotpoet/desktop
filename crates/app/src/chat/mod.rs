//! 对话栏：顶行（项目菜单、新建与切换对话）、对话流、等用户处理的卡片与输入框

use std::collections::HashMap;
use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Message, MessageContent, Session};

use crate::i18n::t;
use crate::store::{AppStore, StoreEvent};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

mod cards;
mod composer;
mod header;
mod list;
pub mod text;
pub mod time;
mod timeline;
mod visuals;
mod widgets;

use cards::CardUi;
use composer::{Composer, ComposerEvent, ResultsRef};
use widgets::{alpha, backdrop};

/// 对话栏宽度：320 到 560，默认 400
pub const MIN_WIDTH: f32 = 320.;
pub const MAX_WIDTH: f32 = 560.;
pub const DEFAULT_WIDTH: f32 = 400.;

/// 对话栏向外框与工作台发出的事件，外框订阅 `ChatPanel`（`cx.subscribe(&chat, ..)`）后处理
pub enum ChatEvent {
    /// 点击操作记录、剧本小卡或结果缩略图：定位到对应的对象，`kind` 为 `script`、`asset`、`shot`、`plan` 或 `node`，
    /// `key` 为对象标识（剧本为项目标识），`media` 为所点的镜头媒体或资产版本的标识
    Locate { kind: String, key: String, media: Option<String> },
    /// 项目菜单的操作
    Project(ProjectAction),
}

/// 项目名菜单里的操作，除 `Deleted` 外都只是用户的选择，由外框打开对应的窗口或页面
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProjectAction {
    /// 打开项目设置
    Settings,
    /// 打开偏好记忆
    Preferences,
    /// 打开导出中心
    Export,
    /// 回到全部项目
    AllProjects,
    /// 项目已删除（云端成功后发出），外框回到项目列表
    Deleted,
}

impl EventEmitter<ChatEvent> for ChatPanel {}

/// 弹出的菜单与它的位置
#[derive(Clone, PartialEq)]
pub enum Popup {
    Project,
    Sessions,
    /// 计划卡待执行项的模型菜单
    PlanModel(String),
    /// 结果卡失败项的更换模型菜单
    RetryModel(String),
}

/// 需要确认的操作
#[derive(Clone, PartialEq)]
pub enum Confirm {
    DeleteSession(String),
    DeleteProject,
    Rewind(i64),
}

pub enum RenameTarget {
    Session(String),
    Project,
}

pub struct Rename {
    pub target: RenameTarget,
    pub input: Entity<InputState>,
    pub settled: bool,
}

pub struct Editing {
    pub seq: i64,
    pub editor: Entity<TextareaState>,
}

pub struct ChatPanel {
    pub(crate) store: Entity<AppStore>,
    pub(crate) composer: Entity<Composer>,
    pub(crate) scroll: ScrollHandle,
    pub(crate) width: f32,
    pub(crate) popup: Option<(Popup, Point<Pixels>)>,
    pub(crate) rename: Option<Rename>,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) following: bool,
    pub(crate) behind: bool,
    pub(crate) pinned: Option<String>,
    pub(crate) editing: Option<Editing>,
    pub(crate) copied: Option<(String, std::time::Instant)>,
    pub(crate) folds: HashMap<String, bool>,
    pub(crate) cards: CardUi,
    /// 结果卡「要求修改」引用的卡：随下一条消息发出
    pub(crate) changes: Option<(String, String)>,
    /// 用户点了「输入消息」后输入框回来时的卡片标识，之后出现新的卡片再让位
    pub(crate) typing: String,
    pub(crate) last_session: Option<String>,
    pub(crate) resizing: Option<(f32, f32)>,
    /// 对话栏左上角在窗口中的位置（绘制时记录），弹出菜单据此定位
    pub(crate) origin: std::rc::Rc<std::cell::Cell<Point<Pixels>>>,
    /// 每次打开弹层加一，淡入动画按它重播
    pub(crate) popup_id: u64,
    /// 对话里在看着的时候新到的 Agent 文字，自上而下显现一次
    pub(crate) fresh: std::collections::HashSet<String>,
    pub(crate) known: Option<(String, std::collections::HashSet<String>)>,
    _subscriptions: Vec<Subscription>,
}

impl ChatPanel {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| Composer::new(store.clone(), window, cx));

        let subscriptions = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| match event {
                StoreEvent::ScrollToBottom => {
                    this.following = true;
                    cx.notify();
                }
                StoreEvent::OlderLoaded => cx.notify(),
                StoreEvent::ReplaceDone => this.editing = None,
                StoreEvent::PlanChanged => {
                    this.cards.reset_plan_overrides();
                    cx.notify();
                }
                _ => {
                    let _ = window;
                }
            }),
            cx.subscribe(&composer, |this, _, event: &ComposerEvent, cx| {
                match event {
                    ComposerEvent::ResultsRemoved => this.changes = None,
                    ComposerEvent::ResultsSent => this.sent_with_results(cx),
                }
                cx.notify();
            }),
        ];

        // 工作中每秒刷新一次本轮用时
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;

                let alive = this.update(cx, |this, cx| {
                    let running = this.store.read(cx).session.as_ref().is_some_and(|session| session.status == "running");
                    let expired = this.copied.as_ref().is_some_and(|(_, at)| at.elapsed() >= Duration::from_millis(1500));

                    if expired {
                        this.copied = None;
                    }
                    if running || expired {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            store,
            composer,
            scroll: ScrollHandle::new(),
            width: DEFAULT_WIDTH,
            popup: None,
            rename: None,
            confirm: None,
            following: true,
            behind: false,
            pinned: None,
            editing: None,
            copied: None,
            folds: HashMap::new(),
            cards: CardUi::default(),
            changes: None,
            typing: String::new(),
            last_session: None,
            resizing: None,
            origin: Default::default(),
            popup_id: 0,
            fresh: Default::default(),
            known: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| composer.focus(window, cx));
    }

    /// 带着结果卡的引用发出后，这张卡标为要求修改，回到对话流
    fn sent_with_results(&mut self, cx: &mut Context<Self>) {
        let Some((_, key)) = self.changes.take() else { return };

        self.store.update(cx, |store, _| {
            if let Some(message) = store.messages.iter_mut().find(|message| {
                message.kind == "results" && message.content.get("key").and_then(|value| value.as_str()) == Some(key.as_str())
            }) {
                message.content["status"] = serde_json::json!("changes");
            }
        });
    }

    pub(crate) fn locate(&mut self, kind: &str, key: &str, media: Option<String>, cx: &mut Context<Self>) {
        cx.emit(ChatEvent::Locate { kind: kind.to_owned(), key: key.to_owned(), media });
    }

    pub(crate) fn toggle_fold(&mut self, key: &str, default: bool) {
        let open = self.folds.get(key).copied().unwrap_or(default);

        self.folds.insert(key.to_owned(), !open);
    }

    pub(crate) fn is_open(&self, key: &str, default: bool) -> bool {
        self.folds.get(key).copied().unwrap_or(default)
    }

    /// 打开菜单：位置取点击处，再按菜单的对齐方式偏移
    pub(crate) fn open_popup(&mut self, popup: Popup, at: Point<Pixels>, cx: &mut Context<Self>) {
        self.popup = Some((popup, at));
        self.popup_id += 1;
        cx.notify();
    }

    pub(crate) fn close_popup(&mut self, cx: &mut Context<Self>) {
        if self.popup.take().is_some() {
            cx.notify();
        }
    }

    /// 新建单行输入框，聚焦并选中全部文字
    pub(crate) fn text_input(&self, value: &str, placeholder: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let value = value.to_owned();
        let placeholder = placeholder.to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));

        input.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
        });

        input
    }

    pub(crate) fn subscribe_input(
        &self,
        input: &Entity<InputState>,
        window: &mut Window,
        cx: &mut Context<Self>,
        on_event: impl Fn(&mut Self, &InputEvent, &mut Window, &mut Context<Self>) + 'static,
    ) {
        cx.subscribe_in(input, window, move |this, _, event: &InputEvent, window, cx| on_event(this, event, window, cx)).detach();
    }
}

/// 一条消息的带类型内容
pub(crate) fn typed(message: &Message) -> MessageContent {
    message.card().unwrap_or(MessageContent::Unknown(message.content.clone()))
}

/// 结果卡已被同一计划之后的结果卡接替（重试后）：只读，由新卡接着处理
pub(crate) fn results_superseded(message: &Message, messages: &[Message]) -> bool {
    let MessageContent::Results(content) = typed(message) else { return false };

    content.status == "superseded"
        || (content.status == "open"
            && messages.iter().any(|item| {
                item.kind == "results"
                    && item.seq > message.seq
                    && item.content.get("plan").and_then(|plan| plan.as_str()) == Some(content.plan.as_str())
            }))
}

/// 等用户处理的卡片，固定在输入框上方、不在对话流里：问答卡、确认卡与没有被接替的结果卡为 open，计划卡为待执行或执行中
pub(crate) fn card_pending(message: &Message, messages: &[Message]) -> bool {
    match typed(message) {
        MessageContent::Plan(plan) => plan.status == "pending" || plan.status == "running",
        MessageContent::Results(results) => results.status == "open" && !results_superseded(message, messages),
        MessageContent::Question(card) => card.status == "open",
        MessageContent::Confirmation(card) => card.status == "open" && card.target != "run",
        _ => false,
    }
}

pub(crate) fn session_title(session: &Session) -> String {
    if session.title.is_empty() { t("agent.chat.sessionTitle") } else { session.title.clone() }
}

impl Render for ChatPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let _ = self.resizing.map_or(self.width, |(_, current)| current);
        let (has_session, has_sessions) = {
            let store = self.store.read(cx);

            (store.session.is_some(), !store.sessions.is_empty())
        };

        // 对话被删除或不存在时切到第一条
        if !has_session && has_sessions {
            let first = self.store.read(cx).sessions.first().map(|session| session.key.clone());

            if let Some(key) = first {
                self.store.update(cx, |store, cx| store.select_session(&key, cx));
            }
        }

        let snap = self.snapshot(cx);
        let pending: Vec<usize> =
            snap.messages.iter().enumerate().filter(|(_, message)| card_pending(message, &snap.messages)).map(|(index, _)| index).collect();

        // 等用户决定的卡片（执行中的计划不算）：Agent 没在工作、也没有带着结果卡的引用要求修改时，卡片占据输入框的位置
        let deciding: Vec<i64> = pending
            .iter()
            .filter(|index| !matches!(typed(&snap.messages[**index]), MessageContent::Plan(plan) if plan.status == "running"))
            .map(|index| snap.messages[*index].seq)
            .collect();
        let decision_key = deciding.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        let running = snap.session.as_ref().is_some_and(|session| session.status == "running");
        let replaced = !running && !deciding.is_empty() && self.changes.is_none() && self.typing != decision_key;

        // 用户停止 Agent 后（其后只有画布编辑），输入框提示接下来做什么
        let interrupted = snap.session.as_ref().is_some_and(|session| session.status == "idle")
            && snap
                .messages
                .iter()
                .rev()
                .find(|message| !message.content.get("edit").and_then(|edit| edit.as_bool()).unwrap_or(false))
                .is_some_and(|message| {
                    message.role == "event"
                        && message.content.get("text").and_then(|text| text.as_str()) == Some("The user stopped the agent")
                });

        let results_ref = self
            .changes
            .as_ref()
            .filter(|(session, key)| {
                snap.session.as_ref().is_some_and(|current| &current.key == session)
                    && pending.iter().any(|index| {
                        snap.messages[*index].kind == "results"
                            && snap.messages[*index].content.get("key").and_then(|value| value.as_str()) == Some(key.as_str())
                    })
            })
            .map(|(_, key)| key.clone());
        let results_title = results_ref.as_ref().map(|key| self.results_title(&snap, key, cx));

        self.composer.update(cx, |composer, cx| {
            composer.set_running(running, cx);
            composer.set_placeholder(t(if interrupted { "agent.composer.next" } else { "agent.composer.placeholder" }), window, cx);
            composer.set_results(
                results_title.map(|(label, icon)| ResultsRef { key: results_ref.clone().unwrap_or_default(), label, icon }),
                cx,
            );
        });

        if self.changes.is_some() && results_ref.is_none() {
            self.changes = None;
        }

        if self.last_session != snap.session.as_ref().map(|session| session.key.clone()) {
            self.last_session = snap.session.as_ref().map(|session| session.key.clone());
            self.editing = None;
            self.following = true;
            self.popup = None;
        }

        let dock = self.render_dock(&snap, &pending, replaced, &decision_key, p, cx);
        let body = if has_session || has_sessions {
            self.render_list(&snap, p, window, cx).into_any_element()
        } else {
            self.render_starters(p, cx).into_any_element()
        };
        let _ = alpha;

        div()
            .id("chat-panel")
            .relative()
            .v_flex()
            .size_full()
            .bg(p.surface)
            .on_action(cx.listener(header::escape_cancel))
            .child({
                let origin = self.origin.clone();

                canvas(move |bounds, _, _| origin.set(bounds.origin), |_, _, _, _| {}).absolute().size_full()
            })
            .child(self.render_header(&snap, p, cx))
            .child(body)
            .child(div().id("chat-dock").v_flex().flex_none().gap(px(8.)).px(px(12.)).pb(px(12.)).child(dock))
            .when(self.popup.is_some(), |panel| panel.child(self.render_popup(&snap, p, cx)))
            .when_some(self.confirm.clone(), |panel, confirm| panel.child(self.render_confirm(confirm, p, cx)))
            .child(self.render_toasts(&snap, p))
    }
}

impl ChatPanel {
    /// 右缘 6 的拖宽区域：拖动期间只改显示宽度，松手后记下
    fn render_resize_handle(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.width;

        div()
            .id("chat-resize")
            .absolute()
            .top_0()
            .bottom_0()
            .right(px(-3.))
            .w(px(6.))
            .cursor_ew_resize()
            .on_drag(ResizeDrag, |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drag_move(cx.listener(move |this, event: &DragMoveEvent<ResizeDrag>, _, cx| {
                // 对话栏左缘在侧栏右侧，宽度取指针到左缘的距离
                let left = event.bounds.left();
                let target = (event.event.position.x - left).as_f32().clamp(MIN_WIDTH, MAX_WIDTH);

                this.resizing = Some((width, target));
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some((_, current)) = this.resizing.take() {
                        this.width = current;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some((_, current)) = this.resizing.take() {
                        this.width = current;
                        cx.notify();
                    }
                }),
            )
            .bg(if self.resizing.is_some() { alpha(p.accent, 0.2) } else { alpha(p.alpha1, 0.0) })
    }

    fn render_toasts(&self, snap: &Snap, p: Palette) -> impl IntoElement {
        div().absolute().bottom(px(96.)).left_0().right_0().v_flex().items_center().gap(px(8.)).children(snap.toasts.iter().map(|toast| {
            div()
                .max_w(px(360.))
                .px(px(16.))
                .py(px(8.))
                .rounded(px(12.))
                .bg(p.primary)
                .shadow(p.popover())
                .t_body()
                .text_color(p.inverse)
                .when(!toast.ok, |s| s.bg(p.primary))
                .child(toast.text.clone())
        }))
    }

    fn render_popup(&self, snap: &Snap, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((kind, at)) = self.popup.clone() else { return div().into_any_element() };
        let content = match &kind {
            Popup::Project => self.project_menu(p, cx).into_any_element(),
            Popup::Sessions => self.sessions_menu(snap, p, cx).into_any_element(),
            Popup::PlanModel(item) => self.plan_model_menu(snap, item, p, cx).into_any_element(),
            Popup::RetryModel(item) => self.retry_model_menu(snap, item, p, cx).into_any_element(),
        };
        let anchor = match kind {
            Popup::Sessions => Anchor::TopRight,
            _ => Anchor::TopLeft,
        };
        let this = cx.entity();

        div()
            .child(backdrop("popup-backdrop", move |_, cx| this.update(cx, |this, cx| this.close_popup(cx))))
            .child(
                deferred(
                    anchored()
                        .position(at)
                        .anchor(anchor)
                        .snap_to_window_with_margin(px(16.))
                        .child(widgets::fade_in(div().child(content), SharedString::from(format!("popup-{}", self.popup_id)))),
                )
                .with_priority(3),
            )
            .into_any_element()
    }

    fn render_confirm(&self, confirm: Confirm, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (title, text, ok) = match &confirm {
            Confirm::DeleteSession(key) => {
                let name = self.store.read(cx).sessions.iter().find(|session| &session.key == key).map(session_title).unwrap_or_default();

                (t("agent.chat.delete"), crate::i18n::t_with("agent.chat.deleteText", &[("name", name)]), t("common.delete"))
            }
            Confirm::DeleteProject => {
                let name = self.store.read(cx).board.as_ref().map(|board| board.project.name.clone()).unwrap_or_default();

                (
                    t("agent.workspace.deleteProject"),
                    crate::i18n::t_with("agent.workspace.deleteText", &[("name", name)]),
                    t("common.delete"),
                )
            }
            Confirm::Rewind(_) => (t("agent.chat.rewind"), t("agent.chat.rewindText"), t("agent.chat.rewindOk")),
        };

        let accept = confirm.clone();

        div()
            .id("confirm-dialog")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.overlay_image)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.confirm = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("confirm-box")
                    .w(px(360.))
                    .v_flex()
                    .p(px(32.))
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(p.dialog())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(div().t_title().text_color(p.primary).child(title))
                    .child(div().mt(px(12.)).t_body().text_color(p.secondary).child(text))
                    .child(
                        div()
                            .mt(px(32.))
                            .h_flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("confirm-cancel")
                                    .h(px(36.))
                                    .px(px(16.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(p.surface)
                                    .border_1()
                                    .border_color(p.border)
                                    .t_body()
                                    .text_color(p.primary)
                                    .cursor_pointer()
                                    .hover(|s| s.border_color(p.border_strong))
                                    .child(t("common.cancel"))
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.confirm = None;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("confirm-ok")
                                    .h(px(36.))
                                    .px(px(16.))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(if matches!(accept, Confirm::Rewind(_)) { p.warning } else { p.warning })
                                    .t_body_strong()
                                    .text_color(p.inverse)
                                    .cursor_pointer()
                                    .hover(|s| s.opacity(0.92))
                                    .child(ok)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let confirm = accept.clone();

                                        this.confirm = None;
                                        this.run_confirm(confirm, cx);
                                        cx.notify();
                                    })),
                            ),
                    ),
            )
    }

    fn run_confirm(&mut self, confirm: Confirm, cx: &mut Context<Self>) {
        match confirm {
            Confirm::DeleteSession(key) => self.store.update(cx, |store, cx| store.delete_session(&key, cx)),
            Confirm::Rewind(seq) => self.store.update(cx, |store, cx| store.rewind(seq, cx)),
            Confirm::DeleteProject => self.delete_project(cx),
        }
    }
}

#[derive(Clone)]
struct ResizeDrag;

impl Render for ResizeDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// 渲染一次用到的存储快照，避免渲染期间一直借用上下文
pub struct Snap {
    pub session: Option<Session>,
    pub sessions: Vec<Session>,
    pub project_name: String,
    /// 服务端消息，之后接着乐观插入的消息
    pub messages: Vec<Message>,
    pub local_from: usize,
    /// 条目键：乐观消息换成服务端消息后沿用原来的键
    pub aliases: HashMap<i64, String>,
    pub read_next: Vec<i64>,
    pub since: i64,
    pub busy: bool,
    pub has_more: bool,
    pub loading_older: bool,
    pub toasts: Vec<crate::store::chat::Toast>,
}

impl ChatPanel {
    fn snapshot(&self, cx: &App) -> Snap {
        let store = self.store.read(cx);
        let mut messages = store.messages.clone();
        let local_from = messages.len();

        messages.extend(store.chat.local.iter().map(|local| {
            let mut message = local.message.clone();
            message.content["entry"] = serde_json::json!(format!("local-{}", local.id));
            message
        }));

        Snap {
            session: store.session.clone(),
            sessions: store.sessions.clone(),
            project_name: store.board.as_ref().map(|board| board.project.name.clone()).unwrap_or_default(),
            messages,
            local_from,
            aliases: store.chat.aliases.clone(),
            read_next: store.read_next(),
            since: store.session.as_ref().and_then(|session| store.turn_start(session)).unwrap_or(0),
            busy: store.chat.busy,
            has_more: store.chat.has_more,
            loading_older: store.chat.loading_older,
            toasts: store.chat.toasts.clone(),
        }
    }

    /// 开场项：没有对话时对话流的位置
    fn render_starters(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        const STARTERS: [(&str, &str); 5] = [
            ("material", "upload"),
            ("script", "agent-script"),
            ("characters", "profile"),
            ("shots", "agent-storyboard"),
            ("episodes", "view-list"),
        ];

        div()
            .id("starters")
            .flex_1()
            .v_flex()
            .justify_center()
            .overflow_y_scroll()
            .px(px(12.))
            .child(div().mb(px(12.)).px(px(12.)).t_title().text_color(p.primary).child(t("agent.empty.title")))
            .children(STARTERS.into_iter().map(|(key, name)| {
                div()
                    .id(SharedString::from(format!("starter-{key}")))
                    .h(px(44.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .px(px(12.))
                    .rounded(px(12.))
                    .t_body()
                    .text_color(p.primary)
                    .cursor_pointer()
                    .hover(|s| s.bg(p.surface_hover))
                    .child(icon(name, 20, p.secondary))
                    .child(div().flex_1().min_w_0().truncate().child(t(&format!("agent.empty.{key}"))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let prompt = t(&format!("agent.empty.{key}Prompt"));

                        this.composer.update(cx, |composer, cx| composer.fill(&prompt, window, cx));
                    }))
            }))
    }
}
