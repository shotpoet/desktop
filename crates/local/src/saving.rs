//! 云端产物保存到本地文件夹：选定了根目录时每隔几秒读取最近的生成，把 Agent 项目里已完成、原文件在云端的产物下载到
//! `<根目录>/<项目名>/images`、`videos` 或 `audio`，文件名为资产标识，下载完成后登记；根目录里已登记、文件还在的不再下载。
//! 只保存选定根目录之后发起的生成；界面经 `Workspace::missing` 得知哪些产物在本机，改读本机文件

use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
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
    workspace::{Workspace, folder_name, kind_folder},
};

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
#[derive(Clone, Debug)]
struct Download {
    asset: String,
    kind: String,
    project: String,
    file: String,
    root: PathBuf,
}

/// 界面读取的状态
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaverStatus {
    /// 等待下载与正在下载的产物数
    pub pending: usize,
    /// 下载失败、等待重试的产物数
    pub failed: usize,
}

#[derive(Default)]
struct State {
    /// 当前根目录里已有文件的产物：换了根目录后清空，重新查找
    known_root: Option<PathBuf>,
    saved: HashSet<String>,
    queue: VecDeque<Download>,
    /// 等待下载与正在下载的产物，按资产标识
    queued: HashSet<String>,
    downloading: HashSet<String>,
    /// 下载失败的产物可以再试的时刻
    failed: HashMap<String, Instant>,
}

struct Control {
    notify: Notify,
    cancel: CancellationToken,
    status: watch::Sender<SaverStatus>,
}

/// 云端产物下载的句柄，可以随意克隆
#[derive(Clone)]
pub struct Saver {
    control: Arc<Control>,
}

impl Saver {
    /// 开始定时保存云端产物
    pub fn start<C: Cloud>(cloud: Arc<C>, workspace: Arc<Workspace>) -> Self {
        Self::start_with(cloud, workspace, SaverTiming::default())
    }

    pub fn start_with<C: Cloud>(cloud: Arc<C>, workspace: Arc<Workspace>, timing: SaverTiming) -> Self {
        let control =
            Arc::new(Control { notify: Notify::new(), cancel: CancellationToken::new(), status: watch::channel(SaverStatus::default()).0 });
        let engine = Arc::new(Engine { cloud, workspace, timing, control: control.clone(), state: Mutex::new(State::default()) });

        // 启动后立即读取一次
        control.notify.notify_one();
        crate::spawn(engine.run_loop());

        Self { control }
    }

    /// 立即读取一次：选定根目录或登录后不等下一次定时读取
    pub fn now(&self) {
        self.control.notify.notify_one();
    }

    /// 在应用退出时停止读取，下载中途退出留下的临时文件在下次下载同一产物时覆盖
    pub fn stop(&self) {
        self.control.cancel.cancel();
    }

    pub fn status(&self) -> SaverStatus {
        self.control.status.borrow().clone()
    }

    pub fn subscribe(&self) -> watch::Receiver<SaverStatus> {
        self.control.status.subscribe()
    }
}

struct Engine<C> {
    cloud: Arc<C>,
    workspace: Arc<Workspace>,
    timing: SaverTiming,
    control: Arc<Control>,
    state: Mutex<State>,
}

/// 创建时间（RFC 3339）转为 Unix 毫秒，写法不对时为 `None`
fn parse_millis(text: &str) -> Option<i64> {
    let time = time::OffsetDateTime::parse(text, &time::format_description::well_known::Rfc3339).ok()?;

    Some((time.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// 站内地址加上 `direct=1`：经云端校验后直接跳转到存储的临时地址。只接受以单个 `/` 开头的站内路径，
/// 其他写法（含完整地址）不请求，避免把登录会话带到别的站点
fn direct_path(file: &str) -> Option<String> {
    if !file.starts_with('/') || file.starts_with("//") {
        return None;
    }

    let url = Url::parse("http://site.invalid").ok()?.join(file).ok()?;
    let pairs: Vec<(String, String)> =
        url.query_pairs().filter(|(name, _)| name != "direct").map(|(name, value)| (name.into_owned(), value.into_owned())).collect();
    let mut direct = url.clone();

    direct.query_pairs_mut().clear().extend_pairs(pairs).append_pair("direct", "1");

    Some(format!("{}?{}", direct.path(), direct.query().unwrap_or_default()))
}

impl<C: Cloud> Engine<C> {
    async fn run_loop(self: Arc<Self>) {
        let mut delay = self.timing.poll;

        loop {
            tokio::select! {
                _ = self.control.cancel.cancelled() => return,
                _ = self.control.notify.notified() => {}
                _ = tokio::time::sleep(delay) => {}
            }

            delay = self.poll().await;
        }
    }

    fn publish(&self) {
        let state = self.state.lock().unwrap();
        let status = SaverStatus {
            pending: state.queued.len() + state.downloading.len(),
            failed: state.failed.values().filter(|&&retry| retry > Instant::now()).count(),
        };

        drop(state);
        self.control.status.send_if_modified(|current| {
            let changed = *current != status;
            *current = status;
            changed
        });
    }

    /// 读取一次最近的生成并把新的产物排进下载队列，返回下一次读取前的等待时间
    async fn poll(self: &Arc<Self>) -> Duration {
        let Ok(Some(root)) = self.workspace.root().await else { return self.timing.idle };

        {
            let mut state = self.state.lock().unwrap();

            if state.known_root.as_ref() != Some(&root) {
                state.known_root = Some(root.clone());
                state.saved.clear();
                state.queue.clear();
                state.queued.clear();
            }
        }

        let Ok(since) = self.workspace.saving_since().await else { return self.timing.poll };

        let list = match self.cloud.get(&format!("/api/generations?limit={RECENT_LIMIT}")).await {
            Ok(list) => list,
            // 未登录或读取被拒绝时放慢，网络错误按正常间隔重试
            Err(CloudError::Status { .. }) => return self.timing.idle,
            Err(CloudError::Network(_)) => return self.timing.poll,
        };

        let Ok(generations) = serde_json::from_value::<Vec<Generation>>(list) else { return self.timing.poll };

        for generation in generations {
            let Some(agent) = &generation.agent else { continue };

            if !parse_millis(&generation.created_at).is_some_and(|created| created >= since) {
                continue;
            }

            for output in &generation.outputs {
                let asset = &output.id;
                let Some(file) = output
                    .file
                    .as_ref()
                    .filter(|_| output.status.as_deref() == Some("succeeded") && output.deleted_at.as_deref().is_none_or(str::is_empty))
                else {
                    continue;
                };

                let skip = {
                    let state = self.state.lock().unwrap();

                    state.saved.contains(asset)
                        || state.queued.contains(asset)
                        || state.downloading.contains(asset)
                        || state.failed.get(asset).is_some_and(|&retry| retry > Instant::now())
                };

                if skip {
                    continue;
                }

                if matches!(self.workspace.locate(asset, Some(&root)).await, Ok(Some(_))) {
                    self.state.lock().unwrap().saved.insert(asset.clone());
                    continue;
                }

                let item = Download {
                    asset: asset.clone(),
                    kind: output.kind.clone().unwrap_or_else(|| generation.kind.clone()),
                    project: agent.name.clone(),
                    file: file.clone(),
                    root: root.clone(),
                };
                let mut state = self.state.lock().unwrap();

                state.queued.insert(asset.clone());
                state.queue.push_back(item);
            }
        }

        self.pump();

        self.timing.poll
    }

    /// 从等待下载的产物里依次开始下载，同时至多 `MAX_DOWNLOADS` 个，每下载完一个接着开始下一个
    fn pump(self: &Arc<Self>) {
        loop {
            let item = {
                let mut state = self.state.lock().unwrap();

                if state.downloading.len() >= MAX_DOWNLOADS {
                    break;
                }

                let Some(item) = state.queue.pop_front() else { break };

                state.queued.remove(&item.asset);
                state.downloading.insert(item.asset.clone());

                item
            };

            let engine = self.clone();

            crate::spawn(async move {
                engine.download(item.clone()).await;
                engine.state.lock().unwrap().downloading.remove(&item.asset);
                engine.pump();
            });
        }

        self.publish();
    }

    /// 下载一项产物：经云端校验后跳转到存储的临时地址，先写临时文件再改名，最后登记；失败时删除临时文件，隔一段时间再试
    async fn download(&self, item: Download) {
        let folder = item.root.join(folder_name(&item.project)).join(kind_folder(&item.kind));
        let extension = direct_path(&item.file)
            .and_then(|path| {
                Path::new(path.split('?').next().unwrap_or_default())
                    .extension()
                    .map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase()))
            })
            .unwrap_or_else(|| fallback_extension(&item.kind).to_owned());
        let target = folder.join(format!("{}{extension}", item.asset));
        let mut temporary = target.clone().into_os_string();
        temporary.push(".part");
        let temporary = PathBuf::from(temporary);

        let saved = self.fetch(&item, &folder, &target, &temporary).await;

        {
            let mut state = self.state.lock().unwrap();

            if saved.is_ok() {
                state.failed.remove(&item.asset);

                if state.known_root.as_ref() == Some(&item.root) {
                    state.saved.insert(item.asset.clone());
                }
            } else {
                state.failed.insert(item.asset.clone(), Instant::now() + self.timing.retry);
            }
        }

        if saved.is_err() {
            let _ = tokio::fs::remove_file(&temporary).await;
        }
    }

    async fn fetch(&self, item: &Download, folder: &Path, target: &Path, temporary: &Path) -> Result<(), String> {
        let path = direct_path(&item.file).ok_or_else(|| "the file address is not a site path".to_owned())?;
        let mut response = self.cloud.download(&path).await.map_err(|error| error.to_string())?;

        tokio::fs::create_dir_all(folder).await.map_err(|error| error.to_string())?;

        let mut file = tokio::fs::File::create(temporary).await.map_err(|error| error.to_string())?;

        while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
            file.write_all(&chunk).await.map_err(|error| error.to_string())?;
        }

        file.flush().await.map_err(|error| error.to_string())?;
        drop(file);

        tokio::fs::rename(temporary, target).await.map_err(|error| error.to_string())?;
        self.workspace.register(&item.asset, target, Some(&item.root)).await.map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests;
