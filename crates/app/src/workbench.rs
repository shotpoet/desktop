use std::{sync::Arc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::*;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;
use shotpoet_core::{
    agent::{Message, Project, Session, Workspace as Board},
    api::{Account, Client, Error},
    credentials::Store,
};
use shotpoet_local::{Chosen, Saver, TaskLoop, TaskStatus, Waiting, Workspace};
use shotpoet_runner::runner::Runner;

use crate::canvas::{self, Stage};
use crate::images::{self, Images};

/// 最近一页的消息数
const PAGE: u32 = 50;

/// 内容状态还会变化、需要按序号持续刷新的卡片种类
const LIVE_KINDS: [&str; 5] = ["todo", "plan", "question", "confirmation", "results"];

/// 本地任务：工作目录、认领循环与云端产物下载
struct Local {
    workspace: Arc<Workspace>,
    tasks: TaskLoop,
    saver: Saver,
}

pub struct Workbench {
    client: Arc<Client>,
    account: Account,
    sign_out: Box<dyn Fn(&mut App)>,
    projects: Vec<Project>,
    project: Option<String>,
    sessions: Vec<Session>,
    pub(crate) board: Option<Board>,
    pub(crate) edit: Option<String>,
    pub(crate) sources: std::collections::HashMap<String, shotpoet_editor::SourceInfo>,
    images: Images,
    stage: Stage,
    session: Option<Session>,
    messages: Vec<Message>,
    composer: Entity<TextareaState>,
    scroll: ScrollHandle,
    local: Option<Arc<Local>>,
    root: Option<std::path::PathBuf>,
    tasks: TaskStatus,
    /// 切换项目或对话时加一，丢弃之前发出的请求结果
    epoch: u64,
    follow: bool,
    error: Option<String>,
}

impl Workbench {
    pub fn new(client: Arc<Client>, account: Account, sign_out: impl Fn(&mut App) + 'static, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let composer = cx.new(|cx| TextareaState::new(window, cx).placeholder("输入消息"));

        let mut this = Self {
            client,
            account,
            sign_out: Box::new(sign_out),
            projects: Vec::new(),
            project: None,
            sessions: Vec::new(),
            board: None,
            edit: None,
            sources: std::collections::HashMap::new(),
            images: Images::default(),
            stage: Stage::Script,
            session: None,
            messages: Vec::new(),
            composer,
            scroll: ScrollHandle::new(),
            local: None,
            root: None,
            tasks: TaskStatus::default(),
            epoch: 0,
            follow: true,
            error: None,
        };

        this.load_projects(cx);
        this.poll(cx);
        this.start_local(cx);

        this
    }

    fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        self.error = Some(error.to_string());
        cx.notify();
    }

    /// 启动本地任务：认领循环、云端产物下载与工作目录，状态变化时刷新界面
    fn start_local(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let started = shotpoet_core::spawn(async move {
                let workspace = Arc::new(Workspace::open());
                let runner = Arc::new(Runner::new(env!("CARGO_PKG_VERSION")));
                let tasks = TaskLoop::start(client.clone(), Arc::new(Store::open()), runner, workspace.clone(), env!("CARGO_PKG_VERSION"));
                let saver = Saver::start(client, workspace.clone());
                let root = workspace.root().await.ok().flatten();

                (Arc::new(Local { workspace, tasks, saver }), root)
            })
            .await;

            let Ok((local, root)) = started else { return };
            let mut status = local.tasks.subscribe();
            let _ = this.update(cx, |this, cx| {
                this.root = root;
                this.tasks = status.borrow().clone();
                this.local = Some(local);
                cx.notify();
            });

            while status.changed().await.is_ok() {
                let current = status.borrow().clone();
                if this.update(cx, |this, cx| {
                    this.tasks = current;
                    cx.notify();
                })
                .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// 选择工作目录：有本地任务在执行时不更换
    fn choose_root(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("选择".into()) });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };

            let target = local.clone();
            let result = shotpoet_core::spawn(async move {
                let busy = target.tasks.busy();
                let chosen = target.workspace.choose(path, busy).await;
                if matches!(chosen, Ok(Chosen::Root(_))) {
                    target.tasks.claim_now();
                    target.saver.now();
                }

                chosen
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(Chosen::Root(root))) => this.root = Some(root),
                    Ok(Ok(Chosen::Busy)) => this.error = Some("有本地任务在执行，暂时不能更换目录".to_owned()),
                    Ok(Err(error)) => this.error = Some(error.to_string()),
                    Err(_) => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_projects(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.projects().await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(projects)) => {
                    this.projects = projects;
                    cx.notify();
                }
                Ok(Err(error)) => this.fail(&error, cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn create_project(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.create_project("").await }).await;
            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(project)) => {
                    let key = project.key.clone();
                    this.projects.insert(0, project);
                    this.select_project(&key, cx);
                }
                Ok(Err(error)) => this.fail(&error, cx),
                Err(_) => {}
            });
        })
        .detach();
    }

    fn select_project(&mut self, key: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.project = Some(key.to_owned());
        self.sessions.clear();
        self.board = None;
        self.session = None;
        self.messages.clear();
        cx.notify();

        let client = self.client.clone();
        let project = key.to_owned();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.workspace(&project).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(board)) => {
                        let sessions = board.sessions.clone();
                        this.board = Some(board);
                        this.rebuild_sources();
                        this.prefetch(cx);
                        let first = sessions.first().map(|session| session.key.clone());
                        this.sessions = sessions;
                        match first {
                            Some(key) => this.select_session(&key, cx),
                            None => cx.notify(),
                        }
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn create_session(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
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
                        this.sessions.insert(0, session);
                        this.select_session(&key, cx);
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn select_session(&mut self, key: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.session = self.sessions.iter().find(|session| session.key == key).cloned();
        self.messages.clear();
        self.follow = true;
        cx.notify();

        self.fetch(epoch, 0, cx);
    }

    /// 读取消息并合并：`after` 为 0 时取最近一页，否则读取新消息与状态变化的卡片
    fn fetch(&mut self, epoch: u64, after: i64, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();
        let watched: Vec<i64> = self.messages.iter().filter(|message| LIVE_KINDS.contains(&message.kind.as_str())).map(|message| message.seq).collect();
        let limit = if after == 0 { PAGE } else { 0 };

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.messages(&session, after, limit, &watched).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(page)) => {
                        let changed = !page.messages.is_empty();
                        for message in page.messages {
                            match this.messages.iter_mut().find(|item| item.seq == message.seq) {
                                Some(item) => *item = message,
                                None => this.messages.push(message),
                            }
                        }
                        this.messages.sort_by_key(|message| message.seq);

                        if let Some(entry) = this.sessions.iter_mut().find(|item| item.key == page.session.key) {
                            *entry = page.session.clone();
                        }
                        this.session = Some(page.session);
                        this.error = None;

                        if changed && this.follow {
                            this.scroll.scroll_to_bottom();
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

    /// 定时刷新当前对话：工作中每 1.5 秒一次，空闲时每 5 秒一次
    fn poll(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            let busy = this.update(cx, |this, _| this.session.as_ref().is_some_and(Session::busy)).unwrap_or(false);
            cx.background_executor().timer(Duration::from_millis(if busy { 1500 } else { 5000 })).await;

            let alive = this.update(cx, |this, cx| {
                if this.session.is_some() {
                    let after = this.messages.last().map_or(0, |message| message.seq);
                    let epoch = this.epoch;
                    this.fetch(epoch, after, cx);
                }
                this.check_board(cx);
            });
            if alive.is_err() {
                break;
            }
        })
        .detach();
    }

    /// 重算剪辑片段的素材信息，布局按它得出片段的时长
    fn rebuild_sources(&mut self) {
        self.sources.clear();

        let Some(board) = self.board.as_ref() else { return };

        for track in board.edits.iter().flat_map(|edit| edit.timeline.tracks.iter()) {
            for item in &track.items {
                if let Some(source) = board.source_of(item) {
                    self.sources.insert(item.key.clone(), source);
                }
            }
        }
    }

    /// 读取工作台里还没缓存的预览图：资产的当前版本与镜头的采用视频封面
    fn prefetch(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };

        let paths: Vec<String> = board
            .assets
            .iter()
            .filter_map(|asset| board.asset_image(asset))
            .chain(board.shots.iter().filter_map(|shot| board.shot_image(shot)))
            .map(str::to_owned)
            .collect();

        self.images.forget_failed();

        for path in paths {
            if !self.images.claim(&path) {
                continue;
            }

            let client = self.client.clone();
            let key = path.clone();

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
    }

    /// 项目版本变化时重新读取工作台
    fn check_board(&mut self, cx: &mut Context<Self>) {
        let (Some(project), Some(board)) = (self.project.clone(), self.board.as_ref()) else { return };
        let known = board.project.version;
        let epoch = self.epoch;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let version = client.project_version(&project).await?;
                if version == known {
                    return Ok(None);
                }

                client.workspace(&project).await.map(Some)
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                if let Ok(Ok(Some(board))) = result {
                    this.board = Some(board);
                    this.rebuild_sources();
                    this.prefetch(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let text = self.composer.read(cx).value().trim().to_owned();
        if text.is_empty() {
            return;
        }

        self.composer.update(cx, |state, cx| state.set_value("", window, cx));
        self.follow = true;

        let client = self.client.clone();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.send_message(&session, &text).await }).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                match result {
                    Ok(Ok(message)) => {
                        if !this.messages.iter().any(|item| item.seq == message.seq) {
                            this.messages.push(message);
                            this.messages.sort_by_key(|message| message.seq);
                        }
                        this.scroll.scroll_to_bottom();
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();

        cx.spawn(async move |_, _| {
            let _ = shotpoet_core::spawn(async move { client.stop_session(&session).await }).await;
        })
        .detach();
    }
}

fn label(session: &Session) -> String {
    if session.title.is_empty() { "新对话".to_owned() } else { session.title.clone() }
}

/// 一条消息的界面
fn message_view(message: &Message) -> AnyElement {
    let user = message.role == "user";

    match message.kind.as_str() {
        "text" => {
            let body = TextView::markdown(("message", message.seq as usize), message.text().unwrap_or_default().to_owned());
            let row = div().h_flex().w_full().when(user, |row| row.justify_end());

            row.child(div().max_w(relative(0.92)).px_3().py_2().rounded(px(10.)).when(user, |bubble| bubble.bg(rgb(0xf1eee7))).child(body)).into_any_element()
        }
        "thought" => div().text_sm().opacity(0.55).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "operation" | "event" => div().w_full().flex().justify_center().text_xs().opacity(0.6).child(message.text().unwrap_or_default().to_owned()).into_any_element(),
        "todo" => {
            let items = message.content.get("items").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(items.into_iter().map(|item| {
                    let mark = match item.get("status").and_then(Value::as_str) {
                        Some("completed") => "☑",
                        Some("in_progress") => "◐",
                        _ => "☐",
                    };

                    div().child(format!("{mark} {}", item.get("title").and_then(Value::as_str).unwrap_or_default()))
                }))
                .into_any_element()
        }
        "question" => {
            let questions = message.content.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();

            div()
                .v_flex()
                .gap_2()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .children(questions.into_iter().map(|question| {
                    let options: Vec<String> = question
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|options| options.iter().filter_map(|option| option.get("label").and_then(Value::as_str).map(str::to_owned)).collect())
                        .unwrap_or_default();

                    div()
                        .v_flex()
                        .gap_1()
                        .child(question.get("question").and_then(Value::as_str).unwrap_or_default().to_owned())
                        .child(div().text_sm().opacity(0.6).child(options.join(" / ")))
                }))
                .into_any_element()
        }
        "plan" => {
            let total = message.content.get("total").and_then(Value::as_i64).unwrap_or_default();
            let items = message.content.get("items").and_then(Value::as_array).map_or(0, Vec::len);
            let status = message.content.get("status").and_then(Value::as_str).unwrap_or_default();
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div()
                .v_flex()
                .gap_1()
                .p_3()
                .rounded(px(10.))
                .border_1()
                .child(div().child(format!("生成计划 · {items} 项 · {total} 积分 · {status}")))
                .child(div().text_sm().opacity(0.7).child(note))
                .into_any_element()
        }
        _ => {
            let note = message.content.get("note").and_then(Value::as_str).unwrap_or_default().to_owned();

            div().v_flex().gap_1().p_3().rounded(px(10.)).border_1().child(div().child(message.kind.clone())).child(div().text_sm().opacity(0.7).child(note)).into_any_element()
        }
    }
}

fn waiting_text(waiting: &Waiting) -> String {
    match waiting {
        Waiting::NoRoot => "未选择目录".to_owned(),
        Waiting::CredentialsUnavailable => "钥匙串不可用".to_owned(),
        Waiting::Outdated => "客户端版本过旧".to_owned(),
        Waiting::Cloud { message, .. } if !message.is_empty() => message.clone(),
        Waiting::Cloud { status, .. } => format!("云端拒绝认领（{status}）"),
        Waiting::Failed(message) => message.clone(),
    }
}

impl Workbench {
    fn local_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = if !self.tasks.running.is_empty() {
            format!("执行中 {} 项", self.tasks.running.len())
        } else if let Some(waiting) = &self.tasks.waiting {
            waiting_text(waiting)
        } else {
            "等待任务".to_owned()
        };

        div()
            .v_flex()
            .gap_1()
            .child(div().h_flex().justify_between().items_center().child(div().child("本地任务")).child(Button::new("choose-root").label("目录").on_click(cx.listener(|this, _, _, cx| this.choose_root(cx)))))
            .child(div().text_xs().opacity(0.6).child(self.root.as_ref().map_or_else(|| "未选择目录".to_owned(), |root| root.display().to_string())))
            .child(div().text_xs().opacity(0.6).child(status))
    }
}

impl Render for Workbench {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let busy = self.session.as_ref().is_some_and(Session::busy);

        let projects = self.projects.iter().map(|project| {
            let key = project.key.clone();
            let active = self.project.as_deref() == Some(project.key.as_str());

            div()
                .id(SharedString::from(format!("project-{}", project.key)))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .when(active, |item| item.bg(rgb(0xe8e4da)))
                .child(if project.name.is_empty() { "未命名项目".to_owned() } else { project.name.clone() })
                .on_click(cx.listener(move |this, _, _, cx| this.select_project(&key, cx)))
        });

        let sessions = self.sessions.iter().map(|session| {
            let key = session.key.clone();
            let active = self.session.as_ref().is_some_and(|current| current.key == session.key);

            div()
                .id(SharedString::from(format!("session-{}", session.key)))
                .px_2()
                .py_1()
                .rounded(px(6.))
                .cursor_pointer()
                .text_sm()
                .when(active, |item| item.bg(rgb(0xe8e4da)))
                .child(label(session))
                .on_click(cx.listener(move |this, _, _, cx| this.select_session(&key, cx)))
        });

        let sidebar = div()
            .v_flex()
            .w(px(260.))
            .h_full()
            .flex_none()
            .p_3()
            .gap_2()
            .bg(rgb(0xfaf8f3))
            .child(div().h_flex().justify_between().items_center().child(div().text_lg().child("项目")).child(Button::new("new-project").label("新建").on_click(cx.listener(|this, _, _, cx| this.create_project(cx)))))
            .child(div().id("projects").v_flex().gap_1().flex_1().overflow_y_scroll().children(projects))
            .when(self.project.is_some(), |side| {
                side.child(div().h_flex().justify_between().items_center().child(div().child("对话")).child(Button::new("new-session").label("新建").on_click(cx.listener(|this, _, _, cx| this.create_session(cx)))))
                    .child(div().id("sessions").v_flex().gap_1().max_h(px(240.)).overflow_y_scroll().children(sessions))
            })
            .child(self.local_panel(cx))
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(div().text_sm().child(if self.account.name.is_empty() { self.account.email.clone() } else { self.account.name.clone() }))
                    .child(div().text_xs().opacity(0.6).child(format!("积分 {}", self.account.credits)))
                    .child(Button::new("sign-out").label("退出登录").on_click(cx.listener(|this, _, _, cx| (this.sign_out)(cx)))),
            );

        let main = if self.session.is_some() {
            div()
                .v_flex()
                .flex_1()
                .h_full()
                .min_w_0()
                .child(
                    div()
                        .id("messages")
                        .track_scroll(&self.scroll)
                        .v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap_3()
                        .p_4()
                        .overflow_y_scroll()
                        .children(self.messages.iter().map(message_view)),
                )
                .when_some(self.error.clone(), |column, error| column.child(div().px_4().text_sm().text_color(rgb(0xb3261e)).child(error)))
                .child(
                    div()
                        .v_flex()
                        .gap_2()
                        .p_3()
                        .child(Textarea::new(&self.composer).h(px(96.)))
                        .child(
                            div()
                                .h_flex()
                                .justify_end()
                                .gap_2()
                                .when(busy, |row| row.child(Button::new("stop").label("停止").on_click(cx.listener(|this, _, _, cx| this.stop(cx)))))
                                .child(Button::new("send").primary().label("发送").on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))),
                        ),
                )
        } else {
            div().flex_1().flex().items_center().justify_center().opacity(0.6).child(if self.project.is_some() { "新建或选择一个对话" } else { "选择或新建一个项目" })
        };

        let tabs = div().h_flex().gap_1().children(Stage::ALL.into_iter().map(|stage| {
            let active = self.stage == stage;

            div()
                .id(SharedString::from(format!("stage-{}", stage.label())))
                .px_3()
                .py_1()
                .rounded(px(8.))
                .cursor_pointer()
                .when(active, |tab| tab.bg(rgb(0xe8e4da)))
                .child(stage.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.stage = stage;
                    cx.notify();
                }))
        }));

        let canvas = div()
            .v_flex()
            .flex_1()
            .h_full()
            .min_w_0()
            .bg(rgb(0xf1eee7))
            .child(div().h_flex().justify_center().py_3().child(tabs))
            .child(div().flex_1().min_h_0().flex().justify_center().px_6().pb_6().child(if self.stage == Stage::Editing { canvas::framed(Stage::Editing, self.editing_body(cx)) } else { canvas::stage_card(self.stage, self.board.as_ref(), &self.images) }));

        div()
            .h_flex()
            .size_full()
            .child(sidebar)
            .child(main.w(px(420.)).flex_none().flex_basis(px(420.)))
            .child(if self.project.is_some() { canvas.into_any_element() } else { div().into_any_element() })
    }
}
