//! 镜头（故事板段落）：修改、排序、媒体、报价与生成，以及发送到画布，数据形状与站点 `internal/agent/shot.go`、`segment.go` 一致

use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{Media, MediaSource, ShotContentPatch, nullable};
use crate::api::{Client, Error};

/// 段落自选的视频模型与分辨率，只修改给出的项；项目统一设置段落时不能修改
#[derive(Clone, Debug, Default, Serialize)]
pub struct ShotSettings {
    #[serde(rename = "videoModel", skip_serializing_if = "Option::is_none")]
    pub video_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
}

/// 段落按当前设置生成一段视频的报价：`error` 为不能生成的原因，`sound` 为生成的视频是否带声音
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SegmentQuote {
    #[serde(default)]
    pub shot: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, rename = "modelName")]
    pub model_name: Option<String>,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub sound: bool,
    #[serde(default)]
    pub error: Option<String>,
}

/// 发送到画布的结果：关联的画布项目、这些段落在画布上的节点与其中新建的节点数
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CanvasSend {
    #[serde(default)]
    pub project: CanvasSendProject,
    #[serde(default, deserialize_with = "nullable")]
    pub nodes: Vec<String>,
    #[serde(default)]
    pub created: i64,
}

/// 关联的画布项目：`board` 为它的画布的随机标识
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CanvasSendProject {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub board: String,
}

#[derive(Deserialize)]
struct Key {
    key: String,
}

#[derive(Deserialize)]
struct SessionKey {
    session: String,
}

impl Client {
    /// 只修改给出的字段
    pub async fn update_shot(&self, shot: &str, patch: &ShotContentPatch) -> Result<(), Error> {
        self.patch(&format!("/api/agent/shots/{shot}"), patch).await
    }

    pub async fn update_shot_settings(&self, shot: &str, settings: &ShotSettings) -> Result<(), Error> {
        self.patch(&format!("/api/agent/shots/{shot}/settings"), settings).await
    }

    /// 在一集的第 `index` 个位置（从 0 开始）插入一个空段落，返回段落的标识
    pub async fn add_segment(&self, episode: &str, index: usize) -> Result<String, Error> {
        let result: Key = self.post(&format!("/api/agent/episodes/{episode}/shots"), &serde_json::json!({ "index": index })).await?;

        Ok(result.key)
    }

    /// 按给出的顺序排列这一集的段落，`keys` 可含其他集的段落（移到这一集）
    pub async fn reorder_shots(&self, episode: &str, keys: &[String]) -> Result<(), Error> {
        self.put(&format!("/api/agent/episodes/{episode}/shots/order"), &serde_json::json!({ "keys": keys })).await
    }

    /// 删除段落；段落有采用的媒体时为 409（`Error::Status`）
    pub async fn delete_shot(&self, shot: &str) -> Result<(), Error> {
        self.call(Method::DELETE, &format!("/api/agent/shots/{shot}")).await
    }

    /// 给段落加一张分镜图或一段视频：`kind` 为 `image` 或 `video`，视频直接采用，图片在没有分镜图时成为当前
    pub async fn add_shot_media(&self, shot: &str, kind: &str, source: &MediaSource) -> Result<Media, Error> {
        self.send_source(&format!("/api/agent/shots/{shot}/media"), &[("kind", kind)], Some(source)).await
    }

    /// 采用段落的一项媒体，只能采用 `ready` 的
    pub async fn adopt_shot_media(&self, shot: &str, media: &str) -> Result<(), Error> {
        self.call(Method::PUT, &format!("/api/agent/shots/{shot}/media/{media}/adopt")).await
    }

    /// 修改段落一项媒体的提示词，返回修改后的媒体
    pub async fn update_shot_media_prompt(&self, shot: &str, media: &str, prompt: &str) -> Result<Media, Error> {
        self.patch(&format!("/api/agent/shots/{shot}/media/{media}"), &serde_json::json!({ "prompt": prompt })).await
    }

    /// 按项目当前的视频模型、比例与分辨率给全部段落报价
    pub async fn quote_segments(&self, project: &str) -> Result<Vec<SegmentQuote>, Error> {
        Ok(self.get::<Option<Vec<SegmentQuote>>>(&format!("/api/agent/projects/{project}/segments/quote")).await?.unwrap_or_default())
    }

    /// 不经计划卡，按当前设置为段落各生成一段视频，成功后自动采用；`expected` 是界面上显示的总积分，
    /// 重算不一致时为 409（`Error::Status`）；`session` 为空时由站点取最近的对话。返回写入生成块的对话
    pub async fn generate_segments(&self, project: &str, session: Option<&str>, shots: &[String], expected: i64) -> Result<String, Error> {
        let body = serde_json::json!({ "session": session.unwrap_or(""), "shots": shots, "expected": expected });
        let result: SessionKey = self.post(&format!("/api/agent/projects/{project}/segments/generate"), &body).await?;

        Ok(result.session)
    }

    /// 把段落发送到项目关联的画布项目，还没有关联时由站点新建一个画布项目并关联
    pub async fn send_segments_to_canvas(&self, project: &str, shots: &[String]) -> Result<CanvasSend, Error> {
        self.post(&format!("/api/agent/projects/{project}/canvas"), &serde_json::json!({ "shots": shots })).await
    }
}
