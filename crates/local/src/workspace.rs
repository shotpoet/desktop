//! 本机目录：产物按项目写入用户选定的根目录，根目录下的 `.shotpoet` 记录资产的登记与工作区标识：
//! `assets/<资产标识>` 每项资产一个文件，内容为相对根目录的路径（`/` 分隔）；`workspace` 为工作区标识；
//! `index.json` 为资产标识到相对路径的整体索引与工作区标识，供 0.3.2 及更早的客户端读取，写入时用 `index.lock` 加锁。
//! 登记文件名与索引的键一律按小写存取
//!
//! ```text
//! <根目录>/
//! ├── <项目名>/
//! │   ├── images/
//! │   ├── videos/
//! │   ├── audio/
//! │   └── exports/
//! └── .shotpoet/
//!     ├── assets/
//!     ├── scope.json
//!     ├── workspace
//!     ├── index.json
//!     └── index.lock
//! ```

mod exports;

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use tokio::fs;

use crate::{
    error::{Error, Result},
    fsutil::{create_file, inside, normalize, random_hex, read_json, write_json, write_text},
};

/// 暂存的成片的文件名：点开头，后接 24 位十六进制的暂存标识
fn is_staged_name(name: &str) -> bool {
    name.strip_prefix('.')
        .and_then(|rest| rest.strip_suffix(".mp4"))
        .is_some_and(|token| token.len() == 24 && token.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f')))
}

/// 成片文件名的 UTF-8 字节上限：常见文件系统的单个文件名至多 255 字节，留出追加序号的余量
const MAX_NAME_BYTES: usize = 240;

/// 暂存的成片留在磁盘上超过这个时长后，启动时清理
const STAGED_LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);

/// 设置里记下的之前用过的根目录个数
const MAX_RECENT_ROOTS: usize = 3;

/// 项目名转文件夹名时保留的 UTF-16 码元数，与旧客户端的 `slice(0, 80)` 一致
const MAX_FOLDER_UNITS: usize = 80;

/// 工作区标识文件已存在但读不到合法标识时的重读次数，间隔为 `LockTiming::retry`
const WORKSPACE_RETRIES: usize = 10;

/// 索引锁的时间参数：拿不到锁时每隔 `retry` 重试，至多等 `timeout`；
/// 同一份锁在本机时钟上持续 `stale` 没有变化时视为残留，删掉后接管
#[derive(Clone, Copy, Debug)]
pub struct LockTiming {
    pub retry: Duration,
    pub stale: Duration,
    pub timeout: Duration,
}

impl Default for LockTiming {
    fn default() -> Self {
        Self { retry: Duration::from_millis(100), stale: Duration::from_millis(10_000), timeout: Duration::from_millis(15_000) }
    }
}

/// 资产标识与云端的产物标识一致
pub fn valid_asset(asset: &str) -> bool {
    (1..=64).contains(&asset.len()) && asset.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

fn check_asset(asset: &str) -> Result<()> {
    if valid_asset(asset) { Ok(()) } else { Err(Error::InvalidAsset) }
}

/// 工作区标识的写法，与云端一致：小写字母与数字，至多 64 个字符
fn valid_workspace(workspace: &str) -> bool {
    (1..=64).contains(&workspace.len()) && workspace.bytes().all(|byte| byte.is_ascii_digit() || byte.is_ascii_lowercase())
}

/// 重新指定位置时可选的文件类型
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Video,
}

impl FileKind {
    fn name(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
        }
    }
}

/// 设置文件 `settings.json` 的内容：`root` 为产物的根目录；`recent_roots` 为之前用过的根目录（不含当前的，新的在前），复用已写好的产物时一并查找；
/// `kept_exports` 为改名失败、提示过手动处理的暂存成片的绝对路径，启动时的清理跳过；
/// `saving_since` 为保存云端产物的起点（Unix 毫秒），只保存这之后发起的生成
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Settings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    root: Option<PathBuf>,
    #[serde(default, rename = "libraryId", skip_serializing_if = "Option::is_none")]
    library_id: Option<String>,
    #[serde(default, rename = "recentRoots", skip_serializing_if = "Option::is_none")]
    recent_roots: Option<Vec<PathBuf>>,
    #[serde(default, rename = "keptExports", skip_serializing_if = "Option::is_none")]
    kept_exports: Option<Vec<PathBuf>>,
    #[serde(default, rename = "savingSince", skip_serializing_if = "Option::is_none")]
    saving_since: Option<i64>,
    #[serde(default, rename = "boundScope", skip_serializing_if = "Option::is_none")]
    bound_scope: Option<String>,
    #[serde(default, rename = "historyLibrary", skip_serializing_if = "Option::is_none")]
    history_library: Option<String>,
    #[serde(default, rename = "canvasResults", skip_serializing_if = "BTreeMap::is_empty")]
    canvas_results: BTreeMap<String, String>,
    #[serde(default, rename = "pendingExports", skip_serializing_if = "BTreeMap::is_empty")]
    pending_exports: BTreeMap<String, exports::PendingExport>,
    #[serde(default, rename = "pendingCopies", skip_serializing_if = "BTreeMap::is_empty")]
    pending_copies: BTreeMap<String, BTreeMap<String, crate::saving::Download>>,
}

/// 同一团队的设备共享资源库与首次同步时间
#[derive(Serialize, Deserialize)]
struct Binding {
    scope: String,
    library: String,
    since: i64,
}

/// `index.json` 的内容：`workspace` 与 `.shotpoet/workspace` 一致，`assets` 为资产标识到相对路径的条目
#[derive(Clone, Debug, Default, Serialize)]
struct Index {
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<String>,
    assets: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct RawIndex {
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    assets: Option<BTreeMap<String, String>>,
}

/// 选定根目录的结果
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chosen {
    /// 已更换为这个根目录
    Root(PathBuf),
    /// 有本地任务在执行或成片在暂存，不更换
    Busy,
}

/// 暂存成片登记后的去向：`file` 为文件的绝对路径，`manual` 为真表示改名或登记失败，需要用户手动处理
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Committed {
    pub file: PathBuf,
    pub manual: bool,
}

/// 根目录与其中的资产登记，线程安全，各部分可在多个任务里并发使用
pub struct Workspace {
    scope: Option<String>,
    data_dir: PathBuf,
    timing: LockTiming,
    /// 设置只由本进程写入，首次使用时读入
    settings: tokio::sync::Mutex<Option<Settings>>,
    /// 各根目录的索引缓存；共用根目录的其他设备也会写索引，索引文件的修改时间或大小变了时重新读取
    cache: Mutex<HashMap<PathBuf, (String, Arc<Index>)>>,
    /// 本进程对索引的修改依次进行，前一次写完后才读出下一次要改的内容
    updating: tokio::sync::Mutex<()>,
    /// 正在解析的产物在任务认领时的根目录（资产标识按小写为键）：认领后换过根目录时，按这个根目录读取
    pinned: Mutex<HashMap<String, PathBuf>>,
    /// 暂存中的成片：暂存标识到暂存文件的绝对路径
    staged: Mutex<HashMap<String, PathBuf>>,
}

impl Workspace {
    /// 使用用户数据目录，与 `shotpoet_core::credentials::Store::open()` 同一个
    pub fn open() -> Self {
        Self::at(shotpoet_core::paths::data_dir())
    }

    pub fn at(data_dir: PathBuf) -> Self {
        Self::with_timing(data_dir, LockTiming::default())
    }

    pub(crate) fn has_scope(&self) -> bool {
        self.scope.is_some()
    }

    pub fn scoped(data_dir: PathBuf, scope: String) -> Self {
        Self { scope: Some(scope), ..Self::at(data_dir) }
    }

    pub fn with_timing(data_dir: PathBuf, timing: LockTiming) -> Self {
        Self {
            scope: None,
            data_dir,
            timing,
            settings: tokio::sync::Mutex::new(None),
            cache: Mutex::new(HashMap::new()),
            updating: tokio::sync::Mutex::new(()),
            pinned: Mutex::new(HashMap::new()),
            staged: Mutex::new(HashMap::new()),
        }
    }

    /// 用户数据目录：设置、设备标识都存在这里
    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    fn settings_file(&self) -> PathBuf {
        self.data_dir.join("settings.json")
    }

    /// 读设置，首次使用时从磁盘读入
    async fn read_settings<R>(&self, read: impl FnOnce(&Settings) -> R) -> Result<R> {
        let mut guard = self.settings.lock().await;

        if guard.is_none() {
            *guard = Some(read_json(&self.settings_file(), Settings::default()).await?);
        }

        Ok(read(guard.as_ref().expect("settings loaded")))
    }

    /// 设置写盘成功后才切换内存里的资源库
    async fn change_settings<R>(&self, change: impl FnOnce(&mut Settings) -> R) -> Result<R> {
        let mut guard = self.settings.lock().await;

        if guard.is_none() {
            *guard = Some(read_json(&self.settings_file(), Settings::default()).await?);
        }

        let mut settings = guard.as_ref().expect("settings loaded").clone();
        let result = change(&mut settings);

        fs::create_dir_all(&self.data_dir).await?;
        write_json(&self.settings_file(), &settings).await?;
        *guard = Some(settings);

        Ok(result)
    }

    /// 用户选定的根目录，未选定时为 `None`
    pub async fn root(&self) -> Result<Option<PathBuf>> {
        self.read_settings(|settings| settings.root.clone()).await
    }

    /// 把 `selected` 作为新的根目录；`busy` 为真（有本地任务在执行）或有成片在暂存时不更换。
    /// 系统的目录选择框由调用方负责，这里只接收选定的路径；原来的根目录记进最近用过的根目录
    pub async fn choose(&self, selected: PathBuf, busy: bool) -> Result<Chosen> {
        if busy || !self.staged.lock().unwrap().is_empty() {
            return Ok(Chosen::Busy);
        }

        if !selected.is_absolute() || !fs::metadata(&selected).await?.is_dir() {
            return Err(Error::Unavailable);
        }

        let previous = self
            .read_settings(|s| {
                s.root.as_ref() == Some(&selected) && s.library_id.is_some()
                    || s.recent_roots.as_ref().is_some_and(|roots| roots.contains(&selected))
            })
            .await?;
        if previous && Self::read_workspace(&selected).await?.is_none() {
            return Err(Error::Unavailable);
        }
        let meta = child_dir(&selected, ".shotpoet").await?;
        let id = self.id(&selected).await?;
        let since = self.bind(&selected, &id, true).await?;
        let assets = child_dir(&meta, "assets").await?;
        for folder in [&selected, &assets] {
            let probe = folder.join(format!(".{}.tmp", random_hex(12)));
            if !create_file(&probe, "shotpoet").await? {
                return Err(Error::Unavailable);
            }
            fs::remove_file(probe).await?;
        }
        self.change_settings(|settings| {
            let mut recent: Vec<PathBuf> = Vec::new();

            for item in settings.root.iter().chain(settings.recent_roots.iter().flatten()) {
                if *item != selected && !recent.contains(item) {
                    recent.push(item.clone());
                }
            }

            recent.truncate(MAX_RECENT_ROOTS);
            settings.root = Some(selected.clone());
            settings.recent_roots = Some(recent);
            if settings.library_id.as_ref() != Some(&id) {
                settings.saving_since = Some(since);
                settings.history_library = None;
            }
            settings.library_id = Some(id);
            settings.bound_scope.clone_from(&self.scope);
        })
        .await?;

        Ok(Chosen::Root(selected))
    }

    /// 仅在选库和接管已有配置时绑定。多台设备首次连接时共用索引锁
    async fn bind(&self, directory: &Path, id: &str, create: bool) -> Result<i64> {
        let Some(scope) = self.scope.as_deref() else { return Ok(now_millis()) };
        let meta = directory.join(".shotpoet");
        if !fs::symlink_metadata(&meta).await?.is_dir() {
            return Err(Error::Outside);
        }
        let file = meta.join("scope.json");
        let check = |binding: Binding| {
            if binding.scope != scope {
                Err(Error::DifferentScope)
            } else if binding.library != id {
                Err(Error::Unavailable)
            } else {
                Ok(binding.since)
            }
        };
        if let Some(binding) = read_json(&file, None).await? {
            return check(binding);
        }
        if !create {
            return Err(Error::Unavailable);
        }
        let _turn = self.updating.lock().await;
        let token = self.lock(directory).await?;
        let result = async {
            if let Some(binding) = read_json(&file, None).await? {
                return check(binding);
            }
            if Self::read_workspace(directory).await?.as_deref() != Some(id) {
                return Err(Error::Unavailable);
            }
            let since = self
                .read_settings(|s| if s.library_id.as_deref() == Some(id) { s.saving_since } else { None })
                .await?
                .unwrap_or_else(now_millis);
            write_json(&file, &Binding { scope: scope.to_owned(), library: id.to_owned(), since }).await?;
            Ok(since)
        }
        .await;
        Self::unlock(directory, &token).await;
        result
    }

    /// 后台核对当前库标识与所属工作区，不在断开的挂载点上创建目录
    pub async fn verify(&self, directory: &Path) -> Result<String> {
        let (root, expected, bound) = self.read_settings(|s| (s.root.clone(), s.library_id.clone(), s.bound_scope.clone())).await?;
        if root.as_deref() != Some(directory) {
            return Err(Error::Unavailable);
        }
        let id = Self::read_workspace(directory).await?.ok_or(Error::Unavailable)?;
        if expected.as_ref().is_some_and(|known| known != &id) {
            return Err(Error::Unavailable);
        }
        if bound.as_ref().is_some_and(|known| Some(known) != self.scope.as_ref()) {
            return Err(Error::DifferentScope);
        }
        let since = self.bind(directory, &id, bound.is_none()).await?;
        if expected.is_none() || bound != self.scope {
            self.change_settings(|settings| {
                if settings.root.as_deref() != Some(directory) || settings.library_id.as_ref().is_some_and(|known| known != &id) {
                    return Err(Error::Unavailable);
                }
                settings.library_id = Some(id.clone());
                settings.bound_scope.clone_from(&self.scope);
                settings.saving_since.get_or_insert(since);
                Ok(())
            })
            .await??;
        }
        Ok(id)
    }

    /// 当前设备按库补存选定前的生成
    pub async fn include_history(&self) -> Result<()> {
        let root = self.root().await?.ok_or(Error::NotSelected)?;
        let id = self.verify(&root).await?;
        self.change_settings(|settings| {
            if settings.library_id.as_ref() != Some(&id) {
                return Err(Error::Unavailable);
            }
            settings.history_library = Some(id);
            Ok(())
        })
        .await?
    }

    /// 仅保存站点文件路径，重连时从所选库标识解析实际挂载目录
    pub(crate) async fn remember_copies(&self, root: &Path, copies: &HashMap<String, crate::saving::Download>) -> Result<()> {
        self.change_settings(|s| {
            let id = s.library_id.clone().filter(|_| s.root.as_deref() == Some(root)).ok_or(Error::Unavailable)?;
            s.pending_copies.entry(id).or_default().extend(copies.clone());
            Ok(())
        })
        .await?
    }

    pub(crate) async fn pending_copies(&self, root: &Path) -> Result<Vec<crate::saving::Download>> {
        self.read_settings(|s| {
            if s.root.as_deref() != Some(root) {
                return vec![];
            }
            s.library_id.as_ref().and_then(|id| s.pending_copies.get(id)).into_iter().flat_map(|copies| copies.values().cloned()).collect()
        })
        .await
    }

    pub(crate) async fn finish_copy(&self, root: &Path, asset: &str) -> Result<()> {
        self.change_settings(|s| {
            if s.root.as_deref() == Some(root)
                && let Some(id) = &s.library_id
                && let Some(items) = s.pending_copies.get_mut(id)
            {
                items.remove(asset);
                if items.is_empty() {
                    s.pending_copies.remove(id);
                }
            }
        })
        .await
    }

    pub(crate) async fn canvas_results(&self) -> Result<BTreeMap<String, String>> {
        self.read_settings(|settings| settings.canvas_results.clone()).await
    }

    pub(crate) async fn remember_results(&self, results: &HashMap<String, String>) -> Result<()> {
        if self.read_settings(|s| results.iter().all(|(id, project)| s.canvas_results.get(id) == Some(project))).await? {
            return Ok(());
        }
        self.change_settings(|s| s.canvas_results.extend(results.clone())).await
    }

    /// 项目下的分类目录，仅在选定的资源库内逐级创建
    pub async fn output_dir(&self, root: &Path, project: &str, kind: &str) -> Result<PathBuf> {
        self.verify(root).await?;
        let folder = child_dir(root, &folder_name(project)).await?;
        child_dir(&folder, kind_folder(kind)).await
    }

    /// 保存云端产物的起点（Unix 毫秒）：选定根目录时记为当时；没有记下时（之前选定的根目录）记为第一次读取的时刻
    pub async fn saving_since(&self) -> Result<i64> {
        if let Some(since) = self
            .read_settings(|settings| {
                if settings.library_id.is_some() && settings.library_id == settings.history_library {
                    Some(0)
                } else {
                    settings.saving_since
                }
            })
            .await?
        {
            return Ok(since);
        }

        self.change_settings(|settings| *settings.saving_since.get_or_insert_with(now_millis)).await
    }

    /// 之前用过的根目录，新的在前
    pub async fn recent_roots(&self) -> Result<Vec<PathBuf>> {
        self.read_settings(|settings| settings.recent_roots.clone().unwrap_or_default()).await
    }

    fn index_file(root: &Path) -> PathBuf {
        root.join(".shotpoet").join("index.json")
    }

    fn lock_file(root: &Path) -> PathBuf {
        root.join(".shotpoet").join("index.lock")
    }

    fn workspace_file(root: &Path) -> PathBuf {
        root.join(".shotpoet").join("workspace")
    }

    fn assets_folder(root: &Path) -> PathBuf {
        root.join(".shotpoet").join("assets")
    }

    fn asset_file(root: &Path, asset: &str) -> PathBuf {
        Self::assets_folder(root).join(asset.to_lowercase())
    }

    /// 索引文件的修改时间与大小，没有或读不了时为空字符串
    pub(crate) async fn stamp_of(directory: &Path) -> String {
        match fs::metadata(Self::index_file(directory)).await {
            Ok(info) => {
                let modified =
                    info.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|span| span.as_nanos()).unwrap_or(0);

                format!("{modified}:{}", info.len())
            }
            Err(_) => String::new(),
        }
    }

    /// 从磁盘读出索引，资产标识转为小写
    async fn load(directory: &Path) -> Result<Index> {
        let saved = read_json(&Self::index_file(directory), RawIndex { workspace: None, assets: None }).await?;
        let assets = saved.assets.unwrap_or_default().into_iter().map(|(asset, file)| (asset.to_lowercase(), file)).collect();

        Ok(Index { workspace: saved.workspace, assets })
    }

    /// 根目录的索引，索引文件没有变化时用缓存
    async fn index(&self, directory: &Path) -> Result<Arc<Index>> {
        let stamp = Self::stamp_of(directory).await;

        if let Some((cached, index)) = self.cache.lock().unwrap().get(directory)
            && *cached == stamp
        {
            return Ok(index.clone());
        }

        let current = Arc::new(Self::load(directory).await?);
        self.cache.lock().unwrap().insert(directory.to_path_buf(), (stamp, current.clone()));

        Ok(current)
    }

    /// 锁文件的内容与修改时间，锁文件不在或读不了时为 `None`
    async fn lock_state(file: &Path) -> Option<String> {
        let info = fs::metadata(file).await.ok()?;
        let text = fs::read_to_string(file).await.ok()?;
        let modified = info.modified().ok().and_then(|time| time.duration_since(UNIX_EPOCH).ok()).map(|span| span.as_nanos()).unwrap_or(0);

        Some(format!("{modified}:{text}"))
    }

    /// 独占创建索引的锁文件并写入随机串，返回这个随机串；拿不到时短暂重试。锁文件的内容与修改时间在本机时钟上持续 `stale` 没有变化时视为残留，
    /// 删掉后接管；等满 `timeout` 仍拿不到时报错
    async fn lock(&self, directory: &Path) -> Result<String> {
        let file = Self::lock_file(directory);
        let token = random_hex(12);
        let deadline = Instant::now() + self.timing.timeout;
        let mut holder: Option<(String, Instant)> = None;

        loop {
            if create_file(&file, &token).await? {
                return Ok(token);
            }

            match Self::lock_state(&file).await {
                None => holder = None,
                Some(state) => match &holder {
                    Some((known, since)) if *known == state => {
                        if since.elapsed() > self.timing.stale {
                            let _ = fs::remove_file(&file).await;
                            holder = None;
                            continue;
                        }
                    }
                    _ => holder = Some((state, Instant::now())),
                },
            }

            if Instant::now() > deadline {
                return Err(Error::Locked);
            }

            tokio::time::sleep(self.timing.retry).await;
        }
    }

    /// 删掉自己的锁文件，锁已被其他设备当作残留接管时不删
    async fn unlock(directory: &Path, token: &str) {
        let file = Self::lock_file(directory);

        if fs::read_to_string(&file).await.ok().as_deref() == Some(token) {
            let _ = fs::remove_file(&file).await;
        }
    }

    /// 修改索引：本进程的修改依次进行；拿到锁后读出最新内容，交给 `change` 修改，工作区标识取 `.shotpoet/workspace` 里的，写临时文件再改名，最后删锁。
    /// 读出的内容含其他设备登记的条目，写入时一并保留
    async fn update(&self, directory: &Path, change: impl FnOnce(&mut Index)) -> Result<()> {
        let _turn = self.updating.lock().await;
        let token = self.lock(directory).await?;

        let result = async {
            let mut current = Self::load(directory).await?;
            let workspace = Self::read_workspace(directory).await.ok().flatten();

            change(&mut current);

            if let Some(workspace) = workspace {
                current.workspace = Some(workspace);
            }

            write_json(&Self::index_file(directory), &current).await?;

            let stamp = Self::stamp_of(directory).await;
            self.cache.lock().unwrap().insert(directory.to_path_buf(), (stamp, Arc::new(current)));

            Ok(())
        }
        .await;

        Self::unlock(directory, &token).await;

        result
    }

    /// 读出 `.shotpoet/workspace` 里的工作区标识，文件不在或写法不对时返回 `None`，读不了时报错
    async fn read_workspace(directory: &Path) -> Result<Option<String>> {
        let text = match fs::read_to_string(Self::workspace_file(directory)).await {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };

        let workspace = text.trim();

        Ok(valid_workspace(workspace).then(|| workspace.to_owned()))
    }

    /// 独占创建 `.shotpoet/workspace`，返回其中的工作区标识：内容取 `index.json` 里合法的工作区标识，没有时生成 24 位小写十六进制；
    /// 文件已存在时读出别的设备先写下的标识，重读几次仍读不到合法的（写入中途退出留下的空文件或内容被改坏）时改写为这次的标识
    async fn create_workspace(&self, directory: &Path) -> Result<String> {
        let file = Self::workspace_file(directory);
        let known = self.index(directory).await.ok().and_then(|index| index.workspace.clone());
        let workspace = known.filter(|known| valid_workspace(known)).unwrap_or_else(|| random_hex(12));

        child_dir(directory, ".shotpoet").await?;

        if create_file(&file, &workspace).await? {
            return Ok(workspace);
        }

        for _ in 0..WORKSPACE_RETRIES {
            if let Some(existing) = Self::read_workspace(directory).await? {
                return Ok(existing);
            }

            tokio::time::sleep(self.timing.retry).await;
        }

        write_text(&file, &workspace).await?;

        Ok(workspace)
    }

    /// 根目录的工作区标识，共用同一根目录的设备读到同一个：以 `.shotpoet/workspace` 为准，没有时建立；
    /// `index.json` 里的工作区标识与它不同时改写 `index.json`，读不了或改写失败不影响结果
    pub async fn id(&self, directory: &Path) -> Result<String> {
        let workspace = match Self::read_workspace(directory).await? {
            Some(workspace) => workspace,
            None => self.create_workspace(directory).await?,
        };

        if let Ok(legacy) = self.index(directory).await
            && legacy.workspace.as_deref() != Some(workspace.as_str())
        {
            let _ = self.update(directory, |_| {}).await;
        }

        Ok(workspace)
    }

    /// 登记资产，`file` 为根目录内的路径；`directory` 为产物写入时的根目录，不给出时取当前的根目录。
    /// 先写资产的登记文件 `.shotpoet/assets/<资产标识>`（写临时文件再改名），再把条目写进 `index.json`，后者失败时不报错
    pub async fn register(&self, asset: &str, file: &Path, directory: Option<&Path>) -> Result<()> {
        check_asset(asset)?;

        let directory = match directory {
            Some(directory) => directory.to_path_buf(),
            None => self.root().await?.ok_or(Error::NotSelected)?,
        };

        let relative = inside(&directory, file).ok_or(Error::Outside)?;
        if self.root().await?.as_deref() == Some(&directory) {
            self.verify(&directory).await?;
        }
        let meta = child_dir(&directory, ".shotpoet").await?;
        child_dir(&meta, "assets").await?;
        let entry = relative.components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");

        write_text(&Self::asset_file(&directory, asset), &entry).await?;

        let key = asset.to_lowercase();
        let _ = self
            .update(&directory, |current| {
                current.assets.insert(key, entry);
            })
            .await;

        Ok(())
    }

    /// 让 `locate` 按 `directory` 查找这项产物，直到 `unpin`：任务认领后换过根目录时，解析视频仍读任务的根目录里的产物
    pub fn pin(&self, asset: &str, directory: PathBuf) {
        self.pinned.lock().unwrap().insert(asset.to_lowercase(), directory);
    }

    pub fn unpin(&self, asset: &str) {
        self.pinned.lock().unwrap().remove(&asset.to_lowercase());
    }

    /// 资产在本机的绝对路径，未登记、文件缺失或路径越出根目录时返回 `None`；
    /// `directory` 为要查找的根目录，不给出时取 `pin` 记下的根目录或当前的根目录
    pub async fn locate(&self, asset: &str, directory: Option<&Path>) -> Result<Option<PathBuf>> {
        if directory.is_none()
            && let Some(path) = self.queued_source(asset).await?
        {
            return Ok(Some(path));
        }
        let directory = match directory {
            Some(directory) => directory.to_path_buf(),
            None => {
                let pinned = self.pinned.lock().unwrap().get(&asset.to_lowercase()).cloned();

                match pinned {
                    Some(directory) => directory,
                    None => match self.root().await? {
                        Some(root) => {
                            if self.verify(&root).await.is_err() {
                                return Ok(None);
                            }
                            root
                        }
                        None => return Ok(None),
                    },
                }
            }
        };

        Ok(self.find(&directory, asset).await)
    }

    /// 资产在根目录下的绝对路径：先按资产的登记文件，没有或其中的文件不在时再按 `index.json` 的条目；
    /// 资产标识写法不对、未登记、文件缺失或路径越出根目录时返回 `None`
    async fn find(&self, directory: &Path, asset: &str) -> Option<PathBuf> {
        if !valid_asset(asset) {
            return None;
        }

        let recorded = fs::read_to_string(Self::asset_file(directory, asset)).await.unwrap_or_default();

        if let Some(file) = existing(directory, recorded.trim()).await {
            return Some(file);
        }

        let index = self.index(directory).await.ok()?;

        existing(directory, index.assets.get(&asset.to_lowercase())?).await
    }

    /// 在本机找不到文件的资产标识：未选定根目录、未登记、文件缺失或路径越出根目录；资产标识写法不对时报错
    pub async fn missing(&self, assets: &[String]) -> Result<Vec<String>> {
        let directory = self.root().await?;
        let mut result = Vec::new();

        for asset in assets {
            check_asset(asset)?;

            let found = match &directory {
                Some(directory) => self.find(directory, asset).await.is_some(),
                None => false,
            };

            if !found {
                result.push(asset.clone());
            }
        }

        Ok(result)
    }

    /// 为资产重新指定文件，`picked` 为用户在系统文件选择框里选的文件：根目录内的文件直接登记，
    /// 根目录外的复制到 `<根目录>/<项目名>/images` 或 `videos` 后登记
    pub async fn relocate(&self, asset: &str, kind: FileKind, project: &str, picked: &Path) -> Result<()> {
        check_asset(asset)?;

        let directory = self.root().await?.ok_or(Error::NotSelected)?;
        let mut file = picked.to_path_buf();

        if inside(&directory, picked).is_none() {
            let extension =
                picked.extension().map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase())).unwrap_or_default();
            let target = self.output_dir(&directory, project, kind.name()).await?.join(format!("{asset}{extension}"));

            fs::copy(picked, &target).await?;
            file = target;
        }

        self.register(asset, &file, None).await
    }

    /// 在系统的文件管理器中显示资产的文件，找不到文件时返回 `false`
    pub async fn reveal(&self, asset: &str) -> Result<bool> {
        check_asset(asset)?;

        let Some(file) = self.locate(asset, None).await? else { return Ok(false) };

        reveal_in_file_manager(&file)?;

        Ok(true)
    }

    /// 把成片先写入 `<根目录>/<项目名>/exports/` 下的暂存文件，返回暂存标识；写入失败时删除暂存文件；
    /// 之后向云端登记导出：登记成功经 `commit_export` 改为正式的文件名，云端拒绝登记时经 `discard_export` 删除，登记结果未知时留在原处
    pub async fn stage_export(&self, project: &str, data: &[u8]) -> Result<String> {
        let directory = self.root().await?.ok_or(Error::NotSelected)?;
        let folder = self.output_dir(&directory, project, "export").await?;

        let token = random_hex(12);
        let file = folder.join(format!(".{token}.mp4"));

        if let Err(error) = fs::write(&file, data).await {
            let _ = fs::remove_file(&file).await;
            return Err(error.into());
        }

        self.staged.lock().unwrap().insert(token.clone(), file);

        Ok(token)
    }

    /// 把暂存的成片改为云端给出的文件名并登记：文件名按 UTF-8 字节截断，同名文件已存在时追加序号，不覆盖已有文件；
    /// 改名失败时成片保留暂存的文件名，改名或登记失败时 `manual` 为真
    pub async fn commit_export(&self, token: &str, asset: &str, name: &str) -> Result<Committed> {
        let file = self.staged.lock().unwrap().remove(token).ok_or(Error::NotStaged)?;
        let folder = file.parent().expect("a parent folder").to_path_buf();
        let root = folder.parent().and_then(Path::parent).ok_or(Error::Outside)?;
        if self.verify(root).await.is_err() {
            self.change_settings(|settings| settings.kept_exports.get_or_insert_with(Vec::new).push(file.clone())).await?;
            return Ok(Committed { file, manual: true });
        }
        let mut target = file.clone();

        for sequence in 1..1000 {
            let candidate = folder.join(export_name(name, sequence));

            // 先独占创建同名的空文件占住文件名，再用成片替换它
            match fs::OpenOptions::new().write(true).create_new(true).open(&candidate).await {
                Ok(_) => {}
                Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                Err(_) => break,
            }

            match fs::rename(&file, &candidate).await {
                Ok(()) => target = candidate,
                Err(_) => {
                    let _ = fs::remove_file(&candidate).await;
                }
            }

            break;
        }

        // 改名失败的成片保留暂存的文件名，记进保留列表，启动时的清理不删它
        if target == file {
            let _ = self.change_settings(|settings| settings.kept_exports.get_or_insert_with(Vec::new).push(file.clone())).await;
        }

        let registered = async {
            check_asset(asset)?;
            self.register(asset, &target, None).await
        }
        .await;

        if registered.is_err() {
            return Ok(Committed { file: target, manual: true });
        }

        let manual = target == file;

        Ok(Committed { file: target, manual })
    }

    /// 删除暂存的成片；`keep` 为真时（登记的结果未知）文件留在原处，只放开暂存标识，由启动时的清理删除
    pub async fn discard_export(&self, token: &str, keep: bool) {
        let Some(file) = self.staged.lock().unwrap().remove(token) else { return };

        if !keep {
            let _ = fs::remove_file(&file).await;
        }
    }

    /// 根目录里登记过的相对路径：各资产的登记文件与 `index.json` 的条目；读不了时报错
    async fn registered(&self, directory: &Path) -> Result<HashSet<String>> {
        let mut files: HashSet<String> = self.index(directory).await?.assets.values().cloned().collect();
        let folder = Self::assets_folder(directory);

        let mut names = match fs::read_dir(&folder).await {
            Ok(names) => names,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(files),
            Err(error) => return Err(error.into()),
        };

        while let Some(entry) = names.next_entry().await? {
            let name = entry.file_name().to_string_lossy().into_owned();

            if !valid_asset(&name) {
                continue;
            }

            let relative = fs::read_to_string(entry.path()).await?;
            let relative = relative.trim();

            if !relative.is_empty() {
                files.insert(relative.to_owned());
            }
        }

        Ok(files)
    }

    /// 在启动时删除各项目 `exports` 目录里留下超过一天的暂存成片，已登记的与保留列表里的不删；读不了登记时这次不清理，其余出错时跳过
    pub async fn clean_staged_exports(&self) -> Result<()> {
        let Some(directory) = self.root().await? else { return Ok(()) };

        let kept: HashSet<PathBuf> =
            self.read_settings(|settings| settings.kept_exports.clone().unwrap_or_default().into_iter().collect()).await?;
        let mut expired: Vec<(PathBuf, String)> = Vec::new();

        let Ok(mut projects) = fs::read_dir(&directory).await else { return Ok(()) };

        while let Ok(Some(project)) = projects.next_entry().await {
            let name = project.file_name().to_string_lossy().into_owned();

            if name == ".shotpoet" || !project.file_type().await.is_ok_and(|kind| kind.is_dir()) {
                continue;
            }

            let folder = project.path().join("exports");
            let Ok(mut files) = fs::read_dir(&folder).await else { continue };

            while let Ok(Some(entry)) = files.next_entry().await {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                let file = entry.path();

                if !is_staged_name(&file_name) || kept.contains(&file) {
                    continue;
                }

                let age = fs::metadata(&file)
                    .await
                    .ok()
                    .and_then(|info| info.modified().ok())
                    .and_then(|time| SystemTime::now().duration_since(time).ok())
                    .unwrap_or(Duration::ZERO);

                if age > STAGED_LIFETIME {
                    expired.push((file, format!("{name}/exports/{file_name}")));
                }
            }
        }

        if expired.is_empty() {
            return Ok(());
        }

        let Ok(indexed) = self.registered(&directory).await else { return Ok(()) };

        for (file, relative) in expired {
            if !indexed.contains(&relative) {
                let _ = fs::remove_file(&file).await;
            }
        }

        Ok(())
    }
}

/// 共享目录内的每一级都必须是实目录，不能跟随指向库外的链接
async fn child_dir(parent: &Path, name: &str) -> Result<PathBuf> {
    let path = parent.join(name);
    if let Err(error) = fs::create_dir(&path).await {
        if error.kind() != ErrorKind::AlreadyExists {
            return Err(error.into());
        }
        if !fs::symlink_metadata(&path).await?.is_dir() {
            return Err(Error::Outside);
        }
    }
    Ok(path)
}

fn now_millis() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|span| span.as_millis() as i64).unwrap_or(0)
}

/// 把登记的相对路径换成根目录下的绝对路径，没有登记、路径越出根目录或文件不在时返回 `None`
async fn existing(directory: &Path, relative: &str) -> Option<PathBuf> {
    if relative.is_empty() {
        return None;
    }

    let file = normalize(&directory.join(relative));
    inside(directory, &file)?;

    let real = fs::canonicalize(&file).await.ok()?;
    inside(&fs::canonicalize(directory).await.ok()?, &real)?;
    fs::metadata(&real).await.ok().filter(|info| info.is_file()).map(|_| file)
}

/// Windows 文件名不能含的字符与控制字符
fn is_unsafe(char: char) -> bool {
    matches!(char, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || char <= '\u{1f}'
}

fn replace_unsafe(text: &str) -> String {
    text.chars().map(|char| if is_unsafe(char) { '_' } else { char }).collect()
}

/// JavaScript 的 `trim()` 去掉的空白：Unicode 空白与 BOM
fn is_space(char: char) -> bool {
    char.is_whitespace() || char == '\u{feff}'
}

/// 项目名称转为可用的目录名：不含的字符换成下划线，去掉开头与结尾的点与空格，至多 80 个 UTF-16 码元，不会成为 `.` 或 `..` 这样的相对路径
pub fn folder_name(project: &str) -> String {
    let replaced = replace_unsafe(project);
    let trimmed = replaced.trim_start_matches(['.', ' ']);

    let mut units = 0;
    let mut sliced = String::new();

    for char in trimmed.chars() {
        units += char.len_utf16();

        if units > MAX_FOLDER_UNITS {
            break;
        }

        sliced.push(char);
    }

    let name = sliced.trim_matches(is_space).trim_end_matches(['.', ' ']);

    if name.is_empty() {
        return "ShotPoet".to_owned();
    }
    let stem = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    if matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || matches!(stem.as_bytes(), [b'C', b'O', b'M', b'1'..=b'9'] | [b'L', b'P', b'T', b'1'..=b'9'])
    {
        return format!("_{name}");
    }
    name.to_owned()
}

/// 按 UTF-8 字节截断文字，不拆开多字节字符
fn truncate_bytes(text: &str, limit: usize) -> &str {
    let mut size = 0;

    for (index, char) in text.char_indices() {
        size += char.len_utf8();

        if size > limit {
            return &text[..index];
        }
    }

    text
}

/// 云端给出的成片文件名转为可用的文件名：扩展名一律为 `.mp4`，主名按 UTF-8 字节截断；`sequence` 大于 1 时在扩展名前追加序号
pub fn export_name(name: &str, sequence: usize) -> String {
    let suffix = if sequence > 1 { format!(" ({sequence})") } else { String::new() };
    let replaced = replace_unsafe(name);
    let trimmed = replaced.trim_matches(is_space);
    let stem = match trimmed.len().checked_sub(4).filter(|&cut| trimmed.is_char_boundary(cut)) {
        Some(cut) if trimmed[cut..].eq_ignore_ascii_case(".mp4") => &trimmed[..cut],
        _ => trimmed,
    };

    let short = truncate_bytes(stem, MAX_NAME_BYTES - suffix.len() - ".mp4".len()).trim_matches(is_space).trim_end_matches(['.', ' ']);

    format!("{}{suffix}.mp4", if short.is_empty() { "Export" } else { short })
}

/// 产物类型在项目目录下的子目录
pub fn kind_folder(kind: &str) -> &'static str {
    match kind {
        "video" => "videos",
        "audio" => "audio",
        "export" => "exports",
        _ => "images",
    }
}

fn reveal_in_file_manager(file: &Path) -> std::io::Result<()> {
    use std::process::Command;

    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = Command::new("open");
        command.arg("-R").arg(file);
        command
    };

    #[cfg(target_os = "windows")]
    let mut command = {
        let mut command = Command::new("explorer");
        command.arg(format!("/select,{}", file.display()));
        command
    };

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut command = {
        let mut command = Command::new("xdg-open");
        command.arg(file.parent().unwrap_or(file));
        command
    };

    command.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("shotpoet-local-{name}-{}-{}", std::process::id(), random_hex(4)));
        std::fs::create_dir_all(&directory).unwrap();

        directory
    }

    fn fast() -> LockTiming {
        LockTiming { retry: Duration::from_millis(5), stale: Duration::from_millis(300), timeout: Duration::from_secs(10) }
    }

    async fn selected(name: &str) -> (Arc<Workspace>, PathBuf, PathBuf) {
        let data = scratch(&format!("{name}-data"));
        let root = scratch(&format!("{name}-root"));
        let workspace = Arc::new(Workspace::with_timing(data.clone(), fast()));

        assert_eq!(workspace.choose(root.clone(), false).await.unwrap(), Chosen::Root(root.clone()));

        (workspace, root, data)
    }

    fn put(root: &Path, relative: &str) -> PathBuf {
        let file = root.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"data").unwrap();

        file
    }

    #[test]
    fn folder_name_sanitizes_and_truncates() {
        assert_eq!(folder_name("a/b:c"), "a_b_c");
        assert_eq!(folder_name("..  .hidden. "), "hidden");
        assert_eq!(folder_name(".."), "ShotPoet");
        assert_eq!(folder_name("   "), "ShotPoet");
        assert_eq!(folder_name("\u{1}\u{2}"), "__");

        // 80 个 UTF-16 码元：BMP 字符一个码元，补充平面字符两个码元，不拆开字符
        assert_eq!(folder_name(&"项".repeat(100)).chars().count(), 80);
        assert_eq!(folder_name(&"😀".repeat(100)).chars().count(), 40);
        assert_eq!(folder_name(&format!("{}😀", "a".repeat(79))), "a".repeat(79));

        // 截断后落在点与空格上时继续去掉
        assert_eq!(folder_name(&format!("{}. .", "a".repeat(78))), "a".repeat(78));
    }

    #[test]
    fn export_name_truncates_by_utf8_bytes() {
        assert_eq!(export_name("clip.MP4", 1), "clip.mp4");
        assert_eq!(export_name("  a/b?.mp4  ", 2), "a_b_ (2).mp4");
        assert_eq!(export_name("", 1), "Export.mp4");
        assert_eq!(export_name(".mp4", 3), "Export (3).mp4");

        // 主名至多 240 - 4 字节：汉字三字节，79 个共 237 字节，第 80 个放不下
        let name = export_name(&"汉".repeat(100), 1);
        assert_eq!(name, format!("{}.mp4", "汉".repeat(78)));
        assert!(name.len() <= 240);

        // 带序号时为序号留出字节
        let numbered = export_name(&"汉".repeat(100), 12);
        assert_eq!(numbered, format!("{} (12).mp4", "汉".repeat(77)));
        assert!(numbered.len() <= 240);

        // 截断后落在点与空格上时继续去掉
        assert_eq!(export_name(&format!("{}. ", "a".repeat(235)), 1), format!("{}.mp4", "a".repeat(235)));
        assert_eq!(export_name(&format!("{}.x", "a".repeat(235)), 1), format!("{}.mp4", "a".repeat(235)));
    }

    #[test]
    fn staged_names() {
        assert!(is_staged_name(&format!(".{}.mp4", "0123456789abcdef01234567")));
        assert!(!is_staged_name(&format!(".{}.mp4", "0123456789ABCDEF01234567")));
        assert!(!is_staged_name(".abc.mp4"));
        assert!(!is_staged_name("clip.mp4"));
    }

    #[tokio::test]
    async fn choose_keeps_recent_roots() {
        let data = scratch("choose-data");
        let workspace = Workspace::at(data.clone());
        let roots: Vec<PathBuf> = (0..5).map(|index| scratch(&format!("choose-root-{index}"))).collect();

        assert_eq!(workspace.root().await.unwrap(), None);
        assert_eq!(workspace.choose(roots[0].clone(), true).await.unwrap(), Chosen::Busy);
        assert_eq!(workspace.root().await.unwrap(), None);

        for root in &roots {
            workspace.choose(root.clone(), false).await.unwrap();
        }

        // 重新选回最近用过的根目录时去重，当前的不进列表
        workspace.choose(roots[2].clone(), false).await.unwrap();

        let reloaded = Workspace::at(data);
        assert_eq!(reloaded.root().await.unwrap(), Some(roots[2].clone()));
        assert_eq!(reloaded.recent_roots().await.unwrap(), vec![roots[4].clone(), roots[3].clone(), roots[1].clone()]);
        assert!(reloaded.saving_since().await.unwrap() > 0);
    }

    #[tokio::test]
    async fn disconnected_library_does_not_become_a_local_directory() {
        let (workspace, root, data) = selected("mount").await;
        let id = workspace.verify(&root).await.unwrap();
        let since = workspace.saving_since().await.unwrap();
        let disconnected = root.with_extension("offline");
        fs::rename(&root, &disconnected).await.unwrap();
        assert!(workspace.choose(root.clone(), false).await.is_err());
        assert!(workspace.stage_export("project", b"clip").await.is_err());
        assert!(!root.exists());

        let workspace = Workspace::at(data);
        fs::create_dir(&root).await.unwrap();
        assert!(workspace.output_dir(&root, "project", "image").await.is_err());
        assert!(!root.join(".shotpoet").exists());
        put(&root, ".shotpoet/workspace");
        assert!(workspace.verify(&root).await.is_err());
        fs::remove_dir_all(&root).await.unwrap();
        fs::rename(&disconnected, &root).await.unwrap();
        assert_eq!(workspace.verify(&root).await.unwrap(), id);
        workspace.choose(root, false).await.unwrap();
        assert_eq!(workspace.saving_since().await.unwrap(), since);
    }

    #[tokio::test]
    async fn saving_since_is_recorded_once() {
        let workspace = Workspace::at(scratch("since-data"));
        let first = workspace.saving_since().await.unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;

        assert_eq!(workspace.saving_since().await.unwrap(), first);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_registration_keeps_every_entry() {
        let (first, root, data) = selected("concurrent").await;

        // 同一进程内两个工作区实例模拟共用根目录的不同设备，它们之间只靠索引锁互斥
        let second = Arc::new(Workspace::with_timing(data, fast()));
        let mut tasks = Vec::new();

        for (index, workspace) in [first.clone(), second.clone(), first.clone(), second.clone()].into_iter().enumerate() {
            for item in 0..8 {
                let root = root.clone();
                let workspace = workspace.clone();

                tasks.push(tokio::spawn(async move {
                    let asset = format!("Asset-{index}-{item}");
                    let file = put(&root, &format!("p/images/{asset}.png"));

                    workspace.register(&asset, &file, Some(&root)).await.unwrap();
                }));
            }
        }

        for task in tasks {
            task.await.unwrap();
        }

        let index: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(".shotpoet/index.json")).unwrap()).unwrap();

        assert_eq!(index["assets"].as_object().unwrap().len(), 32);
        assert_eq!(index["assets"]["asset-2-5"], "p/images/Asset-2-5.png");
        assert!(!root.join(".shotpoet/index.lock").exists());
        assert_eq!(std::fs::read_dir(root.join(".shotpoet/assets")).unwrap().count(), 32);

        // 登记文件名按小写存取，大小写不同的标识指向同一项
        assert!(first.locate("ASSET-0-0", Some(&root)).await.unwrap().is_some());
    }

    #[tokio::test]
    async fn stale_lock_is_taken_over_and_live_lock_times_out() {
        let (_, root, data) = selected("stale").await;
        let lock = root.join(".shotpoet/index.lock");
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();

        // 内容与修改时间持续不变的锁视为残留
        std::fs::write(&lock, "dead-device").unwrap();

        let workspace = Workspace::with_timing(data.clone(), fast());
        let file = put(&root, "p/images/a.png");
        let started = Instant::now();

        workspace.register("a", &file, Some(&root)).await.unwrap();
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(!lock.exists());
        assert_eq!(workspace.index(&root).await.unwrap().assets["a"], "p/images/a.png");

        // 内容一直在变的锁不会被接管，等满时限后报错
        std::fs::write(&lock, "busy-0").unwrap();
        let holder = tokio::spawn({
            let lock = lock.clone();
            async move {
                for round in 1..40 {
                    let _ = std::fs::write(&lock, format!("busy-{round}"));
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        });

        let impatient = Workspace::with_timing(
            data,
            LockTiming { retry: Duration::from_millis(5), stale: Duration::from_millis(300), timeout: Duration::from_millis(200) },
        );

        assert!(matches!(impatient.update(&root, |_| {}).await, Err(Error::Locked)));
        holder.await.unwrap();
    }

    #[tokio::test]
    async fn unlock_leaves_a_lock_taken_over_by_another_device() {
        let (workspace, root, _) = selected("unlock").await;
        let token = workspace.lock(&root).await.unwrap();
        let lock = root.join(".shotpoet/index.lock");

        std::fs::write(&lock, "other-device").unwrap();
        Workspace::unlock(&root, &token).await;

        assert_eq!(std::fs::read_to_string(&lock).unwrap(), "other-device");
    }

    #[tokio::test]
    async fn locate_searches_the_given_root_and_rejects_escapes() {
        let (workspace, root, data) = selected("locate").await;
        let older = scratch("locate-older");

        let current = put(&root, "proj/images/aaa.png");
        let previous = put(&older, "other/videos/bbb.mp4");

        workspace.register("aaa", &current, None).await.unwrap();
        workspace.register("bbb", &previous, Some(&older)).await.unwrap();

        // 当前根目录里没有 bbb，之前的根目录里有 aaa 以外的资产
        assert_eq!(workspace.locate("aaa", None).await.unwrap(), Some(normalize(&current)));
        assert_eq!(workspace.locate("bbb", None).await.unwrap(), None);
        assert_eq!(workspace.locate("bbb", Some(&older)).await.unwrap(), Some(normalize(&previous)));
        assert_eq!(workspace.locate("aaa", Some(&older)).await.unwrap(), None);

        // 写法不对的资产标识
        assert_eq!(workspace.locate("../x", None).await.unwrap(), None);
        assert!(matches!(workspace.register("bad id", &current, None).await, Err(Error::InvalidAsset)));

        // 根目录外的文件不能登记
        assert!(matches!(workspace.register("ccc", &previous, None).await, Err(Error::Outside)));

        // 登记文件被改成越出根目录的相对路径时不解析
        std::fs::write(older.join(".shotpoet/assets/bbb"), "../../etc/passwd").unwrap();
        assert_eq!(workspace.locate("bbb", Some(&older)).await.unwrap(), Some(normalize(&previous)));

        // 登记的文件被删后回退到索引；索引的条目同样被删后找不到
        std::fs::remove_file(&current).unwrap();
        assert_eq!(workspace.locate("aaa", None).await.unwrap(), None);

        // 登记文件缺失时按索引
        std::fs::remove_file(older.join(".shotpoet/assets/bbb")).unwrap();
        assert_eq!(workspace.locate("bbb", Some(&older)).await.unwrap(), Some(normalize(&previous)));

        // pin 让 locate 按任务认领时的根目录读取
        workspace.pin("BBB", older.clone());
        assert_eq!(workspace.locate("bbb", None).await.unwrap(), Some(normalize(&previous)));
        workspace.unpin("bbb");
        assert_eq!(workspace.locate("bbb", None).await.unwrap(), None);

        assert_eq!(workspace.missing(&["aaa".to_owned(), "zzz".to_owned()]).await.unwrap(), vec!["aaa".to_owned(), "zzz".to_owned()]);
        assert!(workspace.missing(&["a/b".to_owned()]).await.is_err());
        let _ = data;
    }

    #[tokio::test]
    async fn index_written_by_old_clients_is_read_and_preserved() {
        let (workspace, root, _) = selected("legacy").await;
        let file = put(&root, "p/images/new.png");
        put(&root, "p/images/Old.png");

        std::fs::create_dir_all(root.join(".shotpoet")).unwrap();
        std::fs::write(root.join(".shotpoet/index.json"), r#"{"workspace":"abc123","assets":{"Old":"p/images/Old.png"}}"#).unwrap();

        assert!(workspace.locate("old", Some(&root)).await.unwrap().is_some());

        workspace.register("new", &file, None).await.unwrap();

        let index: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(".shotpoet/index.json")).unwrap()).unwrap();
        assert_eq!(index["assets"]["old"], "p/images/Old.png");
        assert_eq!(index["assets"]["new"], "p/images/new.png");
    }

    #[tokio::test]
    async fn workspace_id_is_stable_and_synced_to_the_index() {
        let (workspace, root, data) = selected("id").await;
        let first = workspace.id(&root).await.unwrap();

        assert_eq!(first.len(), 24);
        assert_eq!(Workspace::at(data.clone()).id(&root).await.unwrap(), first);

        // 索引里的标识与工作区标识文件一致
        let index: serde_json::Value = serde_json::from_slice(&std::fs::read(root.join(".shotpoet/index.json")).unwrap()).unwrap();
        assert_eq!(index["workspace"], first.as_str());

        // 工作区标识文件被写坏（空文件）时，重读用完后改写
        std::fs::write(root.join(".shotpoet/workspace"), "").unwrap();
        let repaired =
            Workspace::with_timing(data.clone(), LockTiming { retry: Duration::from_millis(1), ..fast() }).id(&root).await.unwrap();
        assert_eq!(std::fs::read_to_string(root.join(".shotpoet/workspace")).unwrap(), repaired);

        // 没有工作区标识文件时沿用索引里合法的标识
        std::fs::remove_file(root.join(".shotpoet/workspace")).unwrap();
        std::fs::write(root.join(".shotpoet/index.json"), r#"{"workspace":"legacy42","assets":{}}"#).unwrap();
        assert_eq!(Workspace::at(data).id(&root).await.unwrap(), "legacy42");
    }

    #[tokio::test]
    async fn relocate_copies_files_from_outside_the_root() {
        let (workspace, root, _) = selected("relocate").await;
        let outside = scratch("relocate-outside");
        let picked = put(&outside, "Photo.PNG");

        workspace.relocate("aaa", FileKind::Image, "My: Project", &picked).await.unwrap();

        let located = workspace.locate("aaa", None).await.unwrap().unwrap();
        assert_eq!(located, normalize(&root.join("My_ Project/images/aaa.png")));
        assert!(picked.exists());

        let inner = put(&root, "x/videos/v.mp4");
        workspace.relocate("vvv", FileKind::Video, "ignored", &inner).await.unwrap();
        assert_eq!(workspace.locate("vvv", None).await.unwrap(), Some(normalize(&inner)));
    }

    #[tokio::test]
    async fn export_staging_flow() {
        let (workspace, root, _) = selected("export").await;

        let token = workspace.stage_export("Proj", b"video").await.unwrap();
        let staged = root.join("Proj/exports").join(format!(".{token}.mp4"));
        assert!(staged.exists());

        // 暂存期间不能更换根目录
        assert_eq!(workspace.choose(root.clone(), false).await.unwrap(), Chosen::Busy);

        // 同名文件已存在时追加序号，不覆盖
        std::fs::write(root.join("Proj/exports/Final.mp4"), b"old").unwrap();
        let committed = workspace.commit_export(&token, "exp1", "Final.mp4").await.unwrap();

        assert_eq!(committed, Committed { file: root.join("Proj/exports/Final (2).mp4"), manual: false });
        assert_eq!(std::fs::read(&committed.file).unwrap(), b"video");
        assert_eq!(std::fs::read(root.join("Proj/exports/Final.mp4")).unwrap(), b"old");
        assert!(!staged.exists());
        assert_eq!(workspace.locate("exp1", None).await.unwrap(), Some(normalize(&committed.file)));
        assert!(matches!(workspace.commit_export(&token, "exp1", "x").await, Err(Error::NotStaged)));

        // 资产标识不合法时文件已改名，但要手动处理
        let token = workspace.stage_export("Proj", b"video2").await.unwrap();
        let committed = workspace.commit_export(&token, "bad id", "Second").await.unwrap();
        assert!(committed.manual);
        assert!(committed.file.ends_with("Second.mp4"));

        // 丢弃与保留
        let dropped = workspace.stage_export("Proj", b"x").await.unwrap();
        let dropped_file = root.join("Proj/exports").join(format!(".{dropped}.mp4"));
        workspace.discard_export(&dropped, false).await;
        assert!(!dropped_file.exists());

        let kept = workspace.stage_export("Proj", b"x").await.unwrap();
        let kept_file = root.join("Proj/exports").join(format!(".{kept}.mp4"));
        workspace.discard_export(&kept, true).await;
        assert!(kept_file.exists());
        assert!(matches!(workspace.choose(root.clone(), false).await.unwrap(), Chosen::Root(_)));
    }

    #[tokio::test]
    async fn clean_staged_exports_removes_only_expired_unregistered_files() {
        let (workspace, root, _) = selected("clean").await;
        let old = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        let age = |file: &Path, time: SystemTime| std::fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();

        let expired = put(&root, "P/exports/.000000000000000000000001.mp4");
        let fresh = put(&root, "P/exports/.000000000000000000000002.mp4");
        let registered = put(&root, "P/exports/.000000000000000000000003.mp4");
        let indexed = put(&root, "P/exports/.000000000000000000000004.mp4");
        let formal = put(&root, "P/exports/Final.mp4");
        let kept = put(&root, "P/exports/.000000000000000000000005.mp4");

        for file in [&expired, &registered, &indexed, &formal, &kept] {
            age(file, old);
        }

        workspace.register("reg", &registered, None).await.unwrap();
        std::fs::remove_file(root.join(".shotpoet/assets/reg")).unwrap();
        std::fs::write(root.join(".shotpoet/assets/idx"), "P/exports/.000000000000000000000004.mp4").unwrap();
        workspace.change_settings(|settings| settings.kept_exports = Some(vec![kept.clone()])).await.unwrap();

        workspace.clean_staged_exports().await.unwrap();

        assert!(!expired.exists());
        for file in [&fresh, &registered, &indexed, &formal, &kept] {
            assert!(file.exists(), "{} should stay", file.display());
        }
    }
}
