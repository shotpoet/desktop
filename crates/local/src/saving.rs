//! 云端产物保存到本地文件夹：选定了根目录时每隔几秒读取最近的生成，把 Agent 和画布项目里已完成、原文件在云端的产物下载到
//! `<根目录>/<项目名>/images`、`videos` 或 `audio`，文件名为资产标识，下载完成后登记；根目录里已登记、文件还在的不再下载。
//! 默认从首次选库时开始保存，可在资源库设置中补存历史生成

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Deserialize;
use tokio::{
    io::AsyncWriteExt as _,
    sync::{Notify, watch},
};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::{
    cloud::{Cloud, CloudError},
    fsutil::{publish_file, random_hex},
    workspace::{Workspace, valid_asset},
};

mod canvas;

/// 时间参数
#[derive(Clone, Debug)]
pub struct SaverTiming {
    pub poll: Duration,
    /// 没有选定根目录、未登录或读取被拒绝时的读取间隔
    pub idle: Duration,
    /// 下载失败的产物隔这么久再试
    pub retry: Duration,
}

impl Default for SaverTiming {
    fn default() -> Self {
        Self { poll: Duration::from_secs(5), idle: Duration::from_secs(30), retry: Duration::from_secs(5 * 60) }
    }
}

/// 每次读取的最近生成数
const RECENT_LIMIT: usize = 100;

/// 同时下载的产物数
const MAX_DOWNLOADS: usize = 2;

/// 存储键没有扩展名时按产物类型补上
fn fallback_extension(kind: &str) -> &'static str {
    match kind {
        "image" => ".png",
        "video" => ".mp4",
        "audio" => ".mp3",
        _ => "",
    }
}

/// 接口返回的生成：`agent` 为所属的 Agent 项目，没有时不是 Agent 项目里的生成；产物的 `file` 为云端原文件的站内地址，原文件在本机的产物没有
#[derive(Deserialize)]
struct Generation {
    #[serde(default)]
    key: String,
    #[serde(default)]
    kind: String,
    #[serde(default, rename = "createdAt")]
    created_at: String,
    #[serde(default)]
    agent: Option<Agent>,
    #[serde(default)]
    outputs: Vec<Output>,
}

#[derive(Deserialize)]
struct Agent {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct Output {
    id: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    file: Option<String>,
    #[serde(default, rename = "deletedAt")]
    deleted_at: Option<String>,
}

/// 等待下载的产物：`root` 为发现它时的根目录，下载写入、登记都用它
#[derive(Clone, Debug, serde::Serialize, Deserialize)]
pub(crate) struct Download {
    asset: String,
    kind: String,
    project: String,
    file: String,
    #[serde(skip)]
    root: PathBuf,
    #[serde(skip)]
    requested: bool,
}

/// 界面读取的状态
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaverStatus {
    /// 等待下载与正在下载的产物数
    pub pending: usize,
    /// 下载失败、等待重试的产物数
    pub failed: usize,
    /// 资源库未挂载或标识不符
    pub offline: bool,
    /// 云端同步接口不可用
    pub unavailable: bool,
    pub different_scope: bool,
    pub workspace_changed: bool,
    pub history: bool,
    pub scanning: bool,
    pub limited: bool,
    pub failures: Vec<String>,
}

#[derive(Default)]
struct State {
    /// 当前根目录里已有文件的产物：换了根目录后清空，重新查找
    known_root: Option<(PathBuf, String)>,
    offline: bool,
    unavailable: bool,
    saved: HashSet<String>,
    different_scope: bool,
    workspace_changed: bool,
    history: bool,
    scanning: bool,
    exports: Vec<String>,
    export_failures: Vec<String>,
    queue: VecDeque<Download>,
    /// 等待下载与正在下载的产物，按资产标识
    queued: HashSet<String>,
    downloading: HashSet<String>,
    /// 下载失败的产物可以再试的时刻
    failed: HashMap<String, Instant>,
    /// 站点限制原件下载频率时整批暂停
    limited_until: Option<Instant>,
}

struct Control {
    notify: Notify,
    canvas: Mutex<(String, HashMap<String, usize>)>,
    canvas_results: Mutex<HashMap<String, String>>,
    requested: Mutex<HashMap<String, Download>>,
    rescan: AtomicBool,
    cancel: CancellationToken,
    status: watch::Sender<SaverStatus>,
    index: watch::Sender<String>,
}

/// 云端产物下载的句柄，可以随意克隆
#[derive(Clone)]
pub struct Saver {
    state: Arc<Mutex<State>>,
    control: Arc<Control>,
}

impl Saver {
    /// 开始定时保存云端产物
    pub fn start<C: Cloud>(cloud: Arc<C>, workspace: Arc<Workspace>) -> Self {
        Self::start_with(cloud, workspace, SaverTiming::default())
    }

    pub fn start_with<C: Cloud>(cloud: Arc<C>, workspace: Arc<Workspace>, timing: SaverTiming) -> Self {
        Self::start_scoped(cloud, workspace, timing, None)
    }

    pub fn start_scoped<C: Cloud>(cloud: Arc<C>, workspace: Arc<Workspace>, timing: SaverTiming, team: Option<String>) -> Self {
        let control = Arc::new(Control {
            notify: Notify::new(),
            canvas: Mutex::default(),
            canvas_results: Mutex::default(),
            requested: Mutex::default(),
            cancel: CancellationToken::new(),
            rescan: AtomicBool::new(false),
            status: watch::channel(SaverStatus::default()).0,
            index: watch::channel(String::new()).0,
        });
        let state = Arc::new(Mutex::new(State::default()));
        let engine = Arc::new(Engine { cloud, workspace, timing, team, control: control.clone(), state: state.clone() });

        // 启动后立即读取一次
        control.notify.notify_one();
        crate::spawn(engine.run_loop());

        Self { control, state }
    }

    /// 立即读取一次：选定根目录或登录后不等下一次定时读取
    pub fn now(&self) {
        self.control.notify.notify_one();
    }

    /// 单独提交的画布生成和时间线任务也按所在项目保存
    pub fn canvas_result(&self, name: &str, generation: &str) {
        if valid_asset(generation) {
            self.control.canvas_results.lock().unwrap().insert(generation.to_owned(), name.to_owned());
            self.now();
        }
    }

    /// 原生画布已知的生成可直接归类，原件仍按工作区和选库时间从生成记录中获取
    pub fn observe_canvas(&self, name: &str, nodes: &[serde_json::Value]) {
        let mut generations = HashMap::new();
        let mut pending = Vec::new();
        for node in nodes {
            if node["kind"] != "generation" {
                continue;
            }
            let current = &node["generation"];
            for id in node["versions"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).filter(|id| valid_asset(id)) {
                generations.entry(id.to_owned()).or_insert(0);
            }
            if let Some(id) = current["key"].as_str().filter(|id| valid_asset(id)) {
                let outputs = current["outputs"].as_array().into_iter().flatten();
                if outputs.clone().any(|o| matches!(o["status"].as_str(), Some("pending" | "running" | "queued"))) {
                    pending.push(id);
                }
                let ready = outputs.filter(|o| o["status"] == "succeeded").count();
                generations.insert(id.to_owned(), ready);
            }
        }

        let mut canvas = self.control.canvas.lock().unwrap();
        if canvas.0 != name || canvas.1 != generations {
            // 排队时成员记录里还没有生成标识，画布收到进度后在本机登记归属
            if !pending.is_empty() {
                self.control.canvas_results.lock().unwrap().extend(pending.into_iter().map(|id| (id.to_owned(), name.to_owned())));
            }
            *canvas = (name.to_owned(), generations);
            self.now();
        }
    }

    /// 单独补存当前画布的原件，同样经过工作区校验与下载队列
    pub fn save_copy(&self, root: PathBuf, project: String, asset: String, kind: String, file: String) {
        if !valid_asset(&asset) || direct_path(&file).is_none() {
            return;
        }
        let mut state = self.state.lock().unwrap();
        state.failed.remove(&asset);
        state.saved.remove(&asset);
        drop(state);
        let item = Download { asset: asset.clone(), kind, project, file, root, requested: true };
        self.control.requested.lock().unwrap().insert(asset, item);
        self.now();
    }

    pub fn saving(&self, asset: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.queued.contains(asset) || state.downloading.contains(asset) || state.exports.iter().any(|id| id == asset)
    }

    pub fn failed(&self, asset: &str) -> bool {
        let state = self.state.lock().unwrap();
        state.failed.contains_key(asset) || state.export_failures.iter().any(|id| id == asset)
    }

    /// 从选库时间重新核对已保存的副本，立即重试失败项
    pub fn rescan(&self) {
        self.control.rescan.store(true, Ordering::Relaxed);
        self.now();
    }

    /// 停止读取与下载
    pub fn stop(&self) {
        self.control.cancel.cancel();
    }

    pub fn status(&self) -> SaverStatus {
        self.control.status.borrow().clone()
    }

    /// 共享目录中其他设备登记或移除资产时刷新工作台
    pub fn index_changes(&self) -> watch::Receiver<String> {
        self.control.index.subscribe()
    }

    pub fn subscribe(&self) -> watch::Receiver<SaverStatus> {
        self.control.status.subscribe()
    }
}

struct Engine<C> {
    cloud: Arc<C>,
    team: Option<String>,
    workspace: Arc<Workspace>,
    timing: SaverTiming,
    control: Arc<Control>,
    state: Arc<Mutex<State>>,
}

/// 创建时间（RFC 3339）转为 Unix 毫秒，写法不对时为 `None`
fn parse_millis(text: &str) -> Option<i64> {
    let time = time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()?;

    Some((time.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// 站内地址加上 `direct=1`：经云端校验后直接跳转到存储的临时地址。只接受以单个 `/` 开头的站内路径，
/// 其他写法（含完整地址）不请求，避免把登录会话带到别的站点
pub fn direct_path(file: &str) -> Option<String> {
    if !file.starts_with("/api/files/") || file.contains('\\') {
        return None;
    }

    let url = Url::parse("http://site.invalid").ok()?.join(file).ok()?;
    if !url.path().starts_with("/api/files/") {
        return None;
    }
    let pairs: Vec<(String, String)> =
        url.query_pairs().filter(|(name, _)| name != "direct").map(|(name, value)| (name.into_owned(), value.into_owned())).collect();
    let mut direct = url.clone();

    direct.query_pairs_mut().clear().extend_pairs(pairs).append_pair("direct", "1");

    Some(format!("{}?{}", direct.path(), direct.query().unwrap_or_default()))
}

/// 常规轮询只翻到上次读过的记录，未完成或未落盘的生成继续跟踪
#[derive(Default)]
struct Scan {
    since: i64,
    canvas: canvas::CanvasIndex,
}

impl<C: Cloud> Engine<C> {
    async fn run_loop(self: Arc<Self>) {
        let mut delay = self.timing.poll;
        let mut scan = Scan::default();
        loop {
            tokio::select! {
                _ = self.control.cancel.cancelled() => return,
                _ = self.control.notify.notified() => {}
                _ = tokio::time::sleep(delay) => {}
            }
            tokio::select! {
                _ = self.control.cancel.cancelled() => return,
                next = self.poll(&mut scan) => delay = next,
            }
            self.publish();
        }
    }

    fn publish(&self) {
        let state = self.state.lock().unwrap();
        let mut failures: Vec<_> = state.failed.keys().chain(&state.export_failures).cloned().collect();
        failures.sort();
        failures.truncate(5);
        let status = SaverStatus {
            pending: state.queued.len() + state.downloading.len() + state.exports.len(),
            failed: state.failed.len() + state.export_failures.len(),
            different_scope: state.different_scope,
            workspace_changed: state.workspace_changed,
            history: state.history,
            scanning: state.scanning,
            limited: state.limited_until.is_some_and(|until| until > Instant::now()),
            failures,
            offline: state.offline,
            unavailable: state.unavailable,
        };
        self.control.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
    }

    async fn check_scope(&self) -> Result<(), CloudError> {
        if self.team.is_some() || self.workspace.has_scope() {
            let scope = self.cloud.get("/api/workspace").await?;
            if !match self.team.as_deref() {
                Some(team) => scope["key"].as_str() == Some(team),
                None => scope.is_null(),
            } {
                self.state.lock().unwrap().workspace_changed = true;
                return Err(CloudError::Status { status: 409, message: "workspace changed".to_owned() });
            }
        }
        Ok(())
    }

    async fn poll(self: &Arc<Self>, scan: &mut Scan) -> Duration {
        let results = self.control.canvas_results.lock().unwrap().clone();
        if !results.is_empty() && self.workspace.remember_results(&results).await.is_ok() {
            self.control.canvas_results.lock().unwrap().retain(|key, name| results.get(key) != Some(name));
        }
        let Ok(Some(root)) = self.workspace.root().await else { return self.timing.idle };
        let mut requests = std::mem::take(&mut *self.control.requested.lock().unwrap());
        requests.retain(|_, item| item.root == root);
        if !requests.is_empty() && self.workspace.remember_copies(&root, &requests).await.is_err() {
            self.control.requested.lock().unwrap().extend(requests);
            self.state.lock().unwrap().unavailable = true;
            return self.timing.poll;
        }
        let id = match self.workspace.verify(&root).await {
            Ok(id) => id,
            Err(error) => {
                let mut state = self.state.lock().unwrap();
                state.offline = true;
                state.different_scope = matches!(error, crate::Error::DifferentScope);
                state.queue.clear();
                state.queued.clear();
                state.scanning = false;
                state.exports.clear();
                return self.timing.poll;
            }
        };

        let stamp = Workspace::stamp_of(&root).await;
        self.control.index.send_if_modified(|previous| {
            if *previous == stamp {
                return false;
            }
            *previous = stamp;
            true
        });
        let key = (root.clone(), id);
        {
            let mut state = self.state.lock().unwrap();
            let rescan = self.control.rescan.swap(false, Ordering::Relaxed);
            if state.known_root.as_ref() != Some(&key) || state.offline || rescan {
                *scan = Scan::default();
                state.known_root = Some(key);
                state.offline = false;
                state.different_scope = false;
                state.export_failures.clear();
                state.scanning = true;
                state.saved.clear();
                state.queue.clear();
                state.queued.clear();
                state.failed.clear();
            }
        }

        let Ok(since) = self.workspace.saving_since().await else { return self.timing.idle };
        self.state.lock().unwrap().history = since == 0;
        self.publish();
        let result = self.scan(&root, since, scan).await;
        {
            let mut state = self.state.lock().unwrap();
            state.unavailable = result.is_err();
            state.scanning = result.is_ok() && scan.canvas.has_more();
            if matches!(result, Err(CloudError::Status { status: 401 | 403 | 409, .. })) {
                state.queue.clear();
                state.queued.clear();
            }
        }
        if result.is_ok() {
            self.pump();
        }
        match result {
            Err(CloudError::Status { .. }) => self.timing.idle,
            _ => self.timing.poll,
        }
    }

    async fn scan(self: &Arc<Self>, root: &Path, since: i64, scan: &mut Scan) -> Result<(), CloudError> {
        let exports = self.workspace.queued_exports().await.map_err(|e| CloudError::Network(e.to_string()))?;
        if !exports.is_empty() {
            self.check_scope().await?;
            {
                let mut state = self.state.lock().unwrap();
                state.exports.clone_from(&exports);
                state.export_failures.clear();
            }
            self.publish();
            for asset in exports {
                let saved = self.workspace.flush_export(root, &asset).await;
                let mut state = self.state.lock().unwrap();
                state.exports.retain(|id| id != &asset);
                if saved.is_err() {
                    state.export_failures.push(asset);
                }
            }
            self.publish();
        }
        let projects = self.workspace.canvas_results().await.map_err(|e| CloudError::Network(e.to_string()))?;
        let boundary = scan.since.max(since);
        let mut newest = boundary;
        let mut pending = i64::MAX;
        let mut cursors = HashSet::new();
        let mut path = format!("/api/generations?limit={RECENT_LIMIT}");
        let mut canvas = None;
        let mut obsolete: HashSet<_> = self.state.lock().unwrap().failed.keys().cloned().collect();
        let requested = self.workspace.pending_copies(root).await.map_err(|e| CloudError::Network(e.to_string()))?;
        if !requested.is_empty() {
            self.check_scope().await?;
            for mut item in requested {
                if !valid_asset(&item.asset) {
                    continue;
                }
                let asset = item.asset.clone();
                item.root = root.to_path_buf();
                item.requested = true;
                obsolete.remove(&asset);
                if !self.enqueue(item).await {
                    let _ = self.workspace.finish_copy(root, &asset).await;
                }
            }
        }

        loop {
            let data = self.cloud.get(&path).await?;
            let generations: Vec<Generation> = serde_json::from_value(data).map_err(|e| CloudError::Network(e.to_string()))?;
            self.check_scope().await?;
            let Some(first) = generations.first() else { break };
            let oldest = parse_millis(&first.created_at).unwrap_or_default();
            let more =
                generations.len() >= RECENT_LIMIT && oldest >= boundary && valid_asset(&first.key) && cursors.insert(first.key.clone());
            path = format!("/api/generations?limit={RECENT_LIMIT}&before={}", first.key);

            for generation in generations.into_iter().rev() {
                let Some(created) = parse_millis(&generation.created_at).filter(|&created| created >= since) else { continue };
                newest = newest.max(created);
                if generation.outputs.iter().any(|out| matches!(out.status.as_deref(), Some("pending" | "running" | "queued"))) {
                    pending = pending.min(created);
                }

                for output in generation.outputs {
                    let Some(file) = output.file.filter(|_| {
                        output.status.as_deref() == Some("succeeded") && output.deleted_at.as_deref().is_none_or(str::is_empty)
                    }) else {
                        continue;
                    };
                    let asset = output.id;
                    if !valid_asset(&asset) || self.state.lock().unwrap().saved.contains(&asset) {
                        continue;
                    }

                    obsolete.remove(&asset);
                    let known = {
                        let open = self.control.canvas.lock().unwrap();
                        open.1.contains_key(&generation.key).then(|| open.0.clone())
                    };
                    let known = known
                        .or_else(|| projects.get(&generation.key).cloned())
                        .or_else(|| self.control.canvas_results.lock().unwrap().get(&generation.key).cloned());
                    let project = match (&generation.agent, known.as_deref()) {
                        (Some(agent), _) => &agent.name,
                        (None, Some(name)) => name,
                        (None, None) if !generation.key.is_empty() => {
                            if canvas.is_none() {
                                canvas = Some(scan.canvas.refresh(&*self.cloud, since, self.team.as_deref()).await);
                            }
                            let Some(project) = scan.canvas.project(&generation.key) else {
                                // 生成完成与画布版本登记之间可能还有其他成员提交任务
                                if created >= newest.saturating_sub(120_000) {
                                    pending = pending.min(created);
                                }
                                continue;
                            };
                            project
                        }
                        _ => continue,
                    };
                    if self
                        .enqueue(Download {
                            asset,
                            kind: output.kind.unwrap_or_else(|| generation.kind.clone()),
                            project: project.to_owned(),
                            file,
                            root: root.to_owned(),
                            requested: false,
                        })
                        .await
                    {
                        pending = pending.min(created);
                    }
                }
            }
            if !more {
                break;
            }
        }

        // 其他设备从导演台、图片和视频导出的素材不在生成记录里
        if canvas.is_none() && self.workspace.has_scope() && scan.canvas.due() {
            canvas = Some(scan.canvas.refresh(&*self.cloud, since, self.team.as_deref()).await);
        }
        if let Some(result) = canvas {
            result?;
            self.check_scope().await?;
        }
        for item in scan.canvas.derived() {
            obsolete.remove(&item.asset);
            if !self.state.lock().unwrap().saved.contains(&item.asset) {
                self.enqueue(Download { root: root.to_owned(), ..item.clone() }).await;
            }
        }
        if !scan.canvas.has_more() {
            scan.since = newest.min(pending);
            self.state.lock().unwrap().failed.retain(|id, _| !obsolete.contains(id));
        }
        Ok(())
    }

    /// 返回是否仍需要跟踪，已在共享目录登记的文件直接复用
    async fn enqueue(self: &Arc<Self>, item: Download) -> bool {
        let asset = &item.asset;
        {
            let state = self.state.lock().unwrap();
            if state.queued.contains(asset)
                || state.downloading.contains(asset)
                || state.failed.get(asset).is_some_and(|&retry| retry > Instant::now())
            {
                return true;
            }
        }
        if matches!(self.workspace.locate(asset, Some(&item.root)).await, Ok(Some(_))) {
            let mut state = self.state.lock().unwrap();
            state.failed.remove(asset);
            state.saved.insert(item.asset);
            return false;
        }
        {
            let mut state = self.state.lock().unwrap();
            state.failed.remove(asset);
            state.queued.insert(asset.clone());
            state.queue.push_back(item);
        }
        self.pump();
        true
    }

    fn pump(self: &Arc<Self>) {
        while !self.control.cancel.is_cancelled() {
            let item = {
                let mut state = self.state.lock().unwrap();
                if state.offline
                    || state.workspace_changed
                    || state.downloading.len() >= MAX_DOWNLOADS
                    || state.limited_until.is_some_and(|until| until > Instant::now())
                {
                    break;
                }
                let Some(item) = state.queue.pop_front() else { break };
                state.queued.remove(&item.asset);
                state.downloading.insert(item.asset.clone());
                item
            };
            self.publish();
            let engine = self.clone();
            crate::spawn(async move {
                let saved = engine.download(&item).await;
                if saved.is_ok() && item.requested {
                    let _ = engine.workspace.finish_copy(&item.root, &item.asset).await;
                }
                {
                    let mut state = engine.state.lock().unwrap();
                    state.downloading.remove(&item.asset);
                    if state.known_root.as_ref().is_some_and(|(root, _)| root == &item.root) {
                        if saved.is_ok() {
                            state.saved.insert(item.asset);
                        } else {
                            let retry = state
                                .limited_until
                                .filter(|&until| until > Instant::now())
                                .unwrap_or_else(|| Instant::now() + engine.timing.retry);
                            state.failed.insert(item.asset, retry);
                        }
                    }
                }
                engine.pump();
            });
        }
        self.publish();
    }

    /// 多台设备各用独立的临时文件，完整写入后才发布并登记
    async fn download(&self, item: &Download) -> Result<(), ()> {
        let path = direct_path(&item.file).ok_or(())?;
        let folder = self.workspace.output_dir(&item.root, &item.project, &item.kind).await.map_err(|_| ())?;
        let extension = Path::new(path.split('?').next().unwrap_or_default())
            .extension()
            .and_then(|ext| ext.to_str())
            .filter(|ext| (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric()))
            .map(|ext| format!(".{}", ext.to_ascii_lowercase()))
            .unwrap_or_else(|| fallback_extension(&item.kind).to_owned());
        let target = folder.join(format!("{}{extension}", item.asset));
        let temporary = folder.join(format!(".{}.{}.part", item.asset, random_hex(12)));
        let result = tokio::select! {
            _ = self.control.cancel.cancelled() => Err(()),
            result = self.fetch(item, &path, &target, &temporary) => result,
        };
        if result.is_err() {
            let _ = tokio::fs::remove_file(temporary).await;
        }
        result
    }

    async fn fetch(&self, item: &Download, path: &str, target: &Path, temporary: &Path) -> Result<(), ()> {
        if self.workspace.locate(&item.asset, Some(&item.root)).await.ok().flatten().is_some() {
            return Ok(());
        }
        let mut response = self.cloud.download(path).await.map_err(|error| {
            if error.status() == Some(429) {
                self.state.lock().unwrap().limited_until = Some(Instant::now() + Duration::from_secs(60));
            }
        })?;
        if response.status() != reqwest::StatusCode::OK
            || response
                .headers()
                .get(reqwest::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.starts_with("text/") || v.starts_with("application/json"))
        {
            return Err(());
        }
        let expected = response.content_length();
        self.workspace.verify(&item.root).await.map_err(|_| ())?;
        let mut file = tokio::fs::File::create_new(temporary).await.map_err(|_| ())?;
        let mut size = 0;
        while let Some(chunk) = response.chunk().await.map_err(|_| ())? {
            file.write_all(&chunk).await.map_err(|_| ())?;
            size += chunk.len();
        }
        if size == 0 || expected.is_some_and(|n| n != size as u64) {
            return Err(());
        }
        file.flush().await.map_err(|_| ())?;
        file.sync_all().await.map_err(|_| ())?;
        drop(file);

        self.check_scope().await.map_err(|_| ())?;
        self.workspace.verify(&item.root).await.map_err(|_| ())?;
        publish_file(temporary, target).await.map_err(|_| ())?;
        self.workspace.register(&item.asset, target, Some(&item.root)).await.map_err(|_| ())
    }
}

#[cfg(test)]
mod tests;
