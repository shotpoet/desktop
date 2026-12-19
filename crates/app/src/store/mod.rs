use std::{sync::Arc, time::Duration};

use gpui_kit::*;
use shotpoet_core::{
    agent::{Message, Project, Session, Workspace as Board},
    api::{Account, Client, Error},
    credentials::Store,
};
use shotpoet_local::{Chosen, Saver, TaskLoop, TaskStatus, Waiting, Workspace};
use shotpoet_runner::runner::Runner;

use crate::i18n::{t, translate_server};
use crate::images::{self, Images};

pub use export::*;

mod account;
pub use account::{AccountState, Load, message};
pub mod assets;
mod chat;
mod editing;
mod export;
pub mod script;
pub mod start;
pub mod storyboard;

/// 最近一页的消息数
const PAGE: u32 = 50;

/// 内容状态还会变化、需要按序号持续刷新的卡片种类
const LIVE_KINDS: [&str; 5] = ["todo", "plan", "question", "confirmation", "results"];

/// 本地任务：工作目录、认领循环与云端产物下载
pub struct Local {
    pub workspace: Arc<Workspace>,
    pub tasks: TaskLoop,
    pub saver: Saver,
}

pub struct AppStore {
    pub client: Arc<Client>,
    pub account: Account,
    pub projects: Vec<Project>,
    pub project: Option<String>,
    pub sessions: Vec<Session>,
    pub board: Option<Board>,
    pub sources: std::collections::HashMap<String, shotpoet_editor::SourceInfo>,
    pub images: Images,
    pub session: Option<Session>,
    pub messages: Vec<Message>,
    pub local: Option<Arc<Local>>,
    pub root: Option<std::path::PathBuf>,
    pub tasks: TaskStatus,
    pub export: ExportHub,
    /// 切换项目或对话时加一，丢弃之前发出的请求结果
    epoch: u64,
    pub follow: bool,
    pub error: Option<String>,
    pub start: start::StartState,
    pub acct: AccountState,
    pub assets: assets::AssetsState,
    pub storyboard: storyboard::StoryboardState,
}

/// 存储向视图发出的事件
pub enum StoreEvent {
    /// 对话有新消息，开启跟随时视图滚到底部
    ScrollToBottom,
}

impl EventEmitter<StoreEvent> for AppStore {}

/// 登录会话失效，根视图回到登录页
pub struct SessionExpired;

impl EventEmitter<SessionExpired> for AppStore {}

impl AppStore {
    pub fn new(client: Arc<Client>, account: Account, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            client,
            account,
            projects: Vec::new(),
            project: None,
            sessions: Vec::new(),
            board: None,
            sources: std::collections::HashMap::new(),
            images: Images::default(),
            session: None,
            messages: Vec::new(),
            local: None,
            root: None,
            tasks: TaskStatus::default(),
            export: ExportHub::new(),
            epoch: 0,
            follow: true,
            error: None,
            start: Default::default(),
            acct: AccountState::default(),
            assets: Default::default(),
            storyboard: Default::default(),
        };

        this.load_projects(cx);
        this.poll(cx);
        this.start_local(cx);
        this.start_account(cx);

        this
    }

    pub fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        if matches!(error, Error::Unauthorized) {
            cx.emit(SessionExpired);
        }
        self.error = Some(error.to_string());
        cx.notify();
    }

    /// 启动本地任务：认领循环、云端产物下载与工作目录，状态变化时刷新界面
    pub fn start_local(&mut self, cx: &mut Context<Self>) {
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
    pub fn choose_root(&mut self, cx: &mut Context<Self>) {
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

    pub fn load_projects(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.projects().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.start.loaded = true;
                match result {
                    Ok(Ok(projects)) => {
                        this.projects = projects;
                        this.start.failed = false;
                        this.prefetch_project_covers(cx);
                        cx.notify();
                    }
                    Ok(Err(error)) => {
                        this.start.failed = true;
                        this.fail(&error, cx);
                    }
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub fn create_project(&mut self, cx: &mut Context<Self>) {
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

    pub fn select_project(&mut self, key: &str, cx: &mut Context<Self>) {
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

    pub fn create_session(&mut self, cx: &mut Context<Self>) {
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

    pub fn select_session(&mut self, key: &str, cx: &mut Context<Self>) {
        self.epoch += 1;
        let epoch = self.epoch;
        self.session = self.sessions.iter().find(|session| session.key == key).cloned();
        self.messages.clear();
        self.follow = true;
        cx.notify();

        self.fetch(epoch, 0, cx);
    }

    /// 读取消息并合并：`after` 为 0 时取最近一页，否则读取新消息与状态变化的卡片
    pub fn fetch(&mut self, epoch: u64, after: i64, cx: &mut Context<Self>) {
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

    /// 定时刷新当前对话：工作中每 1.5 秒一次，空闲时每 5 秒一次
    pub fn poll(&mut self, cx: &mut Context<Self>) {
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
    pub fn rebuild_sources(&mut self) {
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
    pub fn prefetch(&mut self, cx: &mut Context<Self>) {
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
    pub fn check_board(&mut self, cx: &mut Context<Self>) {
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

    /// 发送一条文字消息
    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let text = text.trim().to_owned();
        if text.is_empty() {
            return;
        }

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
                        cx.emit(StoreEvent::ScrollToBottom);
                        cx.notify();
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return };
        let client = self.client.clone();

        cx.spawn(async move |_, _| {
            let _ = shotpoet_core::spawn(async move { client.stop_session(&session).await }).await;
        })
        .detach();
    }
}
