//! 存储的「assets」部分：资产阶段的状态与云端动作，写成 `impl AppStore` 的方法

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    future::Future,
    time::{Duration, Instant},
};

use shotpoet_core::agent::{
    Asset, AssetCancel, AssetPatch, AssetQuote, LibraryImage, MediaSource, Mention, MessageInput, Output, Version, Workspace as Board,
};
use shotpoet_local::FileKind;

use super::*;
use crate::i18n::{t, translate_server};

pub mod characters;

/// 生成请求返回后等待生成中的版本出现的最长时间
const LAUNCH_WAIT: Duration = Duration::from_secs(10);

/// 提示条至少显示的时间与每个字符延长的时间、上限
const TOAST_MIN: u64 = 1600;
const TOAST_STEP: u64 = 80;
const TOAST_MAX: u64 = 5000;

/// 一条提示：`success` 带勾选图标
#[derive(Clone, Debug)]
pub struct Toast {
    pub id: u64,
    pub text: String,
    pub success: bool,
}

/// 打开资产详情窗的请求：`version` 为先显示的版本，`edit` 为打开时就展开 AI 修改
#[derive(Clone, Debug)]
pub struct OpenRequest {
    pub key: String,
    pub version: Option<i64>,
    pub edit: bool,
}

/// 资源库里可选的图片
#[derive(Default)]
pub struct Library {
    pub images: Vec<LibraryImage>,
    pub loading: bool,
    pub failed: bool,
    pub count: usize,
    pub scroll: ScrollHandle,
    request: u64,
}

/// 资产卡生成状态的逐帧记录：生成中的版本、刚完成时停在 100% 的片刻与占位淡出
#[derive(Default)]
pub struct Track {
    pub pending: Option<String>,
    pub finished_at: Option<Instant>,
    pub active_until: Option<Instant>,
    pub last_progress: f32,
    /// 说明区是否已有内容与它出现的时刻
    pub described: bool,
    pub described_at: Option<Instant>,
    /// 阶段文案的序号与切换的时刻
    pub phase: usize,
    pub phase_from: usize,
    pub phase_at: Option<Instant>,
}

/// 进度到 100% 后停留的时长
pub const FINISH_HOLD: Duration = Duration::from_millis(600);
/// 占位淡出的时长
pub const COVER_FADE: Duration = Duration::from_millis(500);

#[derive(Default)]
pub struct AssetsState {
    /// 各资产生成一张图的报价，读取失败时为空
    pub quotes: Option<HashMap<String, AssetQuote>>,
    quote_id: u64,
    quoted: Option<(String, i64)>,
    pub launching: HashSet<String>,
    pub cancelling: HashSet<String>,
    /// 等用户确认不退积分的取消
    pub confirm_cancel: Option<String>,
    /// 各模型的平均耗时（毫秒），0 为没有记录
    pub durations: HashMap<String, i64>,
    requested: HashSet<String>,
    /// 本机找不到文件的产物标识
    pub missing: HashSet<String>,
    /// 原文件在云端、本机文件夹里有保存副本的产物标识
    pub copies: HashSet<String>,
    pub paths: Arc<HashMap<String, std::path::PathBuf>>,
    checked: String,
    check_id: u64,
    pub relocating: HashSet<String>,
    pub toast: Option<Toast>,
    toast_id: u64,
    pub open: Option<OpenRequest>,
    pub library: Library,
    pub characters: characters::Characters,
    /// 新建资产进行中
    pub creating: bool,
    /// 添加版本进行中的资产
    pub adding: HashSet<String>,
    pub deleting: bool,
    /// 删除前查询到的引用这个资产的段落：（资产，段落）
    pub delete_probe: Option<(String, Vec<String>)>,
    /// 每个资产卡的逐帧记录，渲染时更新
    pub tracks: RefCell<HashMap<String, Track>>,
    /// 保存提示词进行中的版本
    pub saving_prompt: HashSet<String>,
}

/// 站内缩略图按长边向上取服务端支持的尺寸，本机键与带查询串的地址原样返回
pub fn thumb(url: &str, edge: u32) -> String {
    if url.contains('?') || !(url.starts_with("/api/files/") || url.starts_with("/api/canvas/shared/")) {
        return url.to_owned();
    }
    let edge = [320, 640, 1024, 2048].into_iter().find(|size| *size >= edge).unwrap_or(2048);
    format!("{url}?w={edge}&format=webp")
}

/// 版本对应的文件：产物与是否缺失；`local_copy` 为真表示原文件在云端、本机有保存的副本
#[derive(Clone, Debug, Default)]
pub struct VersionMedia {
    pub output: Option<Output>,
    pub missing: bool,
    pub local_copy: bool,
}

impl VersionMedia {
    /// 原文件在本机却找不到
    pub fn local_missing(&self, state: &AssetsState) -> bool {
        self.output.as_ref().is_some_and(|output| output.location.as_deref() == Some("local") && state.missing.contains(&output.id))
    }

    fn on_disk(&self) -> bool {
        self.output.as_ref().is_some_and(|output| output.location.as_deref() == Some("local")) || self.local_copy
    }

    /// 预览图的缓存键：本机文件为 `local:<标识>`，其余为长边 `edge` 的缩略图地址
    pub fn image_key(&self, edge: u32) -> Option<String> {
        let output = self.output.as_ref()?;

        if self.on_disk() {
            return Some(format!("local:{}", output.id));
        }

        output.image.clone().or_else(|| output.file.clone()).map(|url| thumb(&url, edge))
    }

    /// 大图的缓存键：长边 2048 的预览图
    pub fn file_key(&self) -> Option<String> {
        self.image_key(2048)
    }
}

/// 版本的文件：来自生成时按序号取产物，来自上传时按产物标识取
pub fn media_of(board: &Board, state: &AssetsState, version: &Version) -> VersionMedia {
    let output = if let Some(key) = version.generation.as_deref() {
        board.generations.iter().find(|item| item.key == key).and_then(|item| item.outputs.get(version.output.unwrap_or(0).max(0) as usize))
    } else if let Some(id) = version.upload.as_deref() {
        board.uploads.iter().map(|upload| &upload.output).find(|output| output.id == id)
    } else {
        None
    };

    let Some(output) = output else {
        return VersionMedia {
            output: None,
            missing: version.status == "missing" || version.generation.is_some() || version.upload.is_some(),
            local_copy: false,
        };
    };
    let missing = version.status == "missing" || output.deleted_at.is_some() || state.missing.contains(&output.id);

    VersionMedia { output: Some(output.clone()), missing, local_copy: state.copies.contains(&output.id) }
}

/// 资产的当前版本：`current` 指向的版本，找不到时为最后一个
pub fn current_version(asset: &Asset) -> Option<&Version> {
    asset.versions.iter().find(|version| version.number == asset.current).or(asset.versions.last())
}

/// 生成中的最新版本
pub fn pending_version(asset: &Asset) -> Option<&Version> {
    asset.versions.iter().rfind(|version| version.status == "pending")
}

/// 资产出现的集的编号：参考主体或提示词引用了它的段落所在的集，从小到大
pub fn asset_episodes(board: &Board) -> HashMap<String, Vec<i64>> {
    let numbers: HashMap<&str, i64> = board.episodes.iter().map(|episode| (episode.key.as_str(), episode.number)).collect();
    let mut found: HashMap<String, std::collections::BTreeSet<i64>> = HashMap::new();

    for shot in &board.shots {
        let Some(number) = numbers.get(shot.episode.as_str()) else { continue };

        for key in shot.assets.iter().cloned().chain(mentioned_assets(&shot.prompt)) {
            found.entry(key).or_default().insert(*number);
        }
    }

    found.into_iter().map(|(key, set)| (key, set.into_iter().collect())).collect()
}

/// 提示词里 `@资产名` 引用的资产标识：旧客户端把引用写成 `[@名称](asset:<标识>)`
fn mentioned_assets(prompt: &str) -> Vec<String> {
    let mut keys = Vec::new();
    let mut rest = prompt;

    while let Some(start) = rest.find("(asset:") {
        let tail = &rest[start + 7..];
        let end = tail.find(')').unwrap_or(tail.len());

        keys.push(tail[..end].to_owned());
        rest = &tail[end..];
    }

    keys
}

/// 积分余额与成员本月剩余额度中较小的
pub fn spendable(board: &Board) -> i64 {
    board.member_left.map_or(board.credits, |left| board.credits.min(left))
}

/// 服务端给出原因时用原因，否则用调用方的提示
pub fn failure_text(error: &Error, fallback: &str) -> String {
    match error {
        Error::Status { message, .. }
        | Error::PaymentRequired { message }
        | Error::RateLimited { message, .. }
        | Error::Server(message)
            if !message.is_empty() =>
        {
            translate_server(message)
        }
        _ => fallback.to_owned(),
    }
}

/// RFC 3339 时间转 Unix 毫秒
pub fn parse_millis(value: &str) -> Option<i64> {
    let parsed = time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339).ok()?;

    Some((parsed.unix_timestamp_nanos() / 1_000_000) as i64)
}

/// 没有平均耗时记录时的估算
const FALLBACK_MS: f64 = 60_000.0;

/// 生成进度：平均耗时内按 ease-out 曲线走到 90%，之后按指数逼近 95%
pub fn estimate_progress(elapsed_ms: f64, expected_ms: f64) -> f32 {
    let x = elapsed_ms.max(0.0) / expected_ms;

    (if x <= 1.0 { 90.0 * (1.0 - (1.0 - x).powi(2)) } else { 90.0 + 5.0 * (1.0 - (-(x - 1.0) * 1.5).exp()) }) as f32
}

/// 运行云端请求，完成后回到存储更新
fn run<T, F>(cx: &mut Context<AppStore>, work: F, done: impl FnOnce(&mut AppStore, Result<T, Error>, &mut Context<AppStore>) + 'static)
where
    T: Send + 'static,
    F: Future<Output = Result<T, Error>> + Send + 'static,
{
    cx.spawn(async move |this, cx| {
        let Ok(result) = shotpoet_core::spawn(work).await else { return };
        let _ = this.update(cx, |this, cx| done(this, result, cx));
    })
    .detach();
}

impl AppStore {
    /// 提示条：至少显示 1.6 秒，较长的提示按每字 80 毫秒延长，最长 5 秒
    pub fn assets_toast(&mut self, text: impl Into<String>, success: bool, cx: &mut Context<Self>) {
        let text = translate_server(&text.into());
        let id = self.assets.toast_id + 1;
        let wait = (text.chars().count() as u64 * TOAST_STEP).clamp(TOAST_MIN, TOAST_MAX);

        self.assets.toast_id = id;
        self.assets.toast = Some(Toast { id, text, success });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(wait)).await;
            let _ = this.update(cx, |this, cx| {
                if this.assets.toast.as_ref().is_some_and(|toast| toast.id == id) {
                    this.assets.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 工作台变化后：重新报价、检查本机文件、读取各版本的预览图与生成用的模型耗时
    pub fn assets_changed(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let marker = (board.project.key.clone(), board.project.version);

        if self.assets.quoted.as_ref() != Some(&marker) {
            self.assets.quoted = Some(marker);
            self.assets_requote(cx);
        }

        self.check_local_files(cx);
        self.sync_version_images(cx);
        self.load_durations(cx);
    }

    /// 读取全部资产的报价：读取期间保留上一次的结果，只采用最近一次请求的结果
    pub fn assets_requote(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();

        self.assets.quote_id += 1;
        let id = self.assets.quote_id;

        run(cx, async move { client.quote_assets(&project).await }, move |this, result, cx| {
            if this.assets.quote_id != id {
                return;
            }

            this.assets.quotes = result.ok().map(|list| list.into_iter().map(|quote| (quote.asset.clone(), quote)).collect());
            cx.notify();
        });
    }

    /// 生成中的版本所用模型的平均耗时，每个模型只读取一次
    fn load_durations(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let models: Vec<String> = board
            .assets
            .iter()
            .flat_map(|asset| asset.versions.iter())
            .filter(|version| version.status == "pending")
            .filter_map(|version| board.generations.iter().find(|item| Some(item.key.as_str()) == version.generation.as_deref()))
            .map(|generation| generation.model.clone())
            .filter(|model| !model.is_empty() && !self.assets.requested.contains(model))
            .collect();

        for model in models {
            if !self.assets.requested.insert(model.clone()) {
                continue;
            }

            let client = self.client.clone();
            let name = model.clone();

            run(cx, async move { client.model_durations(&[name.as_str()]).await }, move |this, result, cx| {
                match result {
                    Ok(map) => {
                        this.assets.durations.insert(model.clone(), map.get(&model).copied().unwrap_or(0));
                    }
                    Err(_) => {
                        this.assets.requested.remove(&model);
                    }
                }
                cx.notify();
            });
        }
    }

    /// 生成中版本所用模型的平均耗时（毫秒），没有记录时按 60 秒估算
    pub fn expected_ms(&self, version: &Version) -> f64 {
        let model = self
            .board
            .as_ref()
            .and_then(|board| board.generations.iter().find(|item| Some(item.key.as_str()) == version.generation.as_deref()))
            .map(|generation| generation.model.clone());
        let known = model.and_then(|model| self.assets.durations.get(&model).copied()).unwrap_or(0);

        if known > 0 { known as f64 } else { FALLBACK_MS }
    }

    /// 生成中版本按创建时间推算的进度
    pub fn version_progress(&self, version: &Version) -> f32 {
        let created = parse_millis(&version.created_at).unwrap_or(0);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64);

        estimate_progress((now - created) as f64, self.expected_ms(version))
    }

    pub fn media(&self, version: &Version) -> VersionMedia {
        match self.board.as_ref() {
            Some(board) => media_of(board, &self.assets, version),
            None => VersionMedia::default(),
        }
    }

    pub(crate) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        self.library_revision += 1;
        self.assets.checked.clear();
        self.check_local_files(cx);
    }

    /// 工作台、资源库或共享索引变化时在后台读取文件位置
    pub fn check_local_files(&mut self, cx: &mut Context<Self>) {
        let (Some(local), Some(board)) = (self.local.clone(), self.board.as_ref()) else { return };
        let outputs: Vec<&Output> = board
            .generations
            .iter()
            .flat_map(|generation| generation.outputs.iter())
            .chain(board.uploads.iter().map(|upload| &upload.output))
            .collect();
        let mut ids: Vec<String> =
            outputs.iter().filter(|output| output.location.as_deref() == Some("local")).map(|output| output.id.clone()).collect();
        let mut clouds: Vec<String> = outputs
            .iter()
            .filter(|output| output.location.as_deref() != Some("local") && (output.cloud_file.is_some() || output.file.is_some()))
            .map(|output| output.id.clone())
            .collect();

        ids.sort();
        ids.dedup();
        clouds.sort();
        clouds.dedup();

        let key = format!("{:?}|{}|{}", self.root, ids.join(","), clouds.join(","));

        if self.assets.checked == key {
            return;
        }

        self.assets.checked = key;
        self.assets.check_id += 1;
        let check_id = self.assets.check_id;
        if ids.is_empty() && clouds.is_empty() {
            self.assets.missing.clear();
            self.assets.copies.clear();
            self.assets.paths = Default::default();
            return;
        }

        cx.spawn(async move |this, cx| {
            let workspace = local.workspace.clone();
            let found = shotpoet_core::spawn(async move {
                let mut paths = HashMap::new();
                if let Ok(Some(root)) = workspace.root().await
                    && workspace.verify(&root).await.is_ok()
                {
                    for id in ids.iter().chain(&clouds) {
                        if let Ok(Some(path)) = workspace.locate(id, Some(&root)).await {
                            paths.insert(id.clone(), path);
                        }
                    }
                }
                let missing: HashSet<_> = ids.into_iter().filter(|id| !paths.contains_key(id)).collect();
                let copies: HashSet<_> = clouds.into_iter().filter(|id| paths.contains_key(id)).collect();
                (paths, missing, copies)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if this.assets.check_id != check_id {
                    return;
                }
                if let Ok((paths, list, copies)) = found {
                    let changed: Vec<String> =
                        paths.iter().filter(|(id, path)| this.assets.paths.get(*id) != Some(*path)).map(|(id, _)| id.clone()).collect();
                    this.assets.paths = Arc::new(paths);
                    this.assets.missing = list;
                    this.assets.copies = copies;

                    // 找回的文件与新保存的副本重新读取
                    for id in changed {
                        this.reload_local_image(&id, cx);
                    }
                    this.sync_version_images(cx);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 读取各资产全部版本的预览图（本机产物读本机文件）
    pub(crate) fn sync_version_images(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.board.as_ref() else { return };
        let keys: Vec<String> = board
            .assets
            .iter()
            .flat_map(|asset| asset.versions.iter())
            .filter(|version| version.status == "ready")
            .filter_map(|version| {
                let media = media_of(board, &self.assets, version);

                Some([media.image_key(320)?, media.image_key(640)?])
            })
            .flatten()
            .collect();

        for key in keys {
            self.load_image(&key, cx);
        }
    }

    /// 读取一张图并放进预览图缓存，已读取或在读取中的不重复
    pub fn load_image(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.images.claim(key) {
            return;
        }

        self.fetch_image(key.to_owned(), cx);
    }

    fn fetch_image(&mut self, key: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let local = self.local.clone();

        cx.spawn(async move |this, cx| {
            let name = key.clone();
            let result = shotpoet_core::spawn(async move {
                if let Some(id) = name.strip_prefix("local:") {
                    let local = local.ok_or_else(|| Error::Server(String::new()))?;
                    let path = local.workspace.locate(id, None).await.ok().flatten().ok_or_else(|| Error::Server(String::new()))?;
                    let bytes = std::fs::read(path)?;

                    return Ok((bytes, None));
                }

                client.bytes(&name).await
            })
            .await;
            let image = match result {
                Ok(Ok((bytes, content_type))) => images::decode(bytes, content_type.as_deref()),
                _ => None,
            };

            let _ = this.update(cx, |this, cx| {
                this.images.finish(&key, image);
                cx.notify();
            });
        })
        .detach();
    }

    /// 本机文件找回或重新指定后重新读取
    fn reload_local_image(&mut self, id: &str, cx: &mut Context<Self>) {
        let key = format!("local:{id}");

        if self.images.get(&key).is_some() {
            self.fetch_image(key, cx);
        }
    }

    /// 重新读取工作台，读取后回调
    pub fn refresh_board(&mut self, cx: &mut Context<Self>, then: impl FnOnce(&mut AppStore, &mut Context<Self>) + 'static) {
        let Some(project) = self.project.clone() else { return };
        let client = self.client.clone();
        let epoch = self.epoch;

        run(cx, async move { client.workspace(&project).await }, move |this, result, cx| {
            if this.epoch != epoch {
                return;
            }

            if let Ok(board) = result {
                this.set_board(board, cx);
            }

            then(this, cx);
        });
    }

    fn set_board(&mut self, board: Board, cx: &mut Context<Self>) {
        self.board = Some(board);
        self.rebuild_sources();
        self.prefetch(cx);
        self.assets_changed(cx);
        cx.notify();
    }

    /// 先改本地工作台里的一个资产
    fn patch_asset(&mut self, key: &str, change: impl FnOnce(&mut Asset)) {
        if let Some(asset) = self.board.as_mut().and_then(|board| board.assets.iter_mut().find(|asset| asset.key == key)) {
            change(asset);
        }
    }

    fn asset(&self, key: &str) -> Option<&Asset> {
        self.board.as_ref()?.assets.iter().find(|asset| asset.key == key)
    }

    fn asset_response<T>(&mut self, epoch: u64, result: &Result<T, Error>, cx: &mut Context<Self>) -> bool {
        if matches!(result, Err(Error::Unauthorized)) {
            cx.emit(SessionExpired);
            return false;
        }
        if self.epoch != epoch || self.asset_project().is_none() {
            return false;
        }
        if matches!(result, Err(Error::Status { status: 403 | 404, .. })) {
            self.recheck_agent_access(cx);
        }
        true
    }

    /// 不经计划卡直接生成资产图：成功后切到写入生成块的对话并重新读取工作台，等生成中的版本出现；失败时提示原因；结束后重新报价
    pub fn asset_generate(&mut self, key: &str, expected: i64, cx: &mut Context<Self>) {
        if !self.assets.launching.insert(key.to_owned()) {
            return;
        }

        cx.notify();

        let client = self.client.clone();
        let session = self.session.as_ref().map(|session| session.key.clone());
        let asset = key.to_owned();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let target = asset.clone();
            let result = shotpoet_core::spawn(async move { client.generate_asset(&target, session.as_deref(), expected).await }).await;

            match result {
                Ok(Ok(next)) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.epoch == epoch
                            && this.session.as_ref().map(|session| session.key.as_str()) != Some(next.as_str())
                            && !next.is_empty()
                        {
                            this.select_session(&next, cx);
                        }
                    });

                    let deadline = Instant::now() + LAUNCH_WAIT;

                    loop {
                        let reloaded = this.update(cx, |this, cx| this.refresh_board(cx, |_, _| {}));
                        if reloaded.is_err() {
                            return;
                        }

                        cx.background_executor().timer(Duration::from_millis(400)).await;

                        let ready = this
                            .update(cx, |this, _| this.asset(&asset).is_some_and(|item| pending_version(item).is_some()))
                            .unwrap_or(true);
                        if ready || Instant::now() >= deadline {
                            break;
                        }
                    }
                }
                Ok(Err(error)) => {
                    let _ =
                        this.update(cx, |this, cx| this.assets_toast(failure_text(&error, &t("agent.assets.generateFailed")), false, cx));
                }
                Err(_) => {}
            }

            let _ = this.update(cx, |this, cx| {
                this.assets.launching.remove(&asset);
                this.assets_requote(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 取消生成：成功后重新读取工作台；已向上游发出请求的不退积分，记下这个资产等用户确认后再取消
    pub fn asset_cancel(&mut self, key: &str, confirmed: bool, cx: &mut Context<Self>) {
        if !self.assets.cancelling.insert(key.to_owned()) {
            return;
        }

        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();

        run(cx, async move { client.cancel_asset_generation(&target, confirmed).await }, move |this, result, cx| {
            this.assets.cancelling.remove(&asset);

            match result {
                Ok(AssetCancel::Cancelled) => this.refresh_board(cx, |_, _| {}),
                Ok(AssetCancel::NeedsConfirmation) => this.assets.confirm_cancel = Some(asset),
                Err(error) => this.assets_toast(failure_text(&error, &t("agent.assets.cancelFailed")), false, cx),
            }

            this.assets_requote(cx);
            cx.notify();
        });
    }

    /// 新建资产并打开详情窗：空资产直接展开 AI 修改，带来源的作为第 1 版
    pub fn asset_create(&mut self, kind: &str, source: Option<MediaSource>, cx: &mut Context<Self>) {
        self.create_named_asset(kind, source, String::new(), String::new(), cx);
    }

    fn create_named_asset(&mut self, kind: &str, source: Option<MediaSource>, name: String, description: String, cx: &mut Context<Self>) {
        let Some(project) = self.asset_project().map(str::to_owned) else { return };

        if self.assets.creating {
            return;
        }

        self.assets.creating = true;
        cx.notify();

        let client = self.client.clone();
        let epoch = self.epoch;
        let kind = kind.to_owned();
        let empty = source.is_none();

        let create = async move {
            let mut asset = client.create_asset(&project, &kind, &name, source.as_ref()).await?;
            let mut warning = None;
            if !description.is_empty() {
                let patch = AssetPatch { description: Some(description.clone()), ..Default::default() };
                match client.update_asset(&asset.key, &patch).await {
                    Ok(()) => asset.description = description,
                    Err(error) => warning = Some(error),
                }
            }
            Ok((asset, warning))
        };
        run(cx, create, move |this, result, cx| {
            this.assets.creating = false;
            cx.notify();
            if let Ok((_, Some(Error::Unauthorized))) = &result {
                cx.emit(SessionExpired);
                return;
            }
            if !this.asset_response(epoch, &result, cx) {
                return;
            }

            match result {
                Ok((asset, warning)) => {
                    let key = asset.key.clone();

                    if let Some(board) = this.board.as_mut()
                        && !board.assets.iter().any(|item| item.key == key)
                    {
                        board.assets.push(asset);
                    }

                    this.refresh_board(cx, |_, _| {});
                    this.assets.open = Some(OpenRequest { key, version: None, edit: empty });
                    if warning.is_some() {
                        this.assets_toast(t("canvasLibrary.descriptionFailed"), false, cx);
                    }
                }
                Err(error) => {
                    this.assets_toast(failure_text(&error, &t("agent.assets.createFailed")), false, cx);
                }
            }
        });
    }

    /// 修改资产的字段：先改本地再请求，失败时恢复并提示
    pub fn asset_update(&mut self, key: &str, patch: AssetPatch, cx: &mut Context<Self>) {
        let Some(previous) = self.asset(key).cloned() else { return };
        let renaming = patch.name.is_some();
        let apply = |asset: &mut Asset, patch: &AssetPatch| {
            if let Some(value) = &patch.name {
                asset.name = value.clone();
            }
            if let Some(value) = &patch.description {
                asset.description = value.clone();
            }
            if let Some(value) = &patch.tags {
                asset.tags = value.clone();
            }
            if let Some(value) = &patch.style {
                asset.style = value.clone();
            }
            if let Some(value) = &patch.medium {
                asset.medium = value.clone();
            }
            if let Some(value) = &patch.layout {
                asset.layout = value.clone();
            }
        };

        self.patch_asset(key, |asset| apply(asset, &patch));
        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let sent = patch.clone();

        run(cx, async move { client.update_asset(&asset, &sent).await }, move |this, result, cx| {
            match result {
                Ok(()) => this.refresh_board(cx, |_, _| {}),
                Err(error) => {
                    let key = previous.key.clone();

                    this.patch_asset(&key, |asset| {
                        apply(
                            asset,
                            &AssetPatch {
                                name: patch.name.as_ref().map(|_| previous.name.clone()),
                                description: patch.description.as_ref().map(|_| previous.description.clone()),
                                tags: patch.tags.as_ref().map(|_| previous.tags.clone()),
                                style: patch.style.as_ref().map(|_| previous.style.clone()),
                                medium: patch.medium.as_ref().map(|_| previous.medium.clone()),
                                layout: patch.layout.as_ref().map(|_| previous.layout.clone()),
                            },
                        )
                    });
                    let fallback = t(if renaming { "agent.assets.renameFailed" } else { "agent.assets.updateFailed" });
                    this.assets_toast(failure_text(&error, &fallback), false, cx);
                }
            }
            cx.notify();
        });
    }

    /// 使用某个版本：先改本地，失败时恢复并提示
    pub fn asset_use_version(&mut self, key: &str, number: i64, cx: &mut Context<Self>) {
        let Some(previous) = self.asset(key).map(|asset| asset.current) else { return };

        self.patch_asset(key, |asset| asset.current = number);
        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();

        run(cx, async move { client.set_asset_version(&target, number).await }, move |this, result, cx| {
            match result {
                Ok(()) => this.refresh_board(cx, |_, _| {}),
                Err(error) => {
                    this.patch_asset(&asset, |item| item.current = previous);
                    this.assets_toast(failure_text(&error, &t("agent.assets.useFailed")), false, cx);
                }
            }
            cx.notify();
        });
    }

    /// 加一个版本并设为当前：上传文件或从资源库选图；读取失败时先把版本写进本地
    pub fn asset_add_version(&mut self, key: &str, source: MediaSource, cx: &mut Context<Self>) {
        if self.asset_project().is_none() || self.asset(key).is_none() || !self.assets.adding.insert(key.to_owned()) {
            return;
        }

        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();
        let epoch = self.epoch;

        run(cx, async move { client.add_asset_version(&target, &source).await }, move |this, result, cx| {
            this.assets.adding.remove(&asset);
            if !this.asset_response(epoch, &result, cx) || this.asset(&asset).is_none() {
                cx.notify();
                return;
            }

            match result {
                Ok(version) => {
                    let number = version.number;
                    let key = version.key.clone();

                    this.patch_asset(&asset, |item| {
                        if !item.versions.iter().any(|entry| entry.key == key) {
                            item.versions.push(version);
                        }
                        item.current = number;
                    });
                    this.refresh_board(cx, |_, _| {});
                }
                Err(error) => this.assets_toast(failure_text(&error, &t("agent.assets.uploadFailed")), false, cx),
            }
            cx.notify();
        });
    }

    /// 保存版本的提示词，成功后换上服务端返回的内容；`done` 带回是否保存成功
    pub fn asset_save_prompt(&mut self, key: &str, number: i64, prompt: String, cx: &mut Context<Self>) {
        let marker = format!("{key}:{number}");

        if !self.assets.saving_prompt.insert(marker.clone()) {
            return;
        }

        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();

        run(cx, async move { client.update_asset_version_prompt(&target, number, &prompt).await }, move |this, result, cx| {
            this.assets.saving_prompt.remove(&marker);

            match result {
                Ok(saved) => this.patch_asset(&asset, |item| {
                    if let Some(version) = item.versions.iter_mut().find(|version| version.number == number) {
                        version.prompt = saved.prompt;
                    }
                }),
                Err(error) => this.assets_toast(failure_text(&error, &t("agent.assets.saveFailed")), false, cx),
            }
            cx.notify();
        });
    }

    /// 删除前先查询引用这个资产的段落
    pub fn asset_delete_probe(&mut self, key: &str, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();

        run(cx, async move { client.delete_asset(&target, true).await }, move |this, result, cx| {
            match result {
                Ok(shots) => this.assets.delete_probe = Some((asset, shots)),
                Err(error) => this.assets_toast(failure_text(&error, &t("agent.assets.deleteFailed")), false, cx),
            }
            cx.notify();
        });
    }

    /// 删除资产：成功后从本地工作台移除，段落里对它的引用随之去掉
    pub fn asset_delete(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.assets.deleting {
            return;
        }

        self.assets.deleting = true;
        cx.notify();

        let client = self.client.clone();
        let asset = key.to_owned();
        let target = key.to_owned();

        run(cx, async move { client.delete_asset(&target, false).await }, move |this, result, cx| {
            this.assets.deleting = false;

            match result {
                Ok(_) => {
                    this.assets.delete_probe = None;

                    if let Some(board) = this.board.as_mut() {
                        board.assets.retain(|item| item.key != asset);
                        this.selection.prune(board);

                        for shot in &mut board.shots {
                            shot.assets.retain(|item| item != &asset);
                        }
                    }

                    this.refresh_board(cx, |_, _| {});
                }
                Err(error) => this.assets_toast(failure_text(&error, &t("agent.assets.deleteFailed")), false, cx),
            }
            cx.notify();
        });
    }

    /// 为本机找不到文件的产物重新指定文件：选定后复制或登记到工作目录，再重新检查；失败时提示
    pub fn asset_relocate(&mut self, output: &str, cx: &mut Context<Self>) {
        let (Some(local), Some(board)) = (self.local.clone(), self.board.as_ref()) else { return };
        let project = board.project.name.clone();
        let id = output.to_owned();

        if !self.assets.relocating.insert(id.clone()) {
            return;
        }

        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });

        cx.spawn(async move |this, cx| {
            let chosen = picked.await;
            let Ok(Ok(Some(paths))) = chosen else {
                let _ = this.update(cx, |this, cx| {
                    this.assets.relocating.remove(&id);
                    cx.notify();
                });
                return;
            };
            let Some(path) = paths.into_iter().next() else { return };

            let target = id.clone();
            let result =
                shotpoet_core::spawn(async move { local.workspace.relocate(&target, FileKind::Image, &project, &path).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.assets.relocating.remove(&id);

                if matches!(result, Ok(Ok(()))) {
                    this.assets.missing.remove(&id);
                    this.assets.checked.clear();
                    this.reload_local_image(&id, cx);
                    this.check_local_files(cx);
                } else {
                    this.assets_toast(t("agent.local.relocateFailed"), false, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// 带着对一个资产的引用向当前对话发一条消息，成功后回调；没有对话时先新建
    pub fn asset_ask(
        &mut self,
        key: &str,
        text: String,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut AppStore, bool, &mut Context<Self>) + 'static,
    ) {
        let text = text.trim().to_owned();

        if text.is_empty() {
            return done(self, false, cx);
        }

        let Some(session) = self.session.as_ref().map(|session| session.key.clone()) else { return done(self, false, cx) };
        let client = self.client.clone();
        let input =
            MessageInput { text, mentions: vec![Mention { asset: Some(key.to_owned()), ..Default::default() }], ..Default::default() };
        let epoch = self.epoch;

        run(cx, async move { client.post_message(&session, &input, Vec::new()).await }, move |this, result, cx| {
            match result {
                Ok(message) => {
                    if this.epoch == epoch && !this.messages.iter().any(|item| item.seq == message.seq) {
                        this.messages.push(message);
                        this.messages.sort_by_key(|message| message.seq);
                    }
                    cx.emit(StoreEvent::ScrollToBottom);
                    done(this, true, cx);
                }
                Err(error) => {
                    this.assets_toast(failure_text(&error, &t("agent.composer.sendFailed")), false, cx);
                    done(this, false, cx);
                }
            }
            cx.notify();
        });
    }

    /// 打开选图弹层时读取当前工作区的图片
    pub fn load_library(&mut self, cx: &mut Context<Self>) {
        if self.asset_project().is_none() {
            return;
        }
        let request = self.assets.library.request + 1;
        self.assets.library = Library { loading: true, request, ..Default::default() };
        let client = self.client.clone();
        let epoch = self.epoch;
        cx.notify();

        run(cx, async move { client.library_images().await }, move |this, result, cx| {
            if this.assets.library.request != request {
                return;
            }
            this.assets.library.loading = false;
            cx.notify();
            if !this.asset_response(epoch, &result, cx) {
                this.assets.library.failed = true;
                return;
            }
            match result {
                Ok(images) => {
                    this.assets.library.images = images;
                    this.next_library_page(cx);
                }
                Err(_) => {
                    this.assets.library.failed = true;
                }
            }
        });
    }

    pub fn next_library_page(&mut self, cx: &mut Context<Self>) {
        let library = &mut self.assets.library;
        let start = library.count;
        if start >= library.images.len() || library.scroll.max_offset().y + library.scroll.offset().y >= px(240.) {
            return;
        }
        library.count = (start + 40).min(library.images.len());
        let previews: Vec<_> =
            library.images[start..library.count].iter().map(|image| thumb(image.preview.as_deref().unwrap_or(&image.url), 320)).collect();
        for preview in previews {
            self.load_image(&preview, cx);
        }
        cx.notify();
    }
}
