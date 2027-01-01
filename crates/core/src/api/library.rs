//! 资源库：上传文件、收藏、删除、合集与公开链接，数据形状与站点 `internal/server/library.go`、`share.go` 一致

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use futures_util::{StreamExt as _, stream};
use reqwest::{Body, Method, multipart};
use serde::{Deserialize, Serialize, de::IgnoredAny};
use tokio::io::AsyncReadExt as _;

use super::{Client, Error};
use crate::agent::nullable;

/// 能上传到资源库的文件类型，与旧客户端一致
pub const UPLOAD_ACCEPT: &[&str] =
    &["image/png", "image/jpeg", "image/webp", "video/mp4", "video/webm", "audio/mpeg", "audio/wav", "audio/ogg"];

/// 单次上传按这个大小分块读取并上报进度
const CHUNK: usize = 64 * 1024;

/// 单个文件等待上传名额的最长时间
const UPLOAD_PATIENCE: Duration = Duration::from_secs(120);

/// 媒体类型
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum MediaKind {
    #[default]
    Image,
    Video,
    Audio,
}

/// 上传文件或生成结果的一个产物，字段取自站点 `outputItem`，省略的字段按默认值读取；
/// `image` 是预览图，`file` 是原文件，`location` 为 `local` 时原文件在桌面客户端所在的本机
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Output {
    pub id: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default)]
    pub favorite: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub video: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub fps: f64,
    #[serde(default)]
    pub location: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default, rename = "deletedAt")]
    pub deleted_at: Option<String>,
    #[serde(default)]
    pub duration: i64,
    #[serde(default, rename = "storageBytes")]
    pub storage_bytes: i64,
    #[serde(default, rename = "createdAt")]
    pub created_at: Option<String>,
}

impl Output {
    /// 界面优先使用发起人语言的名称，文件名仍取 `title`
    pub fn display_name(&self) -> Option<&str> {
        [self.label.as_str(), self.title.as_str()].into_iter().find(|s| !s.is_empty())
    }
}

/// 资源库里的一个上传文件
#[derive(Clone, Debug, Deserialize)]
pub struct Upload {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    pub output: Output,
    /// 是否含有生成的内容，来源不明时为 `None`
    #[serde(default, rename = "aiGenerated")]
    pub ai_generated: Option<bool>,
}

impl Upload {
    pub fn display_name(&self) -> &str {
        self.output.display_name().unwrap_or(if self.title.is_empty() { &self.output.id } else { &self.title })
    }
}

/// 资源库里的一次生成：只取选图用到的字段，`kind` 为 `image` 或 `video`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LibraryGeneration {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub kind: MediaKind,
    #[serde(default)]
    pub title: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default)]
    pub duration: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub outputs: Vec<Output>,
    /// 发起这次生成的 Agent 项目
    #[serde(default)]
    pub agent: Option<GenerationProject>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct GenerationProject {
    pub key: String,
    #[serde(default)]
    pub name: String,
}

/// 合集：`key` 是接口使用的标识，改名后不变，`slug` 是资源库地址中的短语，随名称更新；
/// 新建与修改的响应不含 `names`，读取为空列表
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Collection {
    pub key: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
    #[serde(default, deserialize_with = "nullable")]
    pub names: Vec<String>,
}

/// 新建或修改合集的内容，只发送给出的项：`names` 为加入（`remove` 为真时为移出）的资产名称
#[derive(Clone, Debug, Default, Serialize)]
pub struct CollectionSave {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub names: Option<Vec<String>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub remove: bool,
}

/// 资产的公开链接：`token` 拼成 `/s/<令牌>`
#[derive(Clone, Debug, Deserialize)]
pub struct ShareLink {
    pub token: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default, rename = "allowDownload")]
    pub allow_download: bool,
    #[serde(default, rename = "aiDeclared")]
    pub ai_declared: bool,
    #[serde(default, rename = "hasOriginal")]
    pub has_original: bool,
}

/// 要上传的文件内容：内存中的字节，或本机文件（分块读取，不整个读进内存）
#[derive(Clone, Debug)]
pub enum UploadSource {
    Bytes(Vec<u8>),
    Path(PathBuf),
}

/// 要上传的文件：`name` 是上传时的文件名，`mime` 为空时按文件名的扩展名推断
#[derive(Clone, Debug)]
pub struct UploadFile {
    pub name: String,
    pub mime: Option<String>,
    pub source: UploadSource,
}

impl UploadFile {
    pub fn bytes(name: impl Into<String>, data: Vec<u8>) -> Self {
        Self { name: name.into(), mime: None, source: UploadSource::Bytes(data) }
    }

    /// 本机文件，文件名取路径的最后一段
    pub fn path(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref();
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();

        Self { name, mime: None, source: UploadSource::Path(path.to_owned()) }
    }

    pub fn with_mime(mut self, mime: impl Into<String>) -> Self {
        self.mime = Some(mime.into());
        self
    }

    fn mime(&self) -> String {
        self.mime.clone().unwrap_or_else(|| mime_guess::from_path(&self.name).first_or_octet_stream().essence_str().to_owned())
    }

    /// 构造 multipart 的文件部分：按块产出内容，每块发出后调用 `progress(已发送字节, 总字节)`
    pub(crate) async fn part(&self, progress: Option<Progress>) -> Result<multipart::Part, Error> {
        let total = match &self.source {
            UploadSource::Bytes(data) => data.len() as u64,
            UploadSource::Path(path) => tokio::fs::metadata(path).await?.len(),
        };
        let sent = Arc::new(AtomicU64::new(0));
        let report = move |size: usize| {
            let done = sent.fetch_add(size as u64, Ordering::SeqCst) + size as u64;

            if let Some(progress) = &progress {
                (progress.lock().unwrap())(done, total);
            }
        };

        let body = match &self.source {
            UploadSource::Bytes(data) => {
                let chunks: Vec<bytes::Bytes> = data.chunks(CHUNK).map(bytes::Bytes::copy_from_slice).collect();

                Body::wrap_stream(stream::iter(chunks).map(move |chunk| {
                    report(chunk.len());
                    Ok::<_, std::io::Error>(chunk)
                }))
            }
            UploadSource::Path(path) => {
                let file = tokio::fs::File::open(path).await?;

                Body::wrap_stream(stream::unfold((file, report), |(mut file, report)| async move {
                    let mut buffer = vec![0u8; CHUNK];

                    match file.read(&mut buffer).await {
                        Ok(0) => None,
                        Ok(read) => {
                            buffer.truncate(read);
                            report(read);
                            Some((Ok(bytes::Bytes::from(buffer)), (file, report)))
                        }
                        Err(error) => Some((Err(error), (file, report))),
                    }
                }))
            }
        };

        Ok(multipart::Part::stream_with_length(body, total).file_name(self.name.clone()).mime_str(&self.mime())?)
    }
}

/// 上传进度回调：参数为已发送与总字节数
pub(crate) type Progress = Arc<Mutex<dyn FnMut(u64, u64) + Send>>;

#[derive(Serialize)]
struct Favorite {
    favorite: bool,
}

#[derive(Serialize)]
struct Names<'a> {
    names: &'a [String],
}

#[derive(Serialize)]
struct ShareSettings {
    #[serde(rename = "allowDownload", skip_serializing_if = "Option::is_none")]
    allow_download: Option<bool>,
    #[serde(rename = "aiDeclared", skip_serializing_if = "Option::is_none")]
    ai_declared: Option<bool>,
}

/// 与 `encodeURIComponent` 一致的路径段编码：字母、数字与 `-_.~` 以外的字节写成 `%XX`
pub(super) fn segment(value: &str) -> String {
    value.bytes().fold(String::new(), |mut text, byte| {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            text.push(byte as char);
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }

        text
    })
}

fn asset_path(name: &str, suffix: &str) -> String {
    format!("/api/assets/{}{suffix}", segment(name))
}

impl Client {
    /// 当前账户的上传文件
    pub async fn uploads(&self) -> Result<Vec<Upload>, Error> {
        let uploads: Option<Vec<Upload>> = self.get("/api/uploads").await?;

        Ok(uploads.unwrap_or_default())
    }

    /// 上传一个文件到资源库，成功返回新建的上传文件；超过大小限制等由站点以非 2xx 拒绝
    pub async fn upload(&self, file: &UploadFile) -> Result<Upload, Error> {
        self.send_upload(file, None).await
    }

    /// 上传并上报进度：回调参数为已发送与总字节数，发送完毕后到响应返回之前不再回调
    pub async fn upload_with_progress(&self, file: &UploadFile, progress: impl FnMut(u64, u64) + Send + 'static) -> Result<Upload, Error> {
        self.send_upload(file, Some(Arc::new(Mutex::new(progress)))).await
    }

    async fn send_upload(&self, file: &UploadFile, progress: Option<Progress>) -> Result<Upload, Error> {
        let started = Instant::now();

        // 上传名额或每分钟的数量用完时，按站点给出的时间重传
        loop {
            let form = multipart::Form::new().part("file", file.part(progress.clone()).await?);

            match self.post_form("/api/uploads", form).await {
                Err(Error::RateLimited { retry_after, .. }) if started.elapsed() < UPLOAD_PATIENCE => {
                    tokio::time::sleep(Duration::from_secs(retry_after.unwrap_or(5).clamp(1, 60))).await;
                }
                result => return result,
            }
        }
    }

    /// 收藏或取消收藏资产（生成结果或上传文件，按名称）
    /// 最近的生成记录，新的在前，资源库选图用；`limit` 为条数上限
    pub async fn library_generations(&self, limit: u32) -> Result<Vec<LibraryGeneration>, Error> {
        Ok(self.get::<Option<Vec<LibraryGeneration>>>(&format!("/api/generations?limit={limit}")).await?.unwrap_or_default())
    }

    pub async fn set_favorite(&self, name: &str, favorite: bool) -> Result<(), Error> {
        self.put::<_, IgnoredAny>(&asset_path(name, "/favorite"), &Favorite { favorite }).await.map(drop)
    }

    /// 删除资产（生成结果或上传文件，按名称）
    pub async fn delete_assets(&self, names: &[String]) -> Result<(), Error> {
        self.json::<IgnoredAny>(self.request(Method::DELETE, "/api/assets")?.json(&Names { names })).await.map(drop)
    }

    pub async fn collections(&self) -> Result<Vec<Collection>, Error> {
        let collections: Option<Vec<Collection>> = self.get("/api/collections").await?;

        Ok(collections.unwrap_or_default())
    }

    /// 新建合集，`names` 给出时一并加入这些资产
    pub async fn create_collection(&self, save: &CollectionSave) -> Result<Collection, Error> {
        self.post("/api/collections", save).await
    }

    /// 合集改名，或加入、移出资产
    pub async fn update_collection(&self, key: &str, save: &CollectionSave) -> Result<Collection, Error> {
        self.patch(&format!("/api/collections/{key}"), save).await
    }

    /// 删除合集，只删除合集记录
    pub async fn delete_collection(&self, key: &str) -> Result<(), Error> {
        self.call::<IgnoredAny>(Method::DELETE, &format!("/api/collections/{key}")).await.map(drop)
    }

    /// 资产当前有效的公开链接，没有时为 `None`
    pub async fn share_link(&self, name: &str) -> Result<Option<ShareLink>, Error> {
        self.get(&asset_path(name, "/share")).await
    }

    /// 创建公开链接，已有有效链接时返回它；`allow_download` 为空时沿用站点默认
    pub async fn create_share(&self, name: &str, allow_download: Option<bool>) -> Result<Option<ShareLink>, Error> {
        self.save_share(name, allow_download, None).await
    }

    /// 创建或更新公开链接，未指定的选项保留当前设置
    pub async fn save_share(
        &self,
        name: &str,
        allow_download: Option<bool>,
        ai_declared: Option<bool>,
    ) -> Result<Option<ShareLink>, Error> {
        if allow_download.is_none() && ai_declared.is_none() {
            self.call(Method::POST, &asset_path(name, "/share")).await
        } else {
            self.post(&asset_path(name, "/share"), &ShareSettings { allow_download, ai_declared }).await
        }
    }

    /// 撤销公开链接
    pub async fn revoke_share(&self, name: &str) -> Result<(), Error> {
        self.call::<IgnoredAny>(Method::DELETE, &asset_path(name, "/share")).await.map(drop)
    }
}
