//! Agent 工作台：项目、剧本、分集、镜头、资产与它们的接口，数据形状与站点 `internal/agent/serialize.go` 一致

use serde::{Deserialize, Serialize};

use shotpoet_editor::{Edit, Export, Item, SourceInfo, SourceKind};

use super::{ScriptSpec, Session, nullable};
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
    #[serde(default, rename = "imageModel")]
    pub image_model: String,
    #[serde(default, rename = "videoModel")]
    pub video_model: String,
    /// 选用的风格标识，没有时为空
    #[serde(default)]
    pub style: String,
    /// 封面产物
    #[serde(default, deserialize_with = "nullable")]
    pub covers: Vec<Output>,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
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
    #[serde(default, rename = "imageModel")]
    pub image_model: String,
    #[serde(default, rename = "videoModel")]
    pub video_model: String,
    #[serde(default)]
    pub style: String,
    #[serde(default)]
    pub assets: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub covers: Vec<Output>,
    /// 剧本里用户改过的段落标识
    #[serde(default, rename = "scriptEdited", deserialize_with = "nullable")]
    pub script_edited: Vec<String>,
    /// 故事板的段落统一使用项目的视频模型与参数
    #[serde(default, rename = "segmentLocked")]
    pub segment_locked: bool,
    /// Agent 发起的生成在账户有对应的自带渠道且桌面客户端在线时交给本机执行
    #[serde(default, rename = "ownChannel")]
    pub own_channel: bool,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

/// 剧本：`body` 为 Markdown 正文，`worldview` 为世界观文档的 Markdown 正文
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Script {
    #[serde(default)]
    pub body: String,
    /// 画面规格
    #[serde(default)]
    pub spec: ScriptSpec,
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
    /// 分场剧本的 Markdown
    #[serde(default)]
    pub screenplay: String,
    #[serde(default, rename = "screenplayStats")]
    pub screenplay_stats: Option<ScreenplayStats>,
    /// 目标时长（秒），0 为没有
    #[serde(default, rename = "targetSeconds")]
    pub target_seconds: i64,
    /// 为空表示沿用项目
    #[serde(default)]
    pub ratio: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
}

/// 分场剧本的场次、台词与估算秒数
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScreenplayStats {
    #[serde(default)]
    pub scenes: i64,
    #[serde(default)]
    pub lines: i64,
    #[serde(default)]
    pub beats: i64,
    #[serde(default)]
    pub seconds: f64,
    #[serde(default, deserialize_with = "nullable")]
    pub issues: Vec<String>,
}

/// 镜头的一个版本（图片或视频）：`status` 为 `pending`、`ready`、`failed`、`missing`
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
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
    pub prompt: String,
    #[serde(default)]
    pub adopted: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

/// 故事板的段落：`status` 为 `planned` 或 `skipped`
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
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
    /// 所属分场剧本的场次编号
    #[serde(default)]
    pub scene: String,
    /// 段落写入后这一场的正文改过
    #[serde(default, rename = "sceneStale")]
    pub scene_stale: bool,
    /// 段落自选的视频模型，没有自选时省略
    #[serde(default, rename = "videoModel")]
    pub video_model: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub media: Vec<Media>,
    /// 最近一次视频生成失败且没有写出媒体时的原因
    #[serde(default, rename = "videoFailure")]
    pub video_failure: Option<String>,
}

/// 资产版本：来自一次生成的某个产物，或一个上传文件
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Version {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub generation: Option<String>,
    #[serde(default)]
    pub output: Option<i64>,
    #[serde(default)]
    pub upload: Option<String>,
    #[serde(default)]
    pub prompt: String,
    /// `agent`、`upload`、`library`
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 生成的一个产物：`image` 是预览图（视频为封面）的站内地址，`file` 是原文件
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Output {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub label: String,
    #[serde(default, rename = "aiGenerated")]
    pub ai_generated: bool,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub file: Option<String>,
    /// 视频产物的播放地址
    #[serde(default)]
    pub video: Option<String>,
    /// 原文件的大小（字节），未知时为 0
    #[serde(default, rename = "storageBytes")]
    pub storage_bytes: i64,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    /// 产物的时长（秒），视频与音频才有
    #[serde(default)]
    pub duration: f64,
    #[serde(default, rename = "deletedAt")]
    pub deleted_at: Option<String>,
    /// 为 `local` 时原文件在桌面客户端所在的本机
    #[serde(default)]
    pub location: Option<String>,
    /// 原文件在云端的产物保存到本地文件夹前的云端地址
    #[serde(default, rename = "cloudFile")]
    pub cloud_file: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

/// 一次生成，工作台只用到它的标识与产物
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Generation {
    pub key: String,
    #[serde(default)]
    pub title: String,
    /// 生成用的模型，进度按它的平均耗时估算
    #[serde(default)]
    pub model: String,
    /// 请求生成的视频时长（秒）
    #[serde(default)]
    pub duration: f64,
    /// 生成的视频是否带声音
    #[serde(default)]
    pub sound: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    pub outputs: Vec<Output>,
}

/// 上传文件，接口里与 `output` 同级的 `aiGenerated` 记在 `output.ai_generated`
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(from = "UploadRecord")]
pub struct Upload {
    pub title: String,
    pub output: Output,
}

#[derive(Deserialize)]
struct UploadRecord {
    #[serde(default)]
    title: String,
    #[serde(default)]
    output: Output,
    #[serde(default, rename = "aiGenerated")]
    ai_generated: Option<bool>,
}

impl From<UploadRecord> for Upload {
    fn from(record: UploadRecord) -> Self {
        let mut output = record.output;
        output.ai_generated |= record.ai_generated == Some(true);

        Self { title: record.title, output }
    }
}

impl Output {
    pub fn display_name(&self) -> Option<&str> {
        [self.label.as_str(), self.title.as_str()].into_iter().find(|s| !s.is_empty())
    }
}

impl Upload {
    pub fn display_name(&self) -> &str {
        self.output.display_name().unwrap_or(if self.title.is_empty() { &self.output.id } else { &self.title })
    }
}

/// 资产：`kind` 为 `character`、`scene`、`prop`
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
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
    /// 剧本文档上的批注
    #[serde(default, deserialize_with = "nullable")]
    pub notes: Vec<ProjectNote>,
    #[serde(default)]
    pub credits: i64,
    /// 团队工作区里当前成员本月剩余的额度，不限额或个人工作区为 `None`
    #[serde(default, rename = "memberLeft")]
    pub member_left: Option<i64>,
}

/// 剧本文档上的一条批注
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProjectNote {
    pub key: String,
    #[serde(default)]
    pub doc: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub position: Option<i64>,
    #[serde(default)]
    pub note: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

impl Workspace {
    /// 版本或镜头媒体指向的产物：来自生成时按序号取，来自上传时按产物标识取
    pub fn output(&self, generation: Option<&str>, index: Option<i64>, upload: Option<&str>) -> Option<&Output> {
        let output = if let Some(key) = generation {
            self.generations.iter().find(|item| item.key == key)?.outputs.get(index.unwrap_or(0).max(0) as usize)?
        } else {
            &self.uploads.iter().find(|item| Some(item.output.id.as_str()) == upload)?.output
        };

        (output.deleted_at.is_none()).then_some(output)
    }

    /// 按产物标识找资源库的文件：先找上传文件，再找生成的产物
    pub fn file_output(&self, id: &str) -> Option<(Option<&Generation>, &Output)> {
        if let Some(upload) = self.uploads.iter().find(|upload| upload.output.id == id) {
            return Some((None, &upload.output));
        }

        self.generations
            .iter()
            .find_map(|generation| generation.outputs.iter().find(|output| output.id == id).map(|output| (Some(generation), output)))
    }

    /// 剪辑片段的素材信息：段落媒体按标识在镜头里找，资源库的文件按产物标识找；文字片段与找不到的素材为 `None`。
    /// 时长取产物自己的时长，没有时取生成请求的时长；`src` 为预览图地址
    pub fn source_of(&self, item: &Item) -> Option<SourceInfo> {
        let (generation, output) = if let Some(key) = item.media.as_deref() {
            let media = self.shots.iter().flat_map(|shot| shot.media.iter()).find(|media| media.key == key)?;
            let generation = media.generation.as_deref().and_then(|generation| self.generations.iter().find(|item| item.key == generation));
            (generation, self.output(media.generation.as_deref(), media.output, media.upload.as_deref())?)
        } else {
            self.file_output(item.upload.as_deref()?)?
        };

        let kind = match output.kind.as_str() {
            "image" => SourceKind::Image,
            "audio" => SourceKind::Audio,
            _ => SourceKind::Video,
        };
        let duration = if output.duration > 0.0 { output.duration } else { generation.map_or(0.0, |generation| generation.duration) };

        Some(SourceInfo {
            kind,
            src: output.image.clone().or_else(|| output.file.clone()).unwrap_or_default(),
            duration,
            width: output.width.max(0) as u32,
            height: output.height.max(0) as u32,
        })
    }

    /// 剪辑片段素材的原文件地址（视频、图片或音频），找不到时为 `None`
    pub fn source_file(&self, item: &Item) -> Option<String> {
        let output = if let Some(key) = item.media.as_deref() {
            let media = self.shots.iter().flat_map(|shot| shot.media.iter()).find(|media| media.key == key)?;
            self.output(media.generation.as_deref(), media.output, media.upload.as_deref())?
        } else {
            self.file_output(item.upload.as_deref()?)?.1
        };

        output.file.clone().or_else(|| output.image.clone())
    }

    /// 上传文件的名称
    pub fn upload_title(&self, item: &Item) -> Option<&str> {
        let name = item.upload.as_deref()?;
        let title = match self.uploads.iter().find(|upload| upload.output.id == name) {
            Some(upload) => upload.display_name(),
            None => self.file_output(name).map(|(generation, output)| {
                output.display_name().unwrap_or_else(|| generation.map_or("", |generation| generation.title.as_str()))
            })?,
        };

        Some(title).filter(|title| !title.is_empty())
    }

    /// 资产当前版本的预览图地址，当前版本找不到时取最后一个版本
    pub fn asset_image(&self, asset: &Asset) -> Option<&str> {
        let version = asset.versions.iter().find(|version| version.number == asset.current).or(asset.versions.last())?;

        self.output(version.generation.as_deref(), version.output, version.upload.as_deref())?.image.as_deref()
    }

    /// 媒体指向的产物
    pub fn media_output(&self, media: &Media) -> Option<&Output> {
        self.output(media.generation.as_deref(), media.output, media.upload.as_deref())
    }

    /// 镜头优先取视频封面，没有可用视频时取站位图。同类中优先采用版本，其次取最新完成的候选
    pub fn shot_image(&self, shot: &Shot) -> Option<&str> {
        let selected = |kind: &str| {
            shot.media
                .iter()
                .filter(|media| media.kind == kind && media.status == "ready")
                .max_by_key(|media| (media.adopted, media.number))
        };

        self.media_output(selected("video").or_else(|| selected("image"))?)?.image.as_deref()
    }
}

#[derive(Deserialize)]
struct ProjectVersion {
    version: i64,
}

/// 工作台的状态：版本号、账户余额与成员本月剩余的额度，界面轮询用
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ProjectState {
    #[serde(default)]
    pub version: i64,
    #[serde(default)]
    pub credits: i64,
    #[serde(default, rename = "memberLeft")]
    pub member_left: Option<i64>,
}

/// 项目可以修改的设置，只修改给出的项：`style` 为空字符串时不限定风格
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProjectPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(rename = "imageModel", skip_serializing_if = "Option::is_none")]
    pub image_model: Option<String>,
    #[serde(rename = "videoModel", skip_serializing_if = "Option::is_none")]
    pub video_model: Option<String>,
    #[serde(rename = "segmentLocked", skip_serializing_if = "Option::is_none")]
    pub segment_locked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(rename = "ownChannel", skip_serializing_if = "Option::is_none")]
    pub own_channel: Option<bool>,
}

impl Client {
    pub async fn projects(&self) -> Result<Vec<Project>, Error> {
        Ok(self.get::<Option<Vec<Project>>>("/api/agent/projects").await?.unwrap_or_default())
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

    /// 版本号连同账户余额与成员本月剩余额度，轮询用
    pub async fn project_state(&self, project: &str) -> Result<ProjectState, Error> {
        self.get(&format!("/api/agent/projects/{project}/version")).await
    }

    /// 改名或修改项目默认的画幅、分辨率、模型与风格，只修改给出的项
    pub async fn update_project(&self, project: &str, patch: &ProjectPatch) -> Result<Project, Error> {
        self.patch(&format!("/api/agent/projects/{project}"), patch).await
    }

    /// 删除项目及其剧本、资产、镜头、剪辑与对话，生成记录、上传文件与成片留在资源库
    pub async fn delete_project(&self, project: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/projects/{project}")).await
    }
}
