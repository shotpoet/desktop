//! 平台 Agent 接口：项目、对话与消息，数据形状与站点 `internal/agent/serialize.go` 一致

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use shotpoet_editor::{Edit, Export, Item, SourceInfo, SourceKind};

use crate::api::{Client, Error};

/// Agent 项目，只取列表与侧栏用到的字段
#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub assets: i64,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

/// 对话状态：`idle` 空闲、`running` 运行中、`waiting` 等待用户
#[derive(Clone, Debug, Deserialize)]
pub struct Session {
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub step: String,
    #[serde(default)]
    pub pending: bool,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

impl Session {
    /// 对话是否在工作，界面据此加快刷新
    pub fn busy(&self) -> bool {
        self.pending || self.status == "running"
    }
}

/// 消息：`kind` 决定 `content` 的形状，未识别的种类按 `Value` 保留
#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    pub seq: i64,
    pub role: String,
    pub kind: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default)]
    pub content: Value,
}

impl Message {
    /// 文本类内容（`text`、`thought`、`operation`、`event`）的正文
    pub fn text(&self) -> Option<&str> {
        self.content.get("text").and_then(Value::as_str)
    }
}

/// 一次读取消息的结果
#[derive(Debug, Deserialize)]
pub struct Page {
    pub session: Session,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default, rename = "hasMore")]
    pub has_more: bool,
}

/// 接口里的空列表可能序列化为 `null`
fn nullable<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// 项目详情：画面规格、模型与剧本版本
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProjectDetail {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default, rename = "scriptVersion")]
    pub script_version: i64,
    #[serde(default, rename = "scriptConfirmedVersion")]
    pub script_confirmed_version: i64,
    #[serde(default)]
    pub version: i64,
    #[serde(default, rename = "storyboardStale")]
    pub storyboard_stale: bool,
}

/// 剧本：`body` 为 Markdown 正文，`worldview` 为世界观文档的 Markdown 正文
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Script {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub worldview: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Episode {
    pub key: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub synopsis: String,
}

/// 镜头的一个版本（图片或视频）：`status` 为 `pending`、`ready`、`failed`、`missing`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Media {
    pub key: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub generation: Option<String>,
    #[serde(default)]
    pub output: Option<i64>,
    #[serde(default)]
    pub upload: Option<String>,
    #[serde(default)]
    pub adopted: bool,
    #[serde(default)]
    pub status: String,
}

/// 故事板的段落：`status` 为 `planned` 或 `skipped`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Shot {
    pub key: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub seconds: f64,
    #[serde(default)]
    pub prompt: String,
    #[serde(default, deserialize_with = "nullable")]
    pub assets: Vec<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub media: Vec<Media>,
}

/// 资产版本：来自一次生成的某个产物，或一个上传文件
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Version {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub generation: Option<String>,
    #[serde(default)]
    pub output: Option<i64>,
    #[serde(default)]
    pub upload: Option<String>,
}

/// 生成的一个产物：`image` 是预览图（视频为封面）的站内地址，`file` 是原文件
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Output {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    /// 产物的时长（秒），视频与音频才有
    #[serde(default)]
    pub duration: f64,
    #[serde(default, rename = "deletedAt")]
    pub deleted_at: Option<String>,
}

/// 一次生成，工作台只用到它的标识与产物
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Generation {
    pub key: String,
    /// 请求生成的视频时长（秒）
    #[serde(default)]
    pub duration: f64,
    #[serde(default, deserialize_with = "nullable")]
    pub outputs: Vec<Output>,
}

/// 上传文件
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Upload {
    #[serde(default)]
    pub output: Output,
}

/// 资产：`kind` 为 `character`、`scene`、`prop`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Asset {
    pub key: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, deserialize_with = "nullable")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub medium: String,
    #[serde(default)]
    pub layout: String,
    #[serde(default)]
    pub current: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub versions: Vec<Version>,
}

/// 工作台的内容：只取画布上用到的部分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Workspace {
    #[serde(default)]
    pub project: ProjectDetail,
    #[serde(default)]
    pub script: Option<Script>,
    #[serde(default, deserialize_with = "nullable")]
    pub episodes: Vec<Episode>,
    #[serde(default, deserialize_with = "nullable")]
    pub shots: Vec<Shot>,
    #[serde(default, deserialize_with = "nullable")]
    pub assets: Vec<Asset>,
    #[serde(default, deserialize_with = "nullable")]
    pub generations: Vec<Generation>,
    #[serde(default, deserialize_with = "nullable")]
    pub uploads: Vec<Upload>,
    #[serde(default, deserialize_with = "nullable")]
    pub edits: Vec<Edit>,
    #[serde(default, deserialize_with = "nullable")]
    pub exports: Vec<Export>,
    #[serde(default, deserialize_with = "nullable")]
    pub sessions: Vec<Session>,
    #[serde(default)]
    pub credits: i64,
}

impl Workspace {
    /// 版本或镜头媒体指向的产物：来自生成时按序号取，来自上传时按产物标识取
    fn output(&self, generation: Option<&str>, index: Option<i64>, upload: Option<&str>) -> Option<&Output> {
        let output = if let Some(key) = generation {
            self.generations.iter().find(|item| item.key == key)?.outputs.get(index.unwrap_or(0).max(0) as usize)?
        } else {
            &self.uploads.iter().find(|item| Some(item.output.id.as_str()) == upload)?.output
        };

        (output.deleted_at.is_none()).then_some(output)
    }

    /// 剪辑片段的素材信息：段落媒体按标识在镜头里找，上传文件按产物标识找；文字片段与找不到的素材为 `None`。
    /// 时长取产物自己的时长，没有时取生成请求的时长；`src` 为预览图地址
    pub fn source_of(&self, item: &Item) -> Option<SourceInfo> {
        let (generation, output) = if let Some(key) = item.media.as_deref() {
            let media = self.shots.iter().flat_map(|shot| shot.media.iter()).find(|media| media.key == key)?;
            let generation = media.generation.as_deref().and_then(|generation| self.generations.iter().find(|item| item.key == generation));
            (generation, self.output(media.generation.as_deref(), media.output, media.upload.as_deref())?)
        } else {
            let name = item.upload.as_deref()?;
            (None, &self.uploads.iter().find(|upload| upload.output.id == name)?.output)
        };

        let kind = match output.kind.as_str() {
            "image" => SourceKind::Image,
            "audio" => SourceKind::Audio,
            _ => SourceKind::Video,
        };
        let duration = if output.duration > 0.0 { output.duration } else { generation.map_or(0.0, |generation| generation.duration) };

        Some(SourceInfo { kind, src: output.image.clone().or_else(|| output.file.clone()).unwrap_or_default(), duration, width: output.width.max(0) as u32, height: output.height.max(0) as u32 })
    }

    /// 资产当前版本的预览图地址，当前版本找不到时取最后一个版本
    pub fn asset_image(&self, asset: &Asset) -> Option<&str> {
        let version = asset.versions.iter().find(|version| version.number == asset.current).or(asset.versions.last())?;

        self.output(version.generation.as_deref(), version.output, version.upload.as_deref())?.image.as_deref()
    }

    /// 镜头的缩略图地址：优先取采用的媒体，其次取最后一个有预览图的媒体
    pub fn shot_image(&self, shot: &Shot) -> Option<&str> {
        let preview = |media: &Media| self.output(media.generation.as_deref(), media.output, media.upload.as_deref())?.image.as_deref();

        shot.media.iter().find(|media| media.adopted).and_then(preview).or_else(|| shot.media.iter().rev().find_map(preview))
    }
}

#[derive(Deserialize)]
struct ProjectVersion {
    version: i64,
}

#[derive(Serialize)]
struct Text<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct Title<'a> {
    title: &'a str,
}

impl Client {
    pub async fn projects(&self) -> Result<Vec<Project>, Error> {
        self.get("/api/agent/projects").await
    }

    /// 新建项目，名称为空时由站点取默认名称
    pub async fn create_project(&self, name: &str) -> Result<Project, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
        }

        self.post("/api/agent/projects", &Body { name }).await
    }

    /// 读取项目的工作台
    pub async fn workspace(&self, project: &str) -> Result<Workspace, Error> {
        self.get(&format!("/api/agent/projects/{project}")).await
    }

    /// 项目的当前版本号，工作台内容变化时加一，界面据此决定是否重新读取
    pub async fn project_version(&self, project: &str) -> Result<i64, Error> {
        let version: ProjectVersion = self.get(&format!("/api/agent/projects/{project}/version")).await?;

        Ok(version.version)
    }

    pub async fn create_session(&self, project: &str, title: &str) -> Result<Session, Error> {
        self.post(&format!("/api/agent/projects/{project}/sessions"), &Title { title }).await
    }

    /// 读取消息：`after` 为 0 且 `limit` 大于 0 时取最近一页，`after` 大于 0 时读取其后的新消息；
    /// `watched` 是界面持有的、状态还可能变化的卡片序号，变化后的卡片随结果带回，界面按序号替换
    pub async fn messages(&self, session: &str, after: i64, limit: u32, watched: &[i64]) -> Result<Page, Error> {
        let mut path = format!("/api/agent/sessions/{session}/messages?after={after}&limit={limit}");
        if !watched.is_empty() {
            let cards: Vec<String> = watched.iter().take(100).map(i64::to_string).collect();
            path.push_str(&format!("&cards={}", cards.join(",")));
        }

        self.get(&path).await
    }

    /// 发送一条文字消息
    pub async fn send_message(&self, session: &str, text: &str) -> Result<Message, Error> {
        self.post(&format!("/api/agent/sessions/{session}/messages"), &Text { text }).await
    }

    pub async fn stop_session(&self, session: &str) -> Result<Session, Error> {
        self.post(&format!("/api/agent/sessions/{session}/stop"), &serde_json::json!({})).await
    }
}
