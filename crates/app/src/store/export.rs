//! 存储的「导出」部分：预览的播放头状态、片段素材的本机路径与缓存、成片的导出与登记、版本改名

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use futures::future::{Either, select};
use shotpoet_core::{
    agent::{ExportRecord, ExportUpload, LocalExportRecord, Workspace as Board},
    api::Error as ApiError,
};
use shotpoet_editor::{Export, Item, Timeline, layout_timeline};
use shotpoet_exporter::{
    CancellationToken, ExportError, ExportOptions, Resolution, Source as FileSource, Toolchain, export, export_bitrate, probe, source_id,
};

use super::*;
use crate::i18n::{t, t_with, translate_server};

/// 预览的播放状态：位置与时长为时间线秒，时间线编辑器读它来画播放头
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PreviewState {
    pub position: f64,
    pub duration: f64,
    pub playing: bool,
}

/// 预览与存储之间的事件：`Changed` 为播放状态变化（位置每帧更新，不触发存储的 `notify`），其余是对预览的指令
#[derive(Clone, Debug)]
pub enum PreviewEvent {
    Changed,
    Seek(f64),
    Play,
    Pause,
    Toggle,
}

impl EventEmitter<PreviewEvent> for AppStore {}

/// 导出的阶段
#[derive(Clone, Debug, PartialEq)]
pub enum ExportPhase {
    /// 准备素材：已就绪与总数
    Preparing {
        done: usize,
        total: usize,
    },
    Rendering(f64),
    Uploading,
    Saving,
    Failed(String),
}

/// 进行中或失败的导出
#[derive(Clone)]
pub struct ExportJob {
    pub phase: ExportPhase,
    cancel: CancellationToken,
}

impl ExportJob {
    /// 正在进行（没有失败）
    pub fn busy(&self) -> bool {
        !matches!(self.phase, ExportPhase::Failed(_))
    }
}

/// 导出中心打包完成
#[derive(Clone, Debug)]
pub enum ZipEvent {
    Done,
}

impl EventEmitter<ZipEvent> for AppStore {}

#[derive(Default)]
pub struct ExportHub {
    /// 打包进度：已完成与总数
    pub zip: Option<(usize, usize)>,
    pub preview: PreviewState,
    pub volume: f32,
    pub muted: bool,
    pub job: Option<ExportJob>,
}

impl ExportHub {
    pub fn new() -> Self {
        Self { volume: 1.0, ..Self::default() }
    }
}

/// 导出对话框的选项
#[derive(Clone, Debug)]
pub struct ExportRequest {
    pub edit: String,
    pub project: String,
    pub timeline: Timeline,
    pub ratio: f64,
    /// `720p`、`1080p`、`2K`、`4K`
    pub resolution: String,
    pub fps: u32,
    pub normalize: bool,
}

/// 集或合集的画幅与分辨率档位：集没有单独设置时沿用项目
#[derive(Clone, Debug)]
pub struct EditFormat {
    pub ratio: f64,
    pub ratio_label: String,
    pub resolution: String,
}

pub fn edit_format(board: &Board, episode: &str) -> EditFormat {
    let found = board.episodes.iter().find(|item| item.key == episode);
    let ratio_label =
        found.and_then(|item| item.ratio.clone()).filter(|value| !value.is_empty()).unwrap_or_else(|| board.project.ratio.clone());
    let resolution = found
        .and_then(|item| item.resolution.clone())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| board.project.resolution.clone());
    let mut parts = ratio_label.split(':').map(|part| part.trim().parse::<f64>().unwrap_or(0.0));
    let ratio = match (parts.next(), parts.next()) {
        (Some(width), Some(height)) if width > 0.0 && height > 0.0 => width / height,
        _ => 1.0,
    };

    EditFormat { ratio, ratio_label, resolution }
}

/// 导出档位：与旧界面一致，认不出时为 1080p
pub fn default_resolution(value: &str) -> &'static str {
    ["720p", "1080p", "2K", "4K"].into_iter().find(|name| name.eq_ignore_ascii_case(value)).unwrap_or("1080p")
}

/// 没有采用视频、不会出现在成片里的段落
#[derive(Clone, Debug)]
pub struct MissingShot {
    pub label: String,
    pub seconds: f64,
    /// 最近一条可用的视频封面或分镜图（站内路径）
    pub cover: Option<String>,
}

/// 导出前的检查：集方案里没有采用视频的段落，与文件已不可用的片段数
pub fn export_check(board: &Board, scope: &str, timeline: &Timeline) -> (Vec<MissingShot>, usize) {
    let mut missing: Vec<MissingShot> = Vec::new();

    if !scope.is_empty() {
        let mut shots: Vec<_> = board
            .shots
            .iter()
            .filter(|shot| {
                shot.episode == scope
                    && shot.status == "planned"
                    && !shot.media.iter().any(|media| media.kind == "video" && media.adopted && media.status == "ready")
            })
            .collect();

        shots.sort_by_key(|shot| shot.number);

        for shot in shots {
            let mut candidates: Vec<_> = shot.media.iter().filter(|media| media.kind == "video").collect();

            candidates.sort_by_key(|media| media.number);

            let mut images: Vec<_> = shot.media.iter().filter(|media| media.kind == "image").collect();

            images.sort_by_key(|media| media.number);
            candidates.extend(images);

            let cover = candidates.iter().rev().filter(|media| media.status == "ready").find_map(|media| {
                let output = media_output(board, media)?;

                output.image.clone().or_else(|| (media.kind == "image").then(|| output.file.clone()).flatten())
            });
            let name = shot.name.trim();
            let number = format!("{:02}", shot.number);

            missing.push(MissingShot {
                label: if name.is_empty() { number } else { format!("{number} {name}") },
                seconds: shot.seconds,
                cover,
            });
        }
    }

    let invalid = timeline
        .tracks
        .iter()
        .flat_map(|track| &track.items)
        .filter(|item| item.has_source() && material_of(board, item).is_none())
        .count();

    (missing, invalid)
}

fn media_output<'a>(board: &'a Board, media: &shotpoet_core::agent::Media) -> Option<&'a shotpoet_core::agent::Output> {
    output_of(board, media.generation.as_deref(), media.output, media.upload.as_deref())
}

/// 版本或镜头媒体指向的产物：来自生成时按序号取，来自上传时按产物标识取；已删除的为 `None`
pub fn output_of<'a>(
    board: &'a Board,
    generation: Option<&str>,
    index: Option<i64>,
    upload: Option<&str>,
) -> Option<&'a shotpoet_core::agent::Output> {
    let output = match generation {
        Some(generation) => board.generations.iter().find(|item| item.key == generation)?.outputs.get(index.unwrap_or(0).max(0) as usize)?,
        None => &board.uploads.iter().find(|item| Some(item.output.id.as_str()) == upload)?.output,
    };

    output.deleted_at.is_none().then_some(output)
}

/// 片段素材的云端文件：`id` 是产物标识（本机产物按它登记），`file` 是站内路径
#[derive(Clone, Debug)]
pub struct Material {
    pub id: String,
    pub file: String,
}

/// 片段对应的文件；文字片段、没有文件或已删除的素材为 `None`
pub fn material_of(board: &Board, item: &Item) -> Option<Material> {
    let output = if let Some(key) = item.media.as_deref() {
        let media = board.shots.iter().flat_map(|shot| shot.media.iter()).find(|media| media.key == key)?;

        if media.status != "ready" {
            return None;
        }

        media_output(board, media)?
    } else {
        let name = item.upload.as_deref()?;

        match board.uploads.iter().find(|upload| upload.output.id == name) {
            Some(upload) if upload.output.deleted_at.is_none() => &upload.output,
            Some(_) => return None,
            None => board
                .generations
                .iter()
                .flat_map(|generation| generation.outputs.iter())
                .find(|output| output.id == name && output.deleted_at.is_none())?,
        }
    };

    material_of_output(output)
}

/// 产物的原文件：视频取 `video`，其次 `file`，图片再其次取预览图
pub fn material_of_output(output: &shotpoet_core::agent::Output) -> Option<Material> {
    let file = if output.location.as_deref() == Some("local") {
        Some(String::new())
    } else if output.kind == "image" {
        output.file.clone().or_else(|| output.image.clone())
    } else {
        output.video.clone().or_else(|| output.file.clone())
    }?;

    Some(Material { id: output.id.clone(), file })
}

/// 应用缓存目录里的云端素材
fn cache_dir() -> PathBuf {
    directories::ProjectDirs::from("ai", "shotpoet", "ShotPoet")
        .map_or_else(|| std::env::temp_dir().join("shotpoet"), |dirs| dirs.cache_dir().to_path_buf())
}

/// 解析素材文件所需的一切：云端客户端、本机工作目录与工作台快照，可在任意线程使用
#[derive(Clone)]
pub struct Materials {
    client: Arc<Client>,
    workspace: Option<Arc<Workspace>>,
    board: Arc<Board>,
}

impl Materials {
    /// 时间线里各片段的本机文件（键为片段标识）：本机产物取工作目录里的文件，云端文件下载到缓存；`progress` 回报已就绪与总数；
    /// 解析不到的片段不在结果里
    pub async fn resolve(&self, timeline: &Timeline, progress: impl Fn(usize, usize)) -> HashMap<String, PathBuf> {
        let items: Vec<(&Item, Material)> = timeline
            .tracks
            .iter()
            .flat_map(|track| &track.items)
            .filter_map(|item| Some((item, material_of(&self.board, item)?)))
            .collect();
        let mut unique: Vec<&Material> = Vec::new();

        for (_, material) in &items {
            if !unique.iter().any(|known| known.id == material.id) {
                unique.push(material);
            }
        }

        let mut files: HashMap<String, PathBuf> = HashMap::new();
        let total = unique.len();

        progress(0, total);

        for (done, material) in unique.into_iter().enumerate() {
            if let Some(path) = self.file_of(material).await {
                files.insert(material.id.clone(), path);
            }

            progress(done + 1, total);
        }

        items.into_iter().filter_map(|(item, material)| Some((item.key.clone(), files.get(&material.id)?.clone()))).collect()
    }

    /// 一个素材的本机文件
    pub async fn file_of(&self, material: &Material) -> Option<PathBuf> {
        if let Some(workspace) = &self.workspace
            && let Ok(Some(path)) = workspace.locate(&material.id, None).await
        {
            return Some(path);
        }
        if material.file.is_empty() {
            return None;
        }

        let extension = Path::new(material.file.split('?').next().unwrap_or_default())
            .extension()
            .and_then(|value| value.to_str())
            .unwrap_or("bin")
            .to_owned();
        let safe: String =
            material.id.chars().map(|char| if char.is_ascii_alphanumeric() || char == '-' || char == '_' { char } else { '_' }).collect();
        let target = cache_dir().join("media").join(format!("{safe}.{extension}"));

        if target.metadata().is_ok_and(|meta| meta.len() > 0) {
            return Some(target);
        }

        self.download(&material.file, &target).await.ok().map(|()| target)
    }

    /// 把站内文件下载到 `target`：先写 `.part`，写完改名
    async fn download(&self, path: &str, target: &Path) -> Result<(), String> {
        let path = if path.starts_with('/') && !path.starts_with("//") {
            path.to_owned()
        } else {
            url_path(self.client.site().as_str(), path).ok_or_else(|| "unsupported file address".to_owned())?
        };
        let mut response = self
            .client
            .request(reqwest_get(), &path)
            .map_err(|error| error.to_string())?
            .send()
            .await
            .map_err(|error| error.to_string())?;

        if !response.status().is_success() {
            return Err(format!("status {}", response.status()));
        }

        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }

        let part = target.with_extension(format!("part-{}", client_key()));
        let mut file = std::fs::File::create(&part).map_err(|error| error.to_string())?;

        while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
            std::io::Write::write_all(&mut file, &chunk).map_err(|error| error.to_string())?;
        }

        drop(file);
        std::fs::rename(&part, target).map_err(|error| error.to_string())
    }
}

/// 站内绝对地址折成路径；其他站点的地址不支持
fn url_path(site: &str, address: &str) -> Option<String> {
    let rest = address.strip_prefix(site.trim_end_matches('/'))?;

    rest.starts_with('/').then(|| rest.to_owned())
}

fn reqwest_get() -> reqwest::Method {
    reqwest::Method::GET
}

/// 导出失败的原因，已转成界面文案；`Cancelled` 为用户停止
enum Failure {
    Cancelled,
    Message(String),
}

impl From<ExportError> for Failure {
    fn from(error: ExportError) -> Self {
        match error {
            ExportError::Cancelled => Failure::Cancelled,
            ExportError::Empty => Failure::Message(t("agent.editing.empty")),
            ExportError::Unsupported(message) => {
                eprintln!("export unsupported: {message}");

                Failure::Message(t("agent.editing.exportUnsupported"))
            }
            other => {
                eprintln!("export failed: {other}");

                Failure::Message(t("agent.editing.exportFailed"))
            }
        }
    }
}

fn api_failure(error: &ApiError) -> Failure {
    match error {
        ApiError::Status { message, .. }
        | ApiError::Server(message)
        | ApiError::PaymentRequired { message }
        | ApiError::RateLimited { message, .. }
            if !message.is_empty() =>
        {
            Failure::Message(translate_server(message))
        }
        _ => Failure::Message(t("agent.editing.exportFailed")),
    }
}

fn with_path(error: &ApiError, output: &Path) -> Failure {
    match api_failure(error) {
        Failure::Message(message) => Failure::Message(format!("{message}\n{}", output.display())),
        failure => failure,
    }
}

/// 登记结果未知：网络错误或 5xx，云端可能已经登记
fn result_unknown(error: &ApiError) -> bool {
    !matches!(error, ApiError::Status { status, .. } if *status < 500)
        && !matches!(error, ApiError::PaymentRequired { .. } | ApiError::RateLimited { .. } | ApiError::Unauthorized | ApiError::Expired)
}

/// 本机成片登记遇到未知结果时的重试间隔
const RECORD_DELAYS: [u64; 3] = [2000, 5000, 15000];

fn client_key() -> String {
    use std::hash::{BuildHasher, Hasher};

    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();

    hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_nanos()));
    hasher.write_u32(std::process::id());

    let first = hasher.finish();

    hasher.write_u64(first);

    format!("{first:016x}{:016x}", hasher.finish())
}

/// 导出的结果：云端登记的记录，成片留在本机需要手动处理时为文件路径
struct Done {
    record: ExportRecord,
    manual: Option<PathBuf>,
}

type Shared = Arc<Mutex<ExportPhase>>;

fn set(shared: &Shared, phase: ExportPhase) {
    *shared.lock().unwrap() = phase;
}

/// 取视频第一帧作封面：长边不超过 2048，JPEG
fn poster_of(tools: &Toolchain, video: &Path, target: &Path) -> Option<Vec<u8>> {
    let status = std::process::Command::new(&tools.ffmpeg)
        .args(["-v", "error", "-y", "-ss", "0.1", "-i"])
        .arg(video)
        .args(["-frames:v", "1", "-vf", "scale='min(2048,iw)':-2", "-q:v", "3"])
        .arg(target)
        .stdin(std::process::Stdio::null())
        .status()
        .ok()?;

    if !status.success() {
        // 视频短于 0.1 秒时取第一帧
        let again = std::process::Command::new(&tools.ffmpeg)
            .args(["-v", "error", "-y", "-i"])
            .arg(video)
            .args(["-frames:v", "1", "-vf", "scale='min(2048,iw)':-2", "-q:v", "3"])
            .arg(target)
            .stdin(std::process::Stdio::null())
            .status()
            .ok()?;

        if !again.success() {
            return None;
        }
    }

    std::fs::read(target).ok()
}

fn downloads() -> Option<PathBuf> {
    directories::UserDirs::new().and_then(|dirs| dirs.download_dir().map(Path::to_path_buf))
}

mod canvas;
#[derive(Clone)]
pub struct CanvasFilm {
    pub upload: String,
    pub name: String,
}
impl gpui_kit::EventEmitter<CanvasFilm> for AppStore {}

struct Pipeline {
    canvas: bool,
    local_canvas: bool,
    materials: Materials,
    client: Arc<Client>,
    destination: Option<(Arc<Workspace>, String)>,
}

async fn run(context: Pipeline, request: ExportRequest, shared: Shared, cancel: CancellationToken) -> Result<Done, Failure> {
    let resolution = Resolution::parse(&request.resolution).unwrap_or(Resolution::P1080);

    set(&shared, ExportPhase::Preparing { done: 0, total: 0 });

    // 素材：本机产物与缓存的云端文件
    let progress = shared.clone();
    let files =
        context.materials.resolve(&request.timeline, move |done, total| set(&progress, ExportPhase::Preparing { done, total })).await;

    if cancel.is_cancelled() {
        return Err(Failure::Cancelled);
    }

    let tools = Toolchain::locate(None).map_err(Failure::from)?;
    let mut sources: HashMap<String, FileSource> = HashMap::new();

    for item in request.timeline.tracks.iter().flat_map(|track| &track.items).filter(|item| item.has_source()) {
        let Some(id) = source_id(item) else { continue };
        let Some(path) = files.get(&item.key) else { return Err(Failure::from(ExportError::Missing(id.to_owned()))) };

        if !sources.contains_key(id) {
            let tools = tools.clone();
            let (path, name) = (path.clone(), id.to_owned());
            let source = tokio::task::spawn_blocking(move || probe(&tools, &path, &name))
                .await
                .map_err(|_| Failure::Message(t("agent.editing.exportFailed")))?
                .map_err(Failure::from)?;

            sources.insert(id.to_owned(), source);
        }
    }

    // 渲染
    let directory =
        if let Some((workspace, _)) = &context.destination { workspace.data_dir().join("exports") } else { cache_dir().join("exports") };

    std::fs::create_dir_all(&directory).map_err(|_| Failure::Message(t("agent.editing.exportFailed")))?;

    let output = directory.join(format!("{}.mp4", client_key()));
    let options = ExportOptions {
        local: context.destination.is_some() || context.canvas,
        normalize: request.normalize,
        ..ExportOptions::new(resolution, request.fps, request.ratio)
    };
    let timeline = request.timeline.clone();
    let render_progress = shared.clone();
    let render_cancel = cancel.clone();
    let render_output = output.clone();

    set(&shared, ExportPhase::Rendering(0.0));

    let report = tokio::task::spawn_blocking(move || {
        export(
            &timeline,
            &sources,
            &options,
            &render_output,
            move |progress| set(&render_progress, ExportPhase::Rendering(progress.fraction())),
            render_cancel,
        )
    })
    .await
    .map_err(|_| Failure::Message(t("agent.editing.exportFailed")))?;
    let report = match report {
        Ok(report) => report,
        Err(error) => {
            let _ = std::fs::remove_file(&output);

            return Err(error.into());
        }
    };

    for warning in &report.warnings {
        eprintln!("export warning: {warning}");
    }

    let result = publish(&context, &request, &shared, &tools, &output, &report.width, &report.height).await;
    let remove = if context.destination.is_some() {
        matches!(result, Err(Failure::Cancelled))
    } else if context.canvas {
        result.as_ref().is_ok_and(|done| done.manual.as_ref() != Some(&output))
    } else {
        true
    };
    if remove {
        let _ = std::fs::remove_file(&output);
    }

    result
}

async fn publish(
    context: &Pipeline,
    request: &ExportRequest,
    shared: &Shared,
    tools: &Toolchain,
    output: &Path,
    width: &u32,
    height: &u32,
) -> Result<Done, Failure> {
    let retained = |key: &str| Failure::Message(format!("{}\n{}", t(key), output.display()));
    let video = || {
        std::fs::read(output).map_err(|_| {
            if context.destination.is_some() || context.canvas {
                retained("agent.editing.exportWriteFailed")
            } else {
                Failure::Message(t("agent.editing.exportWriteFailed"))
            }
        })
    };

    if context.canvas {
        let bytes = if context.local_canvas { None } else { Some(video()?) };
        return canvas::publish(context, request, shared, output, bytes).await;
    }
    if let Some((workspace, library)) = &context.destination {
        set(shared, ExportPhase::Saving);

        let poster_path = output.with_extension("jpg");
        let poster = poster_of(tools, output, &poster_path);
        let _ = std::fs::remove_file(&poster_path);
        let poster = poster.ok_or_else(|| retained("agent.editing.exportFailed"))?;

        let input = LocalExportRecord {
            timeline: request.timeline.clone(),
            resolution: request.resolution.clone(),
            fps: f64::from(request.fps),
            width: *width,
            height: *height,
            poster,
            client_key: client_key(),
        };
        let mut attempt = 0;

        let record = loop {
            match context.client.record_local_export(&request.edit, &input).await {
                Ok(record) => break record,
                Err(error) => {
                    if !result_unknown(&error) || attempt >= RECORD_DELAYS.len() {
                        return Err(with_path(&error, output));
                    }
                }
            }

            tokio::time::sleep(Duration::from_millis(RECORD_DELAYS[attempt])).await;
            attempt += 1;
        };

        let name = record.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| format!("{}.mp4", record.name));
        let manual = workspace
            .queue_export(library, output, record.upload.as_deref().unwrap_or_default(), &request.project, &name)
            .await
            .err()
            .map(|_| output.to_owned());

        return Ok(Done { record, manual });
    }

    set(shared, ExportPhase::Uploading);

    let video = video()?;
    let record = context
        .client
        .upload_export(
            &request.edit,
            video.clone(),
            &ExportUpload { timeline: request.timeline.clone(), resolution: request.resolution.clone(), fps: request.fps },
        )
        .await
        .map_err(|error| api_failure(&error))?;

    // 云端成片同时存一份到本机下载目录，文件名为资源库里的文件名
    if let Some(directory) = downloads() {
        let _ = std::fs::create_dir_all(&directory);
        let name = record.title.clone().filter(|title| !title.is_empty()).unwrap_or_else(|| format!("{}.mp4", record.name));
        let target = directory.join(shotpoet_local::workspace::export_name(&name, 1));

        if !target.exists() {
            let _ = std::fs::write(target, &video);
        }
    }

    Ok(Done { record, manual: None })
}

impl AppStore {
    // ---------- 预览 ----------

    /// 预览汇报状态：不触发存储的 `notify`，订阅 `PreviewEvent::Changed` 的视图自行读取
    pub fn report_preview(&mut self, state: PreviewState, cx: &mut Context<Self>) {
        if self.export.preview == state {
            return;
        }

        self.export.preview = state;
        cx.emit(PreviewEvent::Changed);
    }

    pub fn seek_preview(&mut self, time: f64, cx: &mut Context<Self>) {
        self.export.preview.position = time.max(0.0);
        cx.emit(PreviewEvent::Seek(time));
        cx.emit(PreviewEvent::Changed);
    }

    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        cx.emit(PreviewEvent::Toggle);
    }

    pub fn play_preview(&mut self, cx: &mut Context<Self>) {
        cx.emit(PreviewEvent::Play);
    }

    pub fn pause_preview(&mut self, cx: &mut Context<Self>) {
        cx.emit(PreviewEvent::Pause);
    }

    // ---------- 素材 ----------

    /// 解析素材文件用的快照
    pub fn materials(&self) -> Option<Materials> {
        Some(Materials {
            client: self.client.clone(),
            workspace: self.local.as_ref().map(|local| local.workspace.clone()),
            board: Arc::new(self.board.clone()?),
        })
    }

    // ---------- 提示 ----------

    /// 显示一条提示（统一的 `ui::toast`）
    pub fn notify_export(&mut self, text: String, ok: bool, cx: &mut Context<Self>) {
        crate::ui::toast::show(cx, text, ok);
    }

    // ---------- 导出 ----------

    /// 成片是否写在本机：选定了产物目录时写在本机
    pub fn export_local(&self) -> bool {
        self.root.is_some()
    }

    /// 开始导出：准备素材、渲染、登记并保存到磁盘资源库，进度写进 `export.job`
    pub fn start_export(&mut self, request: ExportRequest, cx: &mut Context<Self>) {
        if self.export.job.as_ref().is_some_and(ExportJob::busy) {
            return;
        }

        let Some(materials) = self.materials() else { return };
        let cancel = CancellationToken::new();
        let shared: Shared = Arc::new(Mutex::new(ExportPhase::Preparing { done: 0, total: 0 }));
        let root = self.root.clone();
        let client = self.client.clone();
        let canvas = self.canvas_board.is_some();
        let local_canvas = self.local_cuts();
        let epoch = self.epoch;

        self.export.job = Some(ExportJob { phase: ExportPhase::Preparing { done: 0, total: 0 }, cancel: cancel.clone() });
        cx.notify();

        let resolution = request.resolution.clone();
        let progress = shared.clone();
        let handle = shotpoet_core::spawn(async move {
            let destination = if let Some(root) = root {
                let error = || Failure::Message(t("agent.editing.exportWriteFailed"));
                let workspace = materials.workspace.clone().ok_or_else(error)?;
                let library = workspace.export_library(&root).await.map_err(|_| error())?;
                Some((workspace, library))
            } else {
                None
            };
            run(Pipeline { canvas, local_canvas, materials, client, destination }, request, progress, cancel).await
        });

        cx.spawn(async move |this, cx| {
            let mut handle = handle;
            let result = loop {
                let tick = cx.background_executor().timer(Duration::from_millis(120));

                match select(&mut handle, tick).await {
                    Either::Left((result, _)) => break result,
                    Either::Right(_) => {
                        let phase = shared.lock().unwrap().clone();
                        let alive = this.update(cx, |this, cx| {
                            if let Some(job) = this.export.job.as_mut().filter(|job| job.phase != phase) {
                                job.phase = phase;
                                cx.notify();
                            }
                        });

                        if alive.is_err() {
                            return;
                        }
                    }
                }
            };

            let _ = this.update(cx, |this, cx| match result {
                Ok(Ok(done)) => {
                    this.export.job = None;
                    this.finish_export(done, epoch, cx);
                }
                Ok(Err(Failure::Cancelled)) => {
                    this.export.job = None;
                    cx.notify();
                }
                failure => {
                    if let Some(job) = this.export.job.as_mut() {
                        let message = match failure {
                            Ok(Err(Failure::Message(message))) => message,
                            _ => t_with("agent.editing.exportFailed", &[("resolution", resolution.clone())]),
                        };
                        job.phase = ExportPhase::Failed(message);
                    }

                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn finish_export(&mut self, done: Done, epoch: u64, cx: &mut Context<Self>) {
        if let Some(local) = &self.local {
            local.saver.now();
        }
        let record = done.record;
        let name = record.name.clone();

        if self.canvas_board.is_some() {
            self.export.job = None;
            if let Some(path) = done.manual {
                self.notify_export(
                    t_with("agent.editing.exportedManual", &[("name", name.clone()), ("path", path.display().to_string())]),
                    true,
                    cx,
                );
            } else if record.error.is_some() {
                self.notify_export(t_with("agent.editing.exportUploadFailed", &[("name", name.clone())]), false, cx);
            }
            if let Some(upload) = record.upload {
                cx.emit(CanvasFilm { upload, name });
            }
            cx.notify();
            return;
        }
        if self.epoch == epoch
            && let Some(board) = self.board.as_mut()
        {
            board.exports.retain(|export| export.key != record.key);
            board.exports.push(Export {
                key: record.key.clone(),
                episode: record.episode.clone(),
                edit: record.edit.clone(),
                number: record.number,
                name: record.name.clone(),
                status: record.status.clone(),
                error: record.error.clone(),
                resolution: record.resolution.clone(),
                fps: record.fps.map(|fps| fps as f64),
                upload: record.upload.clone(),
                title: record.title.clone(),
                created_at: record.created_at.clone(),
            });
        }

        let text = match done.manual {
            Some(path) => t_with("agent.editing.exportedManual", &[("name", name), ("path", path.display().to_string())]),
            None => t_with("agent.editing.exported", &[("name", name)]),
        };

        self.notify_export(text, true, cx);
        self.reload_board(cx);
    }

    /// 停止导出
    pub fn cancel_export(&mut self, cx: &mut Context<Self>) {
        if let Some(job) = self.export.job.as_ref().filter(|job| job.busy()) {
            job.cancel.cancel();
        }

        cx.notify();
    }

    /// 关闭失败提示，回到导出设置
    pub fn dismiss_export(&mut self, cx: &mut Context<Self>) {
        if self.export.job.as_ref().is_some_and(|job| !job.busy()) {
            self.export.job = None;
            cx.notify();
        }
    }

    /// 导出是否已超过上传体积：写在云端的成片要在 95 MB 以内
    pub fn export_fits(&self, resolution: &str, seconds: f64) -> bool {
        export_bitrate(
            Resolution::parse(resolution).unwrap_or(Resolution::P1080),
            seconds,
            self.export_local() || self.canvas_board.is_some(),
        )
        .is_some()
    }

    // ---------- 版本 ----------

    /// 成片版本改名：先改本地，失败时恢复并提示
    pub fn rename_export_version(&mut self, key: &str, name: &str, cx: &mut Context<Self>) {
        let name = name.trim().to_owned();
        let Some(board) = self.board.as_mut() else { return };
        let Some(export) = board.exports.iter_mut().find(|export| export.key == key) else { return };

        if name.is_empty() || name == export.name {
            return;
        }

        let previous = std::mem::replace(&mut export.name, name.clone());
        let (key, client, epoch) = (key.to_owned(), self.client.clone(), self.epoch);

        cx.notify();

        cx.spawn(async move |this, cx| {
            let target = key.clone();
            let result = shotpoet_core::spawn(async move { client.rename_export(&target, &name).await }).await;

            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }

                if let Ok(Err(error)) = result {
                    if let Some(export) = this.board.as_mut().and_then(|board| board.exports.iter_mut().find(|export| export.key == key)) {
                        export.name = previous;
                    }

                    let text = match &error {
                        ApiError::Status { message, .. } | ApiError::Server(message) if !message.is_empty() => translate_server(message),
                        _ => t("agent.editing.renameFailed"),
                    };

                    this.notify_export(text, false, cx);
                }
            });
        })
        .detach();
    }

    /// 成片版本对应的产物（预览图与原文件）
    pub fn export_output(&self, upload: &str) -> Option<shotpoet_core::agent::Output> {
        let board = self.board.as_ref()?;

        board.uploads.iter().find(|item| item.output.id == upload).map(|item| item.output.clone()).or_else(|| {
            board.generations.iter().flat_map(|generation| generation.outputs.iter()).find(|output| output.id == upload).cloned()
        })
    }

    /// 成片版本的本机文件：本机产物或下载到缓存的云端文件
    pub fn export_file(&self, upload: &str) -> Option<Material> {
        let board = self.board.as_ref()?;

        material_of(board, &Item { key: String::new(), upload: Some(upload.to_owned()), ..Default::default() })
    }

    /// 下载一个成片版本到本机下载目录，完成后在文件管理器中显示
    pub fn download_export(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(export) = self.board.as_ref().and_then(|board| board.exports.iter().find(|export| export.key == key)).cloned() else {
            return;
        };
        let Some(material) = export.upload.as_deref().and_then(|upload| self.export_file(upload)) else { return };
        let Some(materials) = self.materials() else { return };
        let name = shotpoet_local::workspace::export_name(
            export.title.as_deref().filter(|title| !title.is_empty()).unwrap_or(&format!("{}.mp4", export.name)),
            1,
        );

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let file = materials.file_of(&material).await?;
                let directory = downloads()?;
                let mut target = directory.join(&name);
                let mut sequence = 1;

                while target.exists() {
                    sequence += 1;
                    target = directory.join(shotpoet_local::workspace::export_name(&name, sequence));
                }

                std::fs::copy(file, &target).ok()?;

                Some(target)
            })
            .await;

            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(path)) => {
                    cx.reveal_path(&path);
                    this.notify_export(path.display().to_string(), true, cx);
                }
                _ => this.notify_export(t("agent.export.failedToast"), false, cx),
            });
        })
        .detach();
    }

    /// 时间线的总时长（秒），按工作台里的素材信息推算
    pub fn timeline_seconds(&self, timeline: &Timeline) -> f64 {
        layout_timeline(timeline, |item| self.sources.get(&item.key)).duration
    }
}

// ---------- 导出中心：打包 ----------

/// 打包的一个文件：素材文件（本机或云端）或现成的内容
pub struct ZipFile {
    pub name: String,
    pub material: Option<Material>,
    pub bytes: Option<Vec<u8>>,
}

const CRC_POLY: u32 = 0xedb8_8320;

fn crc32(data: &[u8]) -> u32 {
    let table: Vec<u32> = (0..256u32)
        .map(|index| {
            let mut value = index;

            for _ in 0..8 {
                value = if value & 1 == 1 { CRC_POLY ^ (value >> 1) } else { value >> 1 };
            }

            value
        })
        .collect();
    let mut crc = 0xffff_ffffu32;

    for byte in data {
        crc = table[((crc ^ u32::from(*byte)) & 0xff) as usize] ^ (crc >> 8);
    }

    crc ^ 0xffff_ffff
}

/// DOS 格式的现在的时间与日期
fn dos_now() -> (u16, u16) {
    let seconds = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |time| time.as_secs());
    let (days, rest) = (seconds / 86400, seconds % 86400);
    let (hour, minute, second) = (rest / 3600, rest % 3600 / 60, rest % 60);
    // 公历日期（UTC）
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };

    (
        ((hour << 11) | (minute << 5) | (second / 2)) as u16,
        ((((year - 1980).max(0) as u64) << 9) | ((month as u64) << 5) | day as u64) as u16,
    )
}

/// 不压缩的 ZIP：逐个文件写入，文件名用 UTF-8
struct ZipWriter {
    file: std::io::BufWriter<std::fs::File>,
    central: Vec<u8>,
    offset: u32,
    count: u16,
    time: (u16, u16),
}

impl ZipWriter {
    fn create(path: &Path) -> std::io::Result<Self> {
        Ok(Self { file: std::io::BufWriter::new(std::fs::File::create(path)?), central: Vec::new(), offset: 0, count: 0, time: dos_now() })
    }

    fn add(&mut self, name: &str, data: &[u8]) -> std::io::Result<()> {
        use std::io::Write;

        let crc = crc32(data);
        let (time, day) = self.time;
        let size = data.len() as u32;
        let mut local = Vec::with_capacity(30 + name.len());

        local.extend([0x50, 0x4b, 0x03, 0x04]);
        local.extend(20u16.to_le_bytes());
        local.extend(0x0800u16.to_le_bytes());
        local.extend(0u16.to_le_bytes());
        local.extend(time.to_le_bytes());
        local.extend(day.to_le_bytes());
        local.extend(crc.to_le_bytes());
        local.extend(size.to_le_bytes());
        local.extend(size.to_le_bytes());
        local.extend((name.len() as u16).to_le_bytes());
        local.extend(0u16.to_le_bytes());
        local.extend(name.as_bytes());

        self.file.write_all(&local)?;
        self.file.write_all(data)?;

        self.central.extend([0x50, 0x4b, 0x01, 0x02]);
        self.central.extend(20u16.to_le_bytes());
        self.central.extend(20u16.to_le_bytes());
        self.central.extend(0x0800u16.to_le_bytes());
        self.central.extend(0u16.to_le_bytes());
        self.central.extend(time.to_le_bytes());
        self.central.extend(day.to_le_bytes());
        self.central.extend(crc.to_le_bytes());
        self.central.extend(size.to_le_bytes());
        self.central.extend(size.to_le_bytes());
        self.central.extend((name.len() as u16).to_le_bytes());
        self.central.extend([0u8; 12]);
        self.central.extend(self.offset.to_le_bytes());
        self.central.extend(name.as_bytes());

        self.offset += local.len() as u32 + size;
        self.count += 1;

        Ok(())
    }

    fn finish(mut self) -> std::io::Result<()> {
        use std::io::Write;

        self.file.write_all(&self.central)?;

        let mut end = Vec::with_capacity(22);

        end.extend([0x50, 0x4b, 0x05, 0x06]);
        end.extend([0u8; 4]);
        end.extend(self.count.to_le_bytes());
        end.extend(self.count.to_le_bytes());
        end.extend((self.central.len() as u32).to_le_bytes());
        end.extend(self.offset.to_le_bytes());
        end.extend(0u16.to_le_bytes());

        self.file.write_all(&end)?;
        self.file.flush()
    }
}

impl AppStore {
    /// 读取还没缓存的预览图（站内路径）
    pub fn fetch_images(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        for path in paths {
            if !self.images.claim(&path) {
                continue;
            }

            let client = self.client.clone();
            let key = path.clone();

            cx.spawn(async move |this, cx| {
                let result = shotpoet_core::spawn(async move { client.bytes(&key).await }).await;
                let image = match result {
                    Ok(Ok((bytes, content_type))) => crate::images::decode(bytes, content_type.as_deref()),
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

    /// 把一组文件打包成下载目录里的 `<name>.zip`，完成后在文件管理器中显示并提示
    pub fn export_zip(&mut self, name: String, files: Vec<ZipFile>, cx: &mut Context<Self>) {
        if self.export.zip.is_some() {
            return;
        }

        let Some(materials) = self.materials() else { return };
        let total = files.len();
        let shared = Arc::new(Mutex::new(0usize));
        let progress = shared.clone();

        self.export.zip = Some((0, total));
        cx.notify();

        let handle = shotpoet_core::spawn(async move {
            let directory = downloads().ok_or(())?;

            std::fs::create_dir_all(&directory).map_err(|_| ())?;

            let mut target = directory.join(format!("{name}.zip"));
            let mut sequence = 1;

            while target.exists() {
                sequence += 1;
                target = directory.join(format!("{name} ({sequence}).zip"));
            }

            let mut writer = ZipWriter::create(&target).map_err(|_| ())?;

            for file in files {
                let data = match (file.bytes, file.material) {
                    (Some(bytes), _) => bytes,
                    (None, Some(material)) => {
                        let path = materials.file_of(&material).await.ok_or(())?;

                        std::fs::read(path).map_err(|_| ())?
                    }
                    _ => return Err(()),
                };

                writer.add(&file.name, &data).map_err(|_| ())?;
                *progress.lock().unwrap() += 1;
            }

            writer.finish().map_err(|_| ())?;

            Ok::<PathBuf, ()>(target)
        });

        cx.spawn(async move |this, cx| {
            let mut handle = handle;
            let result = loop {
                let tick = cx.background_executor().timer(Duration::from_millis(120));

                match select(&mut handle, tick).await {
                    Either::Left((result, _)) => break result,
                    Either::Right(_) => {
                        let done = *shared.lock().unwrap();

                        if this
                            .update(cx, |this, cx| {
                                if this.export.zip.is_some() {
                                    this.export.zip = Some((done, total));
                                    cx.notify();
                                }
                            })
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            };

            let _ = this.update(cx, |this, cx| {
                this.export.zip = None;

                match result {
                    Ok(Ok(path)) => {
                        cx.reveal_path(&path);
                        this.notify_export(t_with("agent.export.done", &[("count", total.to_string())]), true, cx);
                        cx.emit(ZipEvent::Done);
                    }
                    _ => this.notify_export(t("agent.export.failedToast"), false, cx),
                }

                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::{Board, ZipWriter, client_key, crc32, default_resolution, edit_format};

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn zip_has_local_headers_and_the_end_record() {
        let path = std::env::temp_dir().join(format!("shotpoet-zip-{}.zip", client_key()));
        let mut writer = ZipWriter::create(&path).unwrap();

        writer.add("a.txt", b"hello").unwrap();
        writer.add("b/c.txt", b"world!").unwrap();
        writer.finish().unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let _ = std::fs::remove_file(&path);

        assert_eq!(&bytes[..4], &[0x50, 0x4b, 3, 4]);
        assert_eq!(&bytes[bytes.len() - 22..bytes.len() - 18], &[0x50, 0x4b, 5, 6]);
        assert_eq!(u16::from_le_bytes([bytes[bytes.len() - 12], bytes[bytes.len() - 11]]), 2);
    }

    #[test]
    fn format_from_episode_or_project() {
        let mut board = Board::default();

        board.project.ratio = "9:16".into();
        board.project.resolution = "720p".into();
        board.episodes.push(shotpoet_core::agent::Episode { key: "e1".into(), ratio: Some("1:1".into()), ..Default::default() });

        let episode = edit_format(&board, "e1");
        let collection = edit_format(&board, "");

        assert_eq!((episode.ratio, episode.resolution.as_str()), (1.0, "720p"));
        assert!((collection.ratio - 9.0 / 16.0).abs() < 1e-9);
        assert_eq!(default_resolution("2k"), "2K");
        assert_eq!(default_resolution("8K"), "1080p");
    }
}
