use std::{rc::Rc, sync::Arc, time::Duration};

use gpui_kit::*;
use shotpoet_core::{
    agent::{Message, Project, Session, Workspace as Board},
    api::{Account, Client, Error},
    credentials::Store,
};
use shotpoet_local::{Chosen, Saver, SaverStatus, TaskLoop, TaskStatus, Workspace};
use shotpoet_runner::runner::Runner;

use crate::i18n::{t, t_with, translate_server};
use crate::images::{self, Images};

pub use export::*;

mod account;
pub(crate) use account::message as error_message;
pub use account::{AccountState, Load};
pub mod assets;
pub mod chat;
mod choices;
pub mod editing;
mod export;
pub mod script;
mod selection;
pub use selection::Selection;
pub mod library;
pub mod shelf;
pub mod start;
pub mod storyboard;

/// 本地任务：工作目录、认领循环与云端产物下载
pub struct Local {
    pub workspace: Arc<Workspace>,
    pub tasks: TaskLoop,
    pub saver: Saver,
}

impl Drop for Local {
    fn drop(&mut self) {
        self.tasks.stop();
        self.saver.stop();
    }
}

/// 画布标签的地址与名称
#[derive(Clone)]
pub struct BoardTab {
    pub slug: String,
    pub name: String,
}

/// 从画布列表或故事板打开原生画布，保留指定的节点选择
#[derive(Clone)]
pub struct OpenCanvas {
    pub slug: String,
    pub selected: Vec<String>,
    pub asset: Option<String>,
    pub marks: bool,
    pub created: bool,
}

impl OpenCanvas {
    pub(crate) fn valid_slug(slug: &str) -> bool {
        !slug.is_empty() && slug.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    }

    pub fn new(slug: String, selected: Vec<String>) -> Option<Self> {
        if !Self::valid_slug(&slug) {
            return None;
        }
        Some(Self { slug, selected, asset: None, marks: false, created: false })
    }
}

impl EventEmitter<OpenCanvas> for AppStore {}

/// 从工作台打开资源库设置
pub struct OpenLibrary;
impl EventEmitter<OpenLibrary> for AppStore {}

pub struct OpenTeam;
impl EventEmitter<OpenTeam> for AppStore {}

pub struct TeamsChanged;
impl EventEmitter<TeamsChanged> for AppStore {}

type AgentDraft = Box<dyn Fn(&App) -> bool>;

pub struct AppStore {
    pub client: Arc<Client>,
    pub account: Account,
    pub projects: Vec<Project>,
    pub project: Option<String>,
    pub sessions: Vec<Session>,
    pub board: Option<Board>,
    pub canvas_board: Option<String>,
    /// 画布顶栏的标签：本次打开过的画布
    pub board_tabs: Vec<BoardTab>,
    pub canvas_clips: Vec<shotpoet_editor::Material>,
    /// 同一个文件可在多个画布节点上分别命名
    pub(crate) canvas_clip_titles: std::collections::HashMap<String, String>,
    /// 画布音频节点的用途：`speech`、`music` 或 `effect`
    pub(crate) canvas_clip_sounds: std::collections::HashMap<String, String>,
    pub sources: std::collections::HashMap<String, shotpoet_editor::SourceInfo>,
    pub(crate) sources_revision: u64,
    pub images: Images,
    pub session: Option<Session>,
    pub messages: Vec<Message>,
    pub local: Option<Arc<Local>>,
    pub root: Option<std::path::PathBuf>,
    pub tasks: TaskStatus,
    pub sync: SaverStatus,
    pub library_revision: u64,
    pub export: ExportHub,
    /// 切换项目或对话时加一，丢弃之前发出的请求结果
    epoch: u64,
    pub follow: bool,
    pub error: Option<String>,
    pub start: start::StartState,
    pub acct: AccountState,
    pub assets: assets::AssetsState,
    pub storyboard: storyboard::StoryboardState,
    pub chat: chat::ChatState,
    agent_drafts: Vec<AgentDraft>,
    /// 放弃草稿的确认框持有此凭据期间，队列不自动发送
    pub(crate) agent_exit: Rc<()>,
    pub selection: Selection,
    pub editing: editing::EditingState,
    pub shelf: shelf::Shelf,
    pub library: library::Library,
}

/// 存储向视图发出的事件
pub enum StoreEvent {
    /// 对话有新消息，开启跟随时视图滚到底部
    ScrollToBottom,
    /// 向上翻页读到了更早的消息
    OlderLoaded,
    /// 离开或切换项目
    ProjectChanged,
    /// 切换对话时把上一份选区随草稿保存
    ConversationChanged(Box<Selection>),
    /// 本机在空项目发起的第一条对话已创建
    FirstConversation(chat::Conversation),
    RecoveredConversation(chat::Conversation, String, Vec<chat::Draft>),
    /// 用户明确删除了对话或项目
    DiscardConversation(chat::Conversation),
    SendFailed(chat::Conversation, Box<chat::Draft>),
    /// 回退后把被删的用户消息放回输入框
    Restore(Box<shotpoet_core::agent::TextContent>),
    /// 编辑重发完成
    ReplaceDone(i64, String),
    /// 计划已变化，卡片上的本地勾选作废
    PlanChanged,
}

impl EventEmitter<StoreEvent> for AppStore {}

/// 画布剪辑中的计费操作完成，主工作区刷新积分和成员额度
pub struct CutCharged;
impl EventEmitter<CutCharged> for AppStore {}

pub struct ShowCut(pub String);
impl EventEmitter<ShowCut> for AppStore {}

/// 粗剪完成后新方案的标识
pub struct RoughCut(pub String);
impl EventEmitter<RoughCut> for AppStore {}

/// 团队工作区不可用，重新读取当前账号的工作区
pub struct WorkspaceGone;
impl EventEmitter<WorkspaceGone> for AppStore {}

/// 登录会话失效，根视图回到登录页
pub struct SessionExpired;

impl EventEmitter<SessionExpired> for AppStore {}

impl AppStore {
    /// 只登记输入框的弱引用，退出工作区时读取当前内容
    pub(crate) fn watch_agent_draft<T: 'static>(&mut self, panel: WeakEntity<T>, unsent: fn(&T, &App) -> bool) {
        self.agent_drafts.push(Box::new(move |cx| panel.upgrade().is_some_and(|view| unsent(view.read(cx), cx))));
    }

    pub(crate) fn unsent_agent(&self, cx: &App) -> bool {
        self.chat.queues.values().any(|queue| !queue.is_empty()) || self.agent_drafts.iter().any(|unsent| unsent(cx))
    }

    pub(crate) fn agent_exit_pending(&self) -> bool {
        self.acct.removing_devices || Rc::strong_count(&self.agent_exit) > 1
    }

    pub(crate) fn agent_sending(&self) -> bool {
        self.start.sending || self.chat.busy || self.chat.sending()
    }

    pub(crate) fn workspace_busy(&self) -> bool {
        self.local.as_ref().is_some_and(|local| local.tasks.busy() || local.saver.status().pending > 0)
            || self.acct.choosing
            || self.export.job.as_ref().is_some_and(|job| job.busy())
            || self.export.zip.is_some()
            || self.has_pending_edits()
            || self.editing.uploading > 0
            || !self.storyboard.uploading.is_empty()
            || !self.storyboard.sending_to_canvas.is_empty()
            || !self.assets.relocating.is_empty()
            || self.assets.creating
            || self.assets.characters.saving
            || self.start.creating
            || self.agent_sending()
            || self.acct.changing_team
            || self.acct.removing_devices
    }

    pub fn new(client: Arc<Client>, account: Account, cx: &mut Context<Self>) -> Self {
        let mut this = Self::blank(client, account);
        this.shelf = shelf::Shelf::open(&this.storage_scope());
        this.watch_workspace(cx);
        this.check_com(cx);
        this.load_projects(cx);
        this.poll(cx);
        this.start_local(cx);
        this.start_account(cx);
        this
    }

    /// 核对是否为 `shotpoet.com`，读取失败时每 10 秒重试
    fn check_com(&self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            loop {
                let client = client.clone();
                let result = shotpoet_core::spawn(async move { client.check_com().await }).await;
                if matches!(result, Ok(Ok(_))) {
                    let _ = this.update(cx, |_, cx| cx.notify());
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(10)).await;
                if this.upgrade().is_none() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 工作区失效可能来自前台请求、本机保存或后台协作。访客与剪辑子视图共用主工作区的监听
    fn watch_workspace(&self, cx: &mut Context<Self>) {
        let team = self.account.workspace.as_ref().map(|team| team.key.as_str());
        let mut gone = self.client.watch_workspace(team);
        cx.spawn(async move |this, cx| {
            if gone.wait_for(|value| *value).await.is_ok() {
                let _ = this.update(cx, |_, cx| cx.emit(WorkspaceGone));
            }
        })
        .detach();
        if team.is_none() {
            return;
        }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                if this.update(cx, |store, cx| store.refresh_workspace(cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 访客会话独立加载画布和缩略图，不挂接个人或团队资源库
    pub(crate) fn guest(client: Client) -> Self {
        debug_assert!(client.is_canvas_guest());
        Self::blank(Arc::new(client), Account::default())
    }

    fn blank(client: Arc<Client>, account: Account) -> Self {
        Self {
            client,
            account,
            projects: Vec::new(),
            project: None,
            sessions: Vec::new(),
            board: None,
            canvas_board: None,
            board_tabs: Vec::new(),
            canvas_clips: vec![],
            canvas_clip_titles: Default::default(),
            canvas_clip_sounds: Default::default(),
            sources: std::collections::HashMap::new(),
            sources_revision: 0,
            images: Images::default(),
            session: None,
            messages: Vec::new(),
            local: None,
            root: None,
            tasks: TaskStatus::default(),
            sync: SaverStatus::default(),
            library_revision: 0,
            export: ExportHub::new(),
            epoch: 0,
            follow: true,
            error: None,
            start: Default::default(),
            acct: AccountState::default(),
            assets: Default::default(),
            storyboard: Default::default(),
            chat: chat::ChatState::default(),
            agent_drafts: Vec::new(),
            agent_exit: Rc::new(()),
            selection: Selection::default(),
            editing: editing::EditingState::default(),
            shelf: Default::default(),
            library: Default::default(),
        }
    }

    pub fn for_canvas(&self, key: String, name: String) -> Self {
        let mut store = Self::blank(self.client.clone(), self.account.clone());
        store.project = Some(key.clone());
        store.canvas_board = Some(key.clone());
        store.local = self.local.clone();
        store.library_revision = self.library_revision;
        store.root = self.root.clone();
        store.images = self.images.clone();
        let mut board = shotpoet_core::agent::Workspace::default();
        board.project.key = key;
        board.project.name = name;
        board.project.ratio = "16:9".into();
        board.project.resolution = "1080p".into();
        store.board = Some(board);
        store.restore_chosen_cuts();
        store
    }

    pub fn fail(&mut self, error: &Error, cx: &mut Context<Self>) {
        if matches!(error, Error::Unauthorized) {
            cx.emit(SessionExpired);
        } else if matches!(error, Error::Status { status: 403 | 404, .. }) {
            self.recheck_agent_access(cx);
        }
        self.error = Some(error.to_string());
        cx.notify();
    }

    /// 资源库、剪辑方案与媒体缓存共用的站点、账号与工作区标识
    pub(crate) fn storage_scope(&self) -> String {
        let team = self.account.workspace.as_ref().map(|team| team.key.as_str()).unwrap_or_default();
        format!("{}\n{}\n{}", self.client.site(), self.account.email, team)
    }

    /// 每个站点、账号与工作区分别记录所选资源库
    pub fn start_local(&mut self, cx: &mut Context<Self>) {
        use sha2::{Digest, Sha256};

        let client = self.client.clone();
        let team = self.account.workspace.as_ref().map(|team| team.key.clone());
        let scope = self.storage_scope();
        let owner = match team.as_deref() {
            Some(key) => format!("team/{key}"),
            None => format!("email/{}", self.account.email),
        };
        let binding = format!("{:x}", Sha256::digest(format!("{}\n{owner}", client.site())));
        let data = shotpoet_core::paths::data_dir();
        let directory = data.join("libraries").join(format!("{:x}", Sha256::digest(scope)));
        cx.spawn(async move |this, cx| {
            let started = shotpoet_core::spawn(async move {
                // 首次打开个人工作区时接管本机已有的目录设置
                let legacy = data.join("settings.json");
                let settings = directory.join("settings.json");
                if team.is_none() && legacy.is_file() && !settings.exists() && std::fs::create_dir_all(&directory).is_ok() {
                    let _ = std::fs::rename(legacy, settings);
                }
                let workspace = Arc::new(Workspace::scoped(directory, binding));
                let tasks = if team.is_some() {
                    TaskLoop::inactive()
                } else {
                    let runner = Arc::new(Runner::new(env!("CARGO_PKG_VERSION")));
                    TaskLoop::start(client.clone(), Arc::new(Store::open()), runner, workspace.clone(), env!("CARGO_PKG_VERSION"))
                };
                let saver = Saver::start_scoped(client, workspace.clone(), Default::default(), team);
                let root = workspace.root().await.ok().flatten();

                (Arc::new(Local { workspace, tasks, saver }), root)
            })
            .await;

            let Ok((local, root)) = started else { return };
            let mut status = local.tasks.subscribe();
            let mut sync = local.saver.subscribe();
            let mut index = local.saver.index_changes();
            if this
                .update(cx, |this, cx| {
                    this.root = root;
                    this.tasks = status.borrow().clone();
                    this.sync = sync.borrow().clone();
                    this.local = Some(local);
                    if this.sync.workspace_changed {
                        cx.emit(WorkspaceGone);
                    }
                    this.refresh_library(cx);
                    cx.notify();
                })
                .is_err()
            {
                return;
            }

            loop {
                let (changed, indexed) = tokio::select! {
                    result = status.changed() => (result, false),
                    result = sync.changed() => (result, false),
                    result = index.changed() => (result, true),
                };
                if changed.is_err() {
                    break;
                }
                let tasks = status.borrow_and_update().clone();
                let current = sync.borrow_and_update().clone();
                if this
                    .update(cx, |this, cx| {
                        let refresh = (this.sync.pending > 0 && current.pending == 0)
                            || this.sync.offline != current.offline
                            || this.tasks.running.len() > tasks.running.len()
                            || indexed;
                        if current.workspace_changed && !this.sync.workspace_changed {
                            cx.emit(WorkspaceGone);
                        }
                        this.tasks = tasks;
                        this.sync = current;
                        if refresh {
                            this.refresh_library(cx);
                        }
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

    pub fn choose_root(&mut self, cx: &mut Context<Self>) {
        if self.local.is_none() || self.acct.choosing {
            return;
        }
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(t("account.folder.choose").into()),
        });

        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await
                && let Some(path) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.use_root(path, cx));
            }
        })
        .detach();
    }

    pub fn load_projects(&mut self, cx: &mut Context<Self>) {
        if !self.agent_available() {
            return;
        }
        let client = self.client.clone();

        self.start.loading = Some(cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.projects().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.start.loading = None;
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
                    Err(_) => {
                        this.start.failed = true;
                        cx.notify();
                    }
                }
            });
        }));
    }

    fn reset_project(&mut self, project: Option<&str>, cx: &mut Context<Self>) {
        self.shift_conversation(cx);
        self.chat.catalog_version = None;
        self.storyboard.reset_requests();
        if self.project.as_deref() != project {
            self.chat.toasts.clear();
            self.storyboard.focus = None;
            self.storyboard.notice = None;
            cx.emit(StoreEvent::ProjectChanged);
        }

        self.project = project.map(str::to_owned);
        self.sessions.clear();
        self.board = None;
        self.editing = editing::EditingState::default();
        self.restore_chosen_cuts();
        self.reset_session();
        cx.notify();
    }

    pub fn select_project(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.agent_available() {
            return;
        }
        self.reset_project(Some(key), cx);
        let epoch = self.epoch;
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
                        this.chat.catalog_version = Some(board.project.version);
                        this.board = Some(board);
                        this.rebuild_sources();
                        this.prefetch(cx);
                        this.prefetch_clip_images(cx);
                        this.load_quote(cx);
                        let first = sessions.first().map(|session| session.key.clone());
                        this.sessions = sessions;
                        match first {
                            Some(key) => this.select_session(&key, cx),
                            None => {
                                this.shift_conversation(cx);
                                cx.notify();
                            }
                        }
                    }
                    Ok(Err(error)) => this.fail(&error, cx),
                    Err(_) => {}
                }
            });
        })
        .detach();
    }

    /// 重算剪辑片段的素材信息，布局按它得出片段的时长
    pub fn rebuild_sources(&mut self) {
        self.sources_revision = self.sources_revision.wrapping_add(1);
        self.sources.clear();
        self.fill_seconds();

        let Some(board) = self.board.as_ref() else { return };
        self.selection.prune(board);

        // 复制画布方案会沿用片段标识，当前时间线与其他方案的同名片段可以指向不同的素材
        let current = self.canvas_board.as_ref().and_then(|_| self.current_edit_ref().map(editing::edit_id));
        let edits = board.edits.iter().filter(|edit| current.as_ref().is_none_or(|id| editing::edit_id(edit) == *id));
        for track in edits.flat_map(|edit| edit.timeline.tracks.iter()) {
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
        if !self.agent_available() {
            return;
        }
        let (Some(project), Some(board)) = (self.project.clone(), self.board.as_ref()) else { return };
        let known = board.project.version;
        let catalog = self.chat.catalog_version;
        let epoch = self.epoch;
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let version = client.project_version(&project).await?;
                if version == known && catalog == Some(known) {
                    return Ok(None);
                }

                client.workspace(&project).await.map(Some)
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                if matches!(result, Ok(Err(Error::Status { status: 403 | 404, .. }))) {
                    this.recheck_agent_access(cx);
                } else if let Ok(Ok(Some(board))) = result
                    && this.agent_available()
                    && this.project.as_deref() == Some(board.project.key.as_str())
                    && !this.chat.creating(&board.project.key)
                    && this.board.as_ref().is_some_and(|current| current.project.version <= board.project.version)
                {
                    this.sync_sessions(&board, cx);
                    this.board = Some(board);
                    this.restore_held_edits();
                    this.rebuild_sources();
                    this.prefetch_clip_images(cx);
                    this.prefetch(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}
