//! 本地执行器：检查渠道连通、执行任务并把产物写入本机目录；对应旧执行器 `internal/runner` 的消息循环与任务执行，
//! 不再经标准输入输出交换消息，改为进程内的异步调用，上游受理任务的 `submitted` 事件经通道发给调用方

use std::{
    collections::HashMap,
    fs,
    io::{self, Read as _, Write as _},
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use crate::{
    localrun::{self, Files, PREVIEW_EDGE, Payload},
    thumbnail,
    upstream::{self, Channel, Ctx, ImageRequest, MAX_VIDEO_SIZE, VideoRequest, credential_rejected},
};

/// 执行器的协议版本，调用的格式或方法语义不兼容时加一
pub const PROTOCOL_VERSION: u32 = 2;

/// 连通检查等待上游的时限
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// 等待上游返回一张图片的最长时间，等待上游视频任务的最短时限，较长的视频按输出时长每秒 `VIDEO_SECOND_TIMEOUT` 折算，与云端执行一致
const IMAGE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const VIDEO_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const VIDEO_SECOND_TIMEOUT: Duration = Duration::from_secs(90);

/// 解析一个视频产物的最长时间
const DESCRIBE_TIMEOUT: Duration = Duration::from_secs(2 * 60);

/// 下载一个参考图或尾帧的大小上限
const MAX_REFERENCE: u64 = 50 << 20;

/// 下载一段参考音频的大小上限，与云端上传参考音频的上限一致
const MAX_AUDIO: u64 = 15 << 20;

/// 任务的渠道地址与保存凭证时不一致时回报的原因
pub const CHANNEL_MOVED: &str =
    "This channel's provider or base URL differs from the one its API key was saved with; save the API key again";

/// 上游拒绝渠道凭证时回报的原因，后接上游给出的错误
pub const CREDENTIAL_REJECTED: &str = "The upstream rejected this channel's API key; save the API key again: ";

/// 产物目录不可写或产物写盘失败时调用错误的前缀，后接不带本机路径的原因
pub const WRITE_FAILED: &str = "write failed: ";

/// 执行时限内没有拿到上游的结果
pub const TIMED_OUT: &str = "timed out";

/// 用户已在云端取消任务
pub const CANCELED: &str = "canceled";

/// 本机没有保存渠道凭证或读不出时回报的原因
pub const KEY_NOT_SAVED: &str = "This channel's API key isn't saved on this device";
pub const KEY_UNREADABLE: &str = "This channel's API key on this device can't be read. Save the API key again";

/// 执行任务时不回报结果的错误：调用方按上游任务是否已登记到云端决定回报失败还是等云端重新派发
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ExecuteError {
    #[error("timed out")]
    TimedOut,
    #[error("canceled")]
    Canceled,
    /// 产物目录不可写或产物写盘失败，原因不带本机路径
    #[error("write failed: {0}")]
    WriteFailed(String),
}

/// 握手信息
#[derive(Debug, Serialize)]
pub struct Hello {
    pub protocol: u32,
    pub version: String,
}

/// 自带渠道的连接参数，`base_url` 为空时使用供应商的默认地址
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ChannelParams {
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
    #[serde(default, rename = "apiKey")]
    pub api_key: String,
}

/// 连通检查的结果：Atlas Cloud 带账户的可用余额，其余供应商为空
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct CheckResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub balance: Option<upstream::Money>,
}

/// 保存凭证时的渠道地址：供应商与 `base_url`，`base_url` 为空时用供应商的默认地址
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct BoundChannel {
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
}

impl BoundChannel {
    /// 任务的渠道地址与保存凭证时一致，两边都按供应商的默认地址补全后比较
    fn matches(&self, channel: &localrun::Channel) -> bool {
        let saved = Channel { provider: self.provider.clone(), base_url: self.base_url.clone(), ..Default::default() }.resolved();
        let target = Channel { provider: channel.provider.clone(), base_url: channel.base_url.clone(), ..Default::default() }.resolved();

        !self.provider.trim().is_empty() && saved.provider == target.provider && saved.base_url == target.base_url
    }
}

/// 一次执行：云端下发的任务、从本机凭证中取出的 API Key、ComfyUI 的工作流与保存凭证时的渠道地址，以及产物要写入的目录；
/// `roots` 是复用已写好的产物时依次查找的根目录，第一项为当前资源库，其后为之前用过的根目录；ComfyUI 的 API Key 可以为空
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ExecuteParams {
    pub task: localrun::Task,
    #[serde(default, rename = "apiKey")]
    pub api_key: String,
    #[serde(default)]
    pub workflow: String,
    #[serde(default)]
    pub bound: BoundChannel,
    pub directory: PathBuf,
    #[serde(default)]
    pub roots: Vec<PathBuf>,
}

/// 执行结果：`result` 回报给云端；`file` 是写入本机的产物路径；`preview` 为上传到云端的预览图（视频为封面），`frames` 为视频的抽帧，都是 JPEG，JSON 中为 Base64；
/// `rejected` 表示上游拒绝了渠道的凭证或渠道地址与保存凭证时不一致，调用方据此把渠道在本机标为凭证失效
#[derive(Clone, Debug, Default, Serialize)]
pub struct ExecuteResult {
    #[serde(flatten)]
    pub result: localrun::Result,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<PathBuf>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "base64_bytes")]
    pub preview: Vec<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty", serialize_with = "base64_list")]
    pub frames: Vec<Vec<u8>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub rejected: bool,
}

fn base64_bytes<S: serde::Serializer>(data: &[u8], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&base64::engine::general_purpose::STANDARD.encode(data))
}

fn base64_list<S: serde::Serializer>(items: &[Vec<u8>], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(items.iter().map(|item| base64::engine::general_purpose::STANDARD.encode(item)))
}

/// 执行器主动发出的事件，`submitted` 表示上游已受理任务，调用方据此回报云端
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    pub event: &'static str,
    pub key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<upstream::Task>,
}

/// 产物旁的记录文件的内容：样片在上游的任务标识与拿到结果的耗时（毫秒），即回报需要、产物文件里读不出的字段；
/// 复用已写好的产物时据此补上，回报被云端接受后由调用方删除
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct OutputRecord {
    #[serde(default, rename = "draftId", skip_serializing_if = "String::is_empty")]
    draft_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    elapsed: i32,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

/// 本地执行器，正在执行的任务按任务标识记下取消用的令牌
pub struct Runner {
    version: String,
    running: Mutex<HashMap<String, CancellationToken>>,
    /// 测试时缩短执行时限
    #[cfg(test)]
    timeout: Option<Duration>,
}

impl Runner {
    pub fn new(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            running: Mutex::new(HashMap::new()),
            #[cfg(test)]
            timeout: None,
        }
    }

    fn timeout(&self, payload: &Payload) -> Duration {
        #[cfg(test)]
        if let Some(timeout) = self.timeout {
            return timeout;
        }

        execute_timeout(payload)
    }

    pub fn hello(&self) -> Hello {
        Hello { protocol: PROTOCOL_VERSION, version: self.version.clone() }
    }

    /// 取消正在执行的任务：用户已在云端取消；没有这个任务时什么也不做
    pub fn cancel(&self, key: &str) {
        if let Some(token) = self.running.lock().unwrap().get(key) {
            token.cancel();
        }
    }

    /// 取消全部正在执行的任务，应用退出时不再等待进行中的上游请求
    pub fn shutdown(&self) {
        for token in self.running.lock().unwrap().values() {
            token.cancel();
        }
    }

    /// 检查自带渠道的凭证：Atlas Cloud 查询一次账户余额；方舟与 OpenAI 兼容接口没有不产生费用的查询接口，由第一次生成时上游返回的错误提示凭证或模型问题
    pub async fn check(&self, params: ChannelParams) -> Result<CheckResult, String> {
        let channel =
            Channel { provider: params.provider.clone(), base_url: params.base_url, api_key: params.api_key, ..Default::default() }
                .resolved();

        if channel.api_key.is_empty() {
            return Err("API key is required".to_owned());
        }

        match channel.provider.as_str() {
            "atlascloud" => {
                let balance = tokio::time::timeout(CHECK_TIMEOUT, channel.balance())
                    .await
                    .map_err(|_| "context deadline exceeded".to_owned())?
                    .map_err(|error| error.to_string())?;

                Ok(CheckResult { balance: balance.available })
            }
            "ark" | "openai" => Ok(CheckResult::default()),
            _ => Err(format!("provider {:?} is not supported", params.provider)),
        }
    }

    /// 取出本机保存的凭证后执行任务，等同旧客户端主进程认领后的处理：没有凭证或读不出时按失败回报；
    /// 上游拒绝了凭证或渠道地址与保存凭证时不一致时，把渠道在本机标为凭证失效，重新保存 API Key 之前不再认领它的任务
    pub async fn execute_saved(
        &self,
        store: &shotpoet_core::credentials::Store,
        task: localrun::Task,
        directory: PathBuf,
        roots: Vec<PathBuf>,
        events: Option<UnboundedSender<Event>>,
    ) -> Result<ExecuteResult, ExecuteError> {
        let failed = |error: &str| ExecuteResult {
            result: localrun::Result { error: error.to_owned(), ..Default::default() },
            ..Default::default()
        };

        let saved = match store.read(&task.payload.channel.key) {
            Ok(Some(saved)) => saved,
            Ok(None) => return Ok(failed(KEY_NOT_SAVED)),
            Err(_) => return Ok(failed(KEY_UNREADABLE)),
        };

        let key = task.payload.channel.key.clone();
        let api_key = saved.api_key.clone();
        let params = ExecuteParams {
            task,
            api_key: saved.api_key,
            workflow: saved.workflow.unwrap_or_default(),
            bound: BoundChannel { provider: saved.provider, base_url: saved.base_url },
            directory,
            roots,
        };

        let result = self.execute(params, events).await?;

        if result.rejected {
            let _ = store.reject(&key, &api_key);
        }

        Ok(result)
    }

    /// 执行一项本地任务：根目录里已有这项产物的文件时直接用它，不请求上游；任务的渠道地址与保存凭证时不一致、产物目录不可写时直接回报失败，前者另标出 `rejected`；
    /// 否则下载参考文件，用本机凭证直连上游，上游已受理过的任务接着等待结果；结果连同记录文件写入目录后给图片生成预览图、给视频生成封面与抽帧。
    /// 上游的失败作为结果返回，上游拒绝凭证时另标出 `rejected`；任务被取消时返回 `ExecuteError::Canceled`，不回报结果；执行时限内没有拿到结果时返回 `ExecuteError::TimedOut`
    pub async fn execute(&self, params: ExecuteParams, events: Option<UnboundedSender<Event>>) -> Result<ExecuteResult, ExecuteError> {
        let payload = params.task.payload.clone();
        let asset = params.task.asset.clone();
        let mut result = ExecuteResult::default();

        // 上次执行已写好产物、还没回报时进程退出，重新认领后直接用写好的文件，同步接口的任务不会重新提交；
        // 共用根目录的其他设备写好的、项目改名前写在原目录的、换根目录前写在原根目录的产物同样能找到，后者先复制到产物目录
        let (found, elsewhere) = blocking({
            let (directory, roots, asset) = (params.directory.clone(), params.roots.clone(), asset.clone());
            move || existing_output(&directory, &roots, &asset)
        })
        .await;

        if let Some(mut file) = found {
            if elsewhere {
                let (source, directory, asset) = (file.clone(), params.directory.clone(), asset.clone());

                file = blocking(move || import_output(&source, &directory, &asset))
                    .await
                    .map_err(|error| ExecuteError::WriteFailed(error.to_string()))?;
            }

            let reused = blocking({
                let (file, kind) = (file.clone(), payload.kind.clone());
                move || reuse_output(&file, &kind)
            })
            .await;

            return Ok(describe_video(reused, &payload.kind).await);
        }

        if !params.bound.matches(&payload.channel) {
            result.result.error = CHANNEL_MOVED.to_owned();
            result.rejected = true;

            return Ok(result);
        }

        if let Err(error) = blocking({
            let directory = params.directory.clone();
            move || prepare_directory(&directory)
        })
        .await
        {
            return Err(ExecuteError::WriteFailed(pathless(&error)));
        }

        let token = CancellationToken::new();
        self.running.lock().unwrap().insert(params.task.key.clone(), token.clone());

        let started = Instant::now();
        let outcome = tokio::select! {
            _ = token.cancelled() => None,
            outcome = tokio::time::timeout(self.timeout(&payload), generate(&params, events)) => Some(outcome),
        };

        self.running.lock().unwrap().remove(&params.task.key);

        let elapsed = started.elapsed().as_millis() as i32;

        // 用户已在云端取消任务，不再回报
        let outcome = match outcome {
            None => return Err(ExecuteError::Canceled),
            Some(_) if token.is_cancelled() => return Err(ExecuteError::Canceled),
            Some(Err(_)) => return Err(ExecuteError::TimedOut),
            Some(Ok(outcome)) => outcome,
        };

        let (data, draft_id) = match outcome {
            Ok(generated) => generated,
            Err(error) => return Ok(failure(result, &params.api_key, &error)),
        };

        result.result.draft_id = draft_id.clone();

        // 写盘失败（磁盘已满、外接盘或网络盘断开、没有权限）作为调用的错误返回
        let write = blocking({
            let (directory, kind, data, record) =
                (params.directory.clone(), payload.kind.clone(), data.clone(), OutputRecord { draft_id, elapsed });
            let asset = asset.clone();
            move || write_output(&directory, &asset, &kind, &data, &record)
        })
        .await;

        let file = match write {
            Ok(file) => file,
            Err(WriteOutputError::Write(message)) => return Err(ExecuteError::WriteFailed(message)),
            Err(WriteOutputError::Upstream(message)) => return Ok(failure(result, &params.api_key, &upstream::Error::Message(message))),
        };

        result.file = Some(file);

        if let Err(message) = describe_image(&mut result, &payload.kind, &data) {
            return Ok(failure(result, &params.api_key, &upstream::Error::Message(message)));
        }

        result.result.succeeded = true;
        result.result.size = data.len() as u64;
        result.result.elapsed = elapsed;

        Ok(describe_video(result, &payload.kind).await)
    }
}

/// 上游的失败作为结果返回：上游拒绝了凭证时提示重新保存 API Key 并标出 `rejected`，原因中的 API Key 换成 `***`
fn failure(mut result: ExecuteResult, api_key: &str, error: &upstream::Error) -> ExecuteResult {
    let mut reason = error.to_string();

    if credential_rejected(error) {
        reason = format!("{CREDENTIAL_REJECTED}{reason}");
        result.rejected = true;
    }

    // ComfyUI 的 API Key 可以为空，为空时不替换
    if !api_key.is_empty() {
        reason = reason.replace(api_key, "***");
    }

    result.result = localrun::Result { error: reason, ..Default::default() };

    result
}

/// 等待上游返回一项结果的最长时间：视频按输出时长每秒 `VIDEO_SECOND_TIMEOUT` 折算，不少于 `VIDEO_TIMEOUT`
pub fn execute_timeout(payload: &Payload) -> Duration {
    if payload.kind == "video" {
        return VIDEO_TIMEOUT.max(VIDEO_SECOND_TIMEOUT * payload.duration.max(0) as u32);
    }

    IMAGE_TIMEOUT
}

/// 在阻塞线程里执行文件操作
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(work).await.expect("the file task panicked")
}

/// 请求上游并返回结果文件与样片标识：上游受理后先通知调用方记下任务，已记下任务的接着等待结果，不重复提交
async fn generate(params: &ExecuteParams, events: Option<UnboundedSender<Event>>) -> Result<(Vec<u8>, String), upstream::Error> {
    let (task, payload) = (&params.task, &params.task.payload);
    let channel = Channel {
        provider: payload.channel.provider.clone(),
        kind: payload.kind.clone(),
        model_spec: payload.channel.spec.clone(),
        base_url: payload.channel.base_url.clone(),
        api_key: params.api_key.clone(),
        model: payload.channel.model.clone(),
        workflow: params.workflow.clone(),
        ..Default::default()
    };

    let key = task.key.clone();
    let ctx = Ctx::default().on_submitted(move |submitted| {
        if let Some(events) = &events {
            let _ = events.send(Event { event: "submitted", key: key.clone(), task: Some(submitted) });
        }

        true
    });

    if let Some(upstream_task) = &task.upstream {
        let resumed = channel.resume(&ctx, upstream_task).await?;

        return Ok((resumed.data, resumed.draft_id));
    }

    let request = build_request(payload, &task.files).await?;

    if payload.kind == "video" {
        let video = channel
            .generate_video(&ctx, &VideoRequest { image: request, duration: payload.duration, sound: payload.sound, draft: payload.draft })
            .await?;

        return Ok((video.data, video.draft_id));
    }

    let picture = channel.generate_image(&ctx, &request).await?;

    Ok((picture.data, String::new()))
}

/// 按云端组装好的请求下载参考图、尾帧、参考视频与参考音频，拼成发给上游的请求
async fn build_request(payload: &Payload, files: &Files) -> Result<ImageRequest, upstream::Error> {
    let mut request = ImageRequest {
        prompt: payload.prompt.clone(),
        enhanced: payload.enhanced,
        transparent: payload.transparent,
        width: payload.width,
        height: payload.height,
        ratio: payload.ratio.clone(),
        resolution: payload.resolution.clone(),
        quality: payload.quality.clone(),
        ..Default::default()
    };

    for address in &files.references {
        request.references.push(download(address, MAX_REFERENCE).await?);
    }

    if !files.end_frame.is_empty() {
        request.end_frame = download(&files.end_frame, MAX_REFERENCE).await?;
    }

    for address in &files.videos {
        request.videos.push(download(address, MAX_VIDEO_SIZE).await?);
    }

    for address in &files.audios {
        request.audios.push(download(address, MAX_AUDIO).await?);
    }

    request.reference_count = request.references.len();
    request.has_end_frame = !request.end_frame.is_empty();
    request.video_count = request.videos.len();
    request.audio_count = request.audios.len();

    Ok(request)
}

/// 下载云端签发的参考文件地址，超过 `limit` 时报错
async fn download(address: &str, limit: u64) -> Result<Vec<u8>, upstream::Error> {
    // 本机文件由调用方按索引换成 `file://` 地址，直接读取
    if address.starts_with("file://") {
        let address = address.to_owned();

        return blocking(move || read_local(&address, limit)).await.map_err(upstream::Error::Message);
    }

    let response = reqwest::get(address).await.map_err(|error| upstream::Error::Message(error.without_url().to_string()))?;

    if response.status() != reqwest::StatusCode::OK {
        return Err(upstream::Error::Message(format!("reference download returned {}", response.status().as_u16())));
    }

    let mut response = response;
    let mut data = Vec::new();

    while let Some(chunk) = response.chunk().await.map_err(|error| upstream::Error::Message(error.without_url().to_string()))? {
        data.extend_from_slice(&chunk);

        if data.len() as u64 > limit {
            return Err(upstream::Error::msg("reference file is too large"));
        }
    }

    Ok(data)
}

/// 读取 `file://` 地址指向的本机参考文件，超过 `limit` 时报错；错误中的本机路径只留文件名
fn read_local(address: &str, limit: u64) -> Result<Vec<u8>, String> {
    let parsed = url::Url::parse(address).map_err(|_| "invalid local reference address".to_owned())?;
    let mut name = parsed.to_file_path().ok();

    // Windows 共享盘的 `file://server/share/…` 对应 `\\server\share\…`，主机名在 host 中
    if name.is_none()
        && let Some(host) = parsed.host_str()
        && host != "localhost"
    {
        name = Some(PathBuf::from(format!("//{host}{}", percent_decode(parsed.path()))));
    }

    let name = name.unwrap_or_else(|| PathBuf::from(percent_decode(parsed.path())));
    let file = fs::File::open(&name).map_err(|error| io_failure("open", &name, &error))?;
    let mut data = Vec::new();

    file.take(limit + 1).read_to_end(&mut data).map_err(|error| io_failure("read", &name, &error))?;

    if data.len() as u64 > limit {
        return Err("reference file is too large".to_owned());
    }

    Ok(data)
}

fn percent_decode(path: &str) -> String {
    percent_encoding::percent_decode_str(path).decode_utf8_lossy().into_owned()
}

/// 与 Go 的错误文字一致：去掉系统错误后缀 ` (os error N)`，首字母小写
fn os_message(error: &std::io::Error) -> String {
    let text = error.to_string();
    let text = text.split(" (os error").next().unwrap_or(&text);
    let mut chars = text.chars();

    match chars.next() {
        Some(first) => first.to_lowercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// 文件操作错误：本机路径换成文件名，回报的原因不带本机路径
fn io_failure(operation: &str, path: &Path, error: &std::io::Error) -> String {
    format!("{operation} {}: {}", path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), os_message(error))
}

fn pathless(error: &FileError) -> String {
    error.to_string()
}

/// 带操作与文件名的文件错误，不含本机路径
#[derive(Debug)]
struct FileError(String);

impl std::fmt::Display for FileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl FileError {
    fn new(operation: &str, path: &Path, error: &std::io::Error) -> Self {
        Self(io_failure(operation, path, error))
    }
}

/// 把结果写入目录的错误：写盘失败与上游返回了不可用的结果区分开
enum WriteOutputError {
    Write(String),
    Upstream(String),
}

/// 上游返回的图片格式对应的扩展名
fn image_extension(format: &str) -> Option<&'static str> {
    Some(match format {
        "png" => ".png",
        "jpeg" => ".jpg",
        "webp" => ".webp",
        "gif" => ".gif",
        _ => return None,
    })
}

/// 把结果写入目录，文件名为产物标识：图片按格式取扩展名，视频为 `.mp4`；先写临时文件再改名，写到一半不会留下残缺的产物；
/// 产物之前先写记录文件，产物文件在时记录文件也在
fn write_output(directory: &Path, name: &str, kind: &str, data: &[u8], saved: &OutputRecord) -> Result<PathBuf, WriteOutputError> {
    let mut extension = ".mp4";

    if kind != "video" {
        let (format, _, _) = thumbnail::image_config(data)
            .map_err(|error| WriteOutputError::Upstream(format!("upstream returned an unreadable image: {error}")))?;

        extension = image_extension(format)
            .ok_or_else(|| WriteOutputError::Upstream(format!("upstream returned an unsupported image format {format}")))?;
    }

    fs::create_dir_all(directory).map_err(|error| WriteOutputError::Write(io_failure("mkdir", directory, &error)))?;

    let file = directory.join(format!("{name}{extension}"));
    let record = record_path(directory, name);

    let written = write_record(&record, saved).and_then(|()| write_atomic(&file, |output| output.write_all(data)));

    if let Err(error) = written {
        return Err(WriteOutputError::Write(io_failure("write", &file, &error)));
    }

    Ok(file)
}

/// 产物旁的记录文件：点开头的 `.<产物标识>.json`，不以产物标识开头，按产物标识找产物时不会当成产物
fn record_path(directory: &Path, name: &str) -> PathBuf {
    directory.join(format!(".{name}.json"))
}

fn write_record(file: &Path, saved: &OutputRecord) -> std::io::Result<()> {
    let data = serde_json::to_vec(saved).map_err(io::Error::other)?;
    write_atomic(file, |output| output.write_all(&data))
}

/// 各次写入使用独立的临时文件，完整写盘后改名
fn write_atomic(file: &Path, write: impl FnOnce(&mut fs::File) -> io::Result<()>) -> io::Result<()> {
    let temporary = file.with_file_name(format!(".shotpoet-{:016x}.part", rand::random::<u64>()));
    let mut output = fs::File::create_new(&temporary)?;
    let written = write(&mut output).and_then(|()| output.sync_all());
    drop(output);
    let result = written.and_then(|()| fs::rename(&temporary, file));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

/// 找以产物标识命名的产物文件：先找产物目录，再依次找各根目录下各项目的同类目录（共用根目录的其他设备写入的、项目改名前写在原目录的、换根目录前写在原根目录的）；
/// `roots` 的第一项为当前资源库，返回的第二项表示文件在其后的根目录里
fn existing_output(directory: &Path, roots: &[PathBuf], name: &str) -> (Option<PathBuf>, bool) {
    if let Some(file) = output_in(directory, name) {
        return (Some(file), false);
    }

    for (index, root) in roots.iter().enumerate() {
        if let Some(file) = output_under(root, directory, name) {
            return (Some(file), index > 0);
        }
    }

    (None, false)
}

/// 在根目录下各项目里与产物目录同名的目录（`images` 或 `videos`）里找产物文件，跳过已经找过的产物目录；没有或读不了根目录时返回 `None`
fn output_under(root: &Path, directory: &Path, name: &str) -> Option<PathBuf> {
    let kind = directory.file_name()?;
    let mut projects: Vec<_> = fs::read_dir(root).ok()?.flatten().collect();

    projects.sort_by_key(|entry| entry.file_name());

    for project in projects {
        let hidden = project.file_name().to_string_lossy().starts_with('.');

        if !project.file_type().is_ok_and(|kind| kind.is_dir()) || hidden {
            continue;
        }

        let folder = project.path().join(kind);

        if clean(&folder) == clean(directory) || !fs::symlink_metadata(&folder).is_ok_and(|meta| meta.is_dir()) {
            continue;
        }

        if let Some(file) = output_in(&folder, name) {
            return Some(file);
        }
    }

    None
}

/// 去掉路径里的 `.` 与末尾的分隔符，与 Go 的 `filepath.Clean` 一致
fn clean(path: &Path) -> PathBuf {
    path.components().collect()
}

/// 在一个目录里找以产物标识命名的产物文件（扩展名任意，临时文件不算），没有或读不了目录时返回 `None`
fn output_in(directory: &Path, name: &str) -> Option<PathBuf> {
    let mut entries: Vec<_> = fs::read_dir(directory).ok()?.flatten().collect();

    entries.sort_by_key(|entry| entry.file_name());

    for entry in entries {
        let file_name = entry.file_name().to_string_lossy().into_owned();
        let path = Path::new(&file_name);
        let extension = path.extension().map(|extension| format!(".{}", extension.to_string_lossy())).unwrap_or_default();
        let stem = file_name.strip_suffix(&extension).unwrap_or(&file_name);

        if entry.file_type().is_ok_and(|kind| kind.is_file()) && extension != ".part" && stem == name {
            return Some(entry.path());
        }
    }

    None
}

/// 用已有的产物文件作为结果：图片读出尺寸并生成预览图，样片标识与耗时取自旁边的记录文件（没有或读不了时不带）；
/// 读不出产物文件时按失败回报，原因不带本机路径
fn reuse_output(file: &Path, kind: &str) -> ExecuteResult {
    let mut result = ExecuteResult::default();
    let saved = read_record(file);

    result.result.draft_id = saved.draft_id;
    result.result.elapsed = saved.elapsed;

    let info = fs::metadata(file).map_err(|error| io_failure("stat", file, &error));
    let mut outcome = info.as_ref().map(|_| ()).map_err(Clone::clone);

    if outcome.is_ok() && kind != "video" {
        outcome =
            fs::read(file).map_err(|error| io_failure("open", file, &error)).and_then(|data| describe_image(&mut result, kind, &data));
    }

    match (outcome, info) {
        (Ok(()), Ok(info)) => {
            result.file = Some(file.to_owned());
            result.result.succeeded = true;
            result.result.size = info.len();
        }
        (Err(message), _) | (_, Err(message)) => {
            result.result = localrun::Result { error: message, ..Default::default() };
        }
    }

    result
}

/// 读出产物文件旁的记录文件，没有或读不了时返回空记录
fn read_record(file: &Path) -> OutputRecord {
    let name = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let directory = file.parent().unwrap_or(Path::new("."));

    fs::read(record_path(directory, &name)).ok().and_then(|encoded| serde_json::from_slice(&encoded).ok()).unwrap_or_default()
}

/// 把之前用过的根目录里的产物文件连同记录文件复制到产物目录，错误不带本机路径
fn import_output(source: &Path, directory: &Path, name: &str) -> Result<PathBuf, FileError> {
    fs::create_dir_all(directory).map_err(|error| FileError::new("mkdir", directory, &error))?;

    let extension = source.extension().map(|extension| format!(".{}", extension.to_string_lossy())).unwrap_or_default();
    let file = directory.join(format!("{name}{extension}"));
    let record = record_path(directory, name);

    let copied = write_record(&record, &read_record(source)).and_then(|()| {
        let mut input = fs::File::open(source)?;
        write_atomic(&file, |output| io::copy(&mut input, output).map(|_| ()))
    });

    if let Err(error) = copied {
        return Err(FileError::new("copy", &file, &error));
    }

    Ok(file)
}

/// 在请求上游之前建好产物目录，并试写一个临时文件确认可写
fn prepare_directory(directory: &Path) -> Result<(), FileError> {
    fs::create_dir_all(directory).map_err(|error| FileError::new("mkdir", directory, &error))?;

    let probe = directory.join(format!(".shotpoet-{:016x}.part", rand::random::<u64>()));

    fs::File::create_new(&probe).map_err(|error| FileError::new("open", &probe, &error))?;
    fs::remove_file(&probe).map_err(|error| FileError::new("remove", &probe, &error))?;

    Ok(())
}

/// 读出图片的尺寸并生成上传到云端的预览图（长边 2048 的 JPEG）；视频的信息由 `describe_video` 补上
fn describe_image(result: &mut ExecuteResult, kind: &str, data: &[u8]) -> Result<(), String> {
    if kind == "video" {
        return Ok(());
    }

    let (_, width, height) = thumbnail::image_config(data)?;

    result.result.width = width as i32;
    result.result.height = height as i32;
    result.preview = thumbnail::scale(data, PREVIEW_EDGE, thumbnail::PREVIEW_QUALITY).map_err(|error| error.to_string())?;

    Ok(())
}

/// 给成功的视频结果补上尺寸、帧率、时长、封面与抽帧；读不出画面或超时时按失败回报，文件仍留在本机
async fn describe_video(mut result: ExecuteResult, kind: &str) -> ExecuteResult {
    let Some(file) = result.file.clone().filter(|_| kind == "video" && result.result.succeeded) else { return result };

    let described = tokio::time::timeout(DESCRIBE_TIMEOUT, blocking(move || thumbnail::describe_video(&file))).await;

    match described {
        Ok(Ok(video)) => {
            result.result.width = video.width as i32;
            result.result.height = video.height as i32;
            result.result.fps = video.fps;
            result.result.seconds = video.seconds;
            result.preview = video.preview;
            result.frames = video.frames;
        }
        Ok(Err(error)) => result.result = localrun::Result { error: error.to_string(), ..Default::default() },
        Err(_) => result.result = localrun::Result { error: "Reading the video timed out".to_owned(), ..Default::default() },
    }

    result
}

#[cfg(test)]
mod tests {
    use std::{
        io::Cursor,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };

    use serde_json::json;
    use tokio::sync::mpsc::unbounded_channel;

    use super::*;
    use crate::upstream::testing::{Mock, Recorded, Reply, fast_waits, serve};

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut buffer = Cursor::new(Vec::new());

        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(width, height, image::Rgb([10, 120, 200])))
            .write_to(&mut buffer, image::ImageFormat::Png)
            .unwrap();

        buffer.into_inner()
    }

    fn scratch(name: &str) -> PathBuf {
        let directory = std::env::temp_dir().join(format!("shotpoet-runner-{}-{name}", std::process::id()));

        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).unwrap();

        directory
    }

    /// 一个 Atlas Cloud 的模拟上游：生图接口直接返回已完成的任务，结果文件为 `/out.png`；
    /// 其余路径按 `extra` 处理
    async fn atlas(extra: impl Fn(&Recorded) -> Option<Reply> + Send + Sync + 'static) -> (Mock, Arc<AtomicUsize>) {
        let image = png(64, 32);
        let generated = Arc::new(AtomicUsize::new(0));
        let counter = generated.clone();
        let base = Arc::new(Mutex::new(String::new()));
        let address = base.clone();

        let mock = serve(move |request| {
            if let Some(reply) = extra(request) {
                return reply;
            }

            match (request.method.as_str(), request.path.as_str()) {
                ("POST", "/api/v1/model/generateImage") => {
                    counter.fetch_add(1, Ordering::SeqCst);

                    Reply::json(
                        200,
                        json!({"data": {"id": "p1", "status": "completed", "outputs": [format!("{}/out.png", address.lock().unwrap())]}}),
                    )
                }
                ("GET", "/out.png") => Reply::bytes(200, image.clone()),
                _ => Reply::bytes(404, ""),
            }
        })
        .await;

        *base.lock().unwrap() = mock.base.clone();

        (mock, generated)
    }

    fn task(base: &str, kind: &str) -> localrun::Task {
        serde_json::from_value(json!({
            "key": "k1",
            "asset": "asset1",
            "project": "p",
            "payload": {
                "channel": {
                    "key": "c1", "provider": "atlascloud", "baseUrl": base, "model": "m",
                    "spec": {"model": "m", "kind": kind, "input": {"properties": {"prompt": {"type": "string"}}, "required": ["prompt"]}}
                },
                "kind": kind, "prompt": "a cat", "ratio": "1:1", "resolution": "1K"
            }
        }))
        .unwrap()
    }

    fn params(base: &str, directory: &Path) -> ExecuteParams {
        ExecuteParams {
            task: task(base, "image"),
            api_key: "sk-test-key-12345678".into(),
            bound: BoundChannel { provider: "atlascloud".into(), base_url: base.into() },
            directory: directory.to_owned(),
            roots: vec![directory.parent().unwrap().to_owned()],
            ..Default::default()
        }
    }

    #[test]
    fn protocol_constants_match_go() {
        assert_eq!(localrun::PROTOCOL, 3);
        assert_eq!(localrun::LOCAL_PREFIX, "local:");
        assert_eq!(PROTOCOL_VERSION, 2);
        assert_eq!(TIMED_OUT, "timed out");
        assert_eq!(WRITE_FAILED, "write failed: ");
        assert_eq!(ExecuteError::TimedOut.to_string(), TIMED_OUT);
        assert_eq!(ExecuteError::WriteFailed("x".into()).to_string(), "write failed: x");
        assert_eq!(ExecuteError::Canceled.to_string(), CANCELED);
        assert_eq!(serde_json::to_value(Runner::new("1.2.3").hello()).unwrap(), json!({"protocol": 2, "version": "1.2.3"}));
    }

    #[tokio::test]
    async fn executes_an_image_task_and_writes_the_output() {
        let (mock, generated) = atlas(|_| None).await;
        let directory = scratch("image").join("images");
        let runner = Runner::new("test");

        let result = runner.execute(params(&mock.base, &directory), None).await.unwrap();

        assert!(result.result.succeeded, "{}", result.result.error);
        assert_eq!((result.result.width, result.result.height), (64, 32));
        assert_eq!(result.file.as_deref(), Some(directory.join("asset1.png").as_path()));
        assert_eq!(fs::read(directory.join("asset1.png")).unwrap(), png(64, 32));
        assert!(directory.join(".asset1.json").exists());
        assert_eq!(result.result.size, png(64, 32).len() as u64);
        assert_eq!(thumbnail::image_config(&result.preview).unwrap(), ("jpeg", 64, 32));
        assert!(!result.rejected);
        assert_eq!(generated.load(Ordering::SeqCst), 1);

        let request = mock.requests().into_iter().find(|request| request.path == "/api/v1/model/generateImage").unwrap();

        assert_eq!(request.headers["authorization"], "Bearer sk-test-key-12345678");
        assert_eq!(request.json(), json!({"model": "m", "prompt": "a cat"}));

        let shown = serde_json::to_value(&result).unwrap();

        assert_eq!(shown["succeeded"], true);
        assert!(shown["preview"].is_string() && shown["file"].is_string());
    }

    #[tokio::test]
    async fn reuses_an_existing_output_without_calling_the_upstream() {
        let (mock, generated) = atlas(|_| None).await;
        let directory = scratch("reuse").join("images");

        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join("asset1.png"), png(20, 10)).unwrap();
        fs::write(directory.join(".asset1.json"), r#"{"draftId":"d1","elapsed":4200}"#).unwrap();

        let result = Runner::new("test").execute(params(&mock.base, &directory), None).await.unwrap();

        assert!(result.result.succeeded);
        assert_eq!((result.result.draft_id.as_str(), result.result.elapsed, result.result.width), ("d1", 4200, 20));
        assert_eq!(generated.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn imports_an_output_from_an_earlier_root() {
        let (mock, generated) = atlas(|_| None).await;
        let base = scratch("import");
        let (old, new) = (base.join("old"), base.join("new"));
        let source = old.join("proj").join("images");

        fs::create_dir_all(&source).unwrap();
        fs::write(source.join("asset1.png"), png(8, 8)).unwrap();
        fs::write(source.join(".asset1.json"), r#"{"elapsed":7}"#).unwrap();

        let directory = new.join("proj").join("images");
        let mut call = params(&mock.base, &directory);

        call.roots = vec![new.clone(), old.clone()];

        let result = Runner::new("test").execute(call, None).await.unwrap();

        assert!(result.result.succeeded);
        assert_eq!(result.file.as_deref(), Some(directory.join("asset1.png").as_path()));
        assert_eq!(result.result.elapsed, 7);
        assert!(directory.join(".asset1.json").exists());
        assert_eq!(generated.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn reports_a_moved_channel_as_rejected() {
        let (mock, generated) = atlas(|_| None).await;
        let directory = scratch("moved").join("images");
        let mut call = params(&mock.base, &directory);

        call.bound.base_url = "https://elsewhere.example".into();

        let result = Runner::new("test").execute(call, None).await.unwrap();

        assert!(!result.result.succeeded && result.rejected);
        assert_eq!(result.result.error, CHANNEL_MOVED);
        assert_eq!(generated.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn marks_a_rejected_credential_and_masks_the_key() {
        let (mock, _) = atlas(|request| {
            (request.path == "/api/v1/model/generateImage")
                .then(|| Reply::json(401, json!({"error": {"message": "bad key sk-test-key-12345678"}})))
        })
        .await;
        let directory = scratch("rejected").join("images");

        let result = Runner::new("test").execute(params(&mock.base, &directory), None).await.unwrap();

        assert!(!result.result.succeeded && result.rejected);
        assert!(result.result.error.starts_with(CREDENTIAL_REJECTED), "{}", result.result.error);
        assert!(!result.result.error.contains("sk-test-key-12345678"));
        assert!(result.file.is_none());
    }

    #[tokio::test]
    async fn an_unwritable_directory_is_a_write_failure() {
        let (mock, generated) = atlas(|_| None).await;
        let blocker = scratch("blocked").join("file");

        fs::write(&blocker, "x").unwrap();

        let error = Runner::new("test").execute(params(&mock.base, &blocker.join("images")), None).await.unwrap_err();

        assert!(matches!(&error, ExecuteError::WriteFailed(message) if message.starts_with("mkdir images: ")), "{error}");
        assert_eq!(generated.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn an_unreadable_image_is_an_upstream_failure() {
        let (mock, _) = atlas(|request| (request.path == "/out.png").then(|| Reply::bytes(200, "not an image"))).await;
        let directory = scratch("unreadable").join("images");

        let result = Runner::new("test").execute(params(&mock.base, &directory), None).await.unwrap();

        assert!(!result.result.succeeded);
        assert!(result.result.error.starts_with("upstream returned an unreadable image: "), "{}", result.result.error);
        assert!(fs::read_dir(&directory).unwrap().next().is_none());
    }

    #[tokio::test]
    async fn times_out_when_the_upstream_never_finishes() {
        fast_waits();

        let (mock, _) = atlas(|request| match request.path.as_str() {
            "/api/v1/model/generateImage" => Some(Reply::json(200, json!({"data": {"id": "p9", "status": "processing"}}))),
            path if path.starts_with("/api/v1/model/prediction/") => Some(Reply::json(200, json!({"data": {"status": "processing"}}))),
            _ => None,
        })
        .await;
        let directory = scratch("timeout").join("images");

        let mut runner = Runner::new("test");
        runner.timeout = Some(Duration::from_millis(300));
        let error = runner.execute(params(&mock.base, &directory), None).await.unwrap_err();

        assert_eq!(error, ExecuteError::TimedOut);
    }

    #[tokio::test]
    async fn announces_the_submitted_task_and_stops_when_canceled() {
        fast_waits();

        let (mock, _) = atlas(|request| match request.path.as_str() {
            "/api/v1/model/generateImage" => Some(Reply::json(200, json!({"data": {"id": "p9", "status": "processing"}}))),
            path if path.starts_with("/api/v1/model/prediction/") => Some(Reply::json(200, json!({"data": {"status": "processing"}}))),
            _ => None,
        })
        .await;
        let directory = scratch("cancel").join("images");
        let runner = Arc::new(Runner::new("test"));
        let (sender, mut receiver) = unbounded_channel();

        let running = tokio::spawn({
            let (runner, call) = (runner.clone(), params(&mock.base, &directory));
            async move { runner.execute(call, Some(sender)).await }
        });

        let event = receiver.recv().await.unwrap();

        assert_eq!((event.event, event.key.as_str()), ("submitted", "k1"));

        let submitted = event.task.unwrap();

        assert_eq!(
            (submitted.id.as_str(), submitted.path.as_str(), submitted.kind.as_str(), submitted.model.as_str()),
            ("p9", "/api/v1/model/prediction/p9", "image", "m")
        );

        runner.cancel("k1");

        assert_eq!(running.await.unwrap().unwrap_err(), ExecuteError::Canceled);
    }

    #[tokio::test]
    async fn resumes_an_upstream_task_without_submitting_again() {
        fast_waits();

        let polls = Arc::new(AtomicUsize::new(0));
        let counter = polls.clone();
        let image_url = Arc::new(Mutex::new(String::new()));
        let url = image_url.clone();

        let (mock, generated) = atlas(move |request| {
            if request.path == "/api/v1/model/prediction/p7" {
                let status = if counter.fetch_add(1, Ordering::SeqCst) == 0 { "processing" } else { "succeeded" };

                return Some(Reply::json(
                    200,
                    json!({"data": {"status": status, "outputs": [format!("{}/out.png", url.lock().unwrap())]}}),
                ));
            }

            None
        })
        .await;

        *image_url.lock().unwrap() = mock.base.clone();

        let directory = scratch("resume").join("images");
        let mut call = params(&mock.base, &directory);

        call.task.upstream = Some(upstream::Task {
            id: "p7".into(),
            path: "/api/v1/model/prediction/p7".into(),
            kind: "image".into(),
            model: "m".into(),
            ..Default::default()
        });

        let result = Runner::new("test").execute(call, None).await.unwrap();

        assert!(result.result.succeeded, "{}", result.result.error);
        assert_eq!(generated.load(Ordering::SeqCst), 0);
        assert_eq!(polls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn reads_local_references_and_rejects_oversized_ones() {
        let directory = scratch("local");
        let file = directory.join("reference.png");

        fs::write(&file, png(4, 4)).unwrap();

        let address = url::Url::from_file_path(&file).unwrap().to_string();

        assert_eq!(download(&address, 1 << 20).await.unwrap(), png(4, 4));
        assert_eq!(download(&address, 10).await.unwrap_err().to_string(), "reference file is too large");

        let missing = directory.join("missing.png");
        let address = url::Url::from_file_path(&missing).unwrap();
        let error = fs::File::open(&missing).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
        assert_eq!(download(address.as_str(), 10).await.unwrap_err().to_string(), format!("open missing.png: {}", os_message(&error)));
    }

    #[tokio::test]
    async fn downloads_remote_references() {
        let mock = serve(|request| if request.path == "/ref.png" { Reply::bytes(200, "abc") } else { Reply::bytes(403, "") }).await;

        assert_eq!(download(&format!("{}/ref.png", mock.base), 10).await.unwrap(), b"abc");
        assert_eq!(download(&format!("{}/ref.png", mock.base), 2).await.unwrap_err().to_string(), "reference file is too large");
        assert_eq!(download(&format!("{}/other", mock.base), 10).await.unwrap_err().to_string(), "reference download returned 403");
    }

    #[tokio::test]
    async fn check_validates_the_channel() {
        let runner = Runner::new("test");
        let params =
            |provider: &str, base: &str, key: &str| ChannelParams { provider: provider.into(), base_url: base.into(), api_key: key.into() };

        assert_eq!(runner.check(params("atlascloud", "", "")).await.unwrap_err(), "API key is required");
        assert_eq!(runner.check(params("ark", "", "k")).await.unwrap(), CheckResult::default());
        assert_eq!(runner.check(params("somethingelse", "", "k")).await.unwrap(), CheckResult::default());
        assert_eq!(runner.check(params("fal", "", "k")).await.unwrap_err(), "provider \"fal\" is not supported");

        let mock = serve(|request| {
            assert_eq!(request.path, "/public/v1/balance");

            Reply::json(200, json!({"available": {"value": "12.5", "currency": "USD"}}))
        })
        .await;
        let checked = runner.check(params("atlas", &mock.base, "sk-1")).await.unwrap();

        assert_eq!(serde_json::to_value(&checked).unwrap(), json!({"balance": {"value": "12.5", "currency": "USD"}}));
        assert_eq!(serde_json::to_value(CheckResult::default()).unwrap(), json!({}));
    }

    #[test]
    fn timeouts_follow_the_output_length() {
        let mut payload = Payload::default();

        assert_eq!(execute_timeout(&payload), Duration::from_secs(600));

        payload.kind = "video".into();
        payload.duration = 5;
        assert_eq!(execute_timeout(&payload), Duration::from_secs(1800));

        payload.duration = 45;
        assert_eq!(execute_timeout(&payload), Duration::from_secs(45 * 90));
    }

    #[test]
    fn output_lookup_skips_temporary_and_record_files() {
        let directory = scratch("lookup");

        fs::write(directory.join("a.png.part"), "x").unwrap();
        fs::write(directory.join(".a.json"), "{}").unwrap();
        assert!(output_in(&directory, "a").is_none());

        fs::write(directory.join("a.webp"), "x").unwrap();
        assert_eq!(output_in(&directory, "a"), Some(directory.join("a.webp")));
        assert!(output_in(&directory, "ab").is_none());
    }

    #[tokio::test]
    async fn executes_a_video_task_and_describes_the_file() {
        let Some(sample) = thumbnail::tests::sample_video("execute", 640, 360, 7) else { return };
        let video = fs::read(&sample).unwrap();
        let _ = fs::remove_file(&sample);
        let base = Arc::new(Mutex::new(String::new()));
        let address = base.clone();

        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api/v1/model/generateVideo") => {
                assert_eq!(request.json(), json!({"model": "m", "prompt": "a cat", "duration": 5}));

                Reply::json(200, json!({"data": {"id": "v1", "status": "completed", "outputs": [format!("{}/out.mp4", address.lock().unwrap())], "draft_id": "dr1"}}))
            }
            ("GET", "/out.mp4") => Reply::bytes(200, video.clone()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        *base.lock().unwrap() = mock.base.clone();

        let directory = scratch("video").join("videos");
        let mut call = params(&mock.base, &directory);

        call.task = serde_json::from_value(json!({
            "key": "k2", "asset": "clip1", "project": "p",
            "payload": {
                "channel": {"key": "c1", "provider": "atlascloud", "baseUrl": mock.base, "model": "m",
                    "spec": {"model": "m", "kind": "video", "input": {"properties": {"prompt": {"type": "string"}, "duration": {"type": "integer"}}, "required": ["prompt"]}}},
                "kind": "video", "prompt": "a cat", "ratio": "16:9", "resolution": "720p", "duration": 5
            }
        }))
        .unwrap();

        let result = Runner::new("test").execute(call, None).await.unwrap();

        assert!(result.result.succeeded, "{}", result.result.error);
        assert_eq!(result.file.as_deref(), Some(directory.join("clip1.mp4").as_path()));
        assert_eq!((result.result.width, result.result.height, result.result.fps), (640, 360, 25.0));
        assert!((result.result.seconds - 7.0).abs() < 0.1);
        assert_eq!(result.frames.len(), 3);
        assert_eq!(thumbnail::image_config(&result.preview).unwrap(), ("jpeg", 640, 360));
        assert_eq!(result.result.draft_id, "");
    }
}
