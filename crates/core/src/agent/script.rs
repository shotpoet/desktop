//! 剧本与分集：保存、确认、历史版本，以及集的增删改与排序，数据形状与站点 `internal/agent/script.go` 一致

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Episode, ProjectNote, nullable};
use crate::api::{Client, Error};

/// 画面规格
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct ScriptSpec {
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
}

/// 段落可以修改的字段，只修改给出的项；用于剧本保存里的段落改动与 `PATCH /shots/:key`，`key` 只在集的 `shots` 里有意义
#[derive(Clone, Debug, Default, Serialize)]
pub struct ShotContentPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// 至多 80 个字符
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(rename = "shotSize", skip_serializing_if = "Option::is_none")]
    pub shot_size: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assets: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scene: Option<String>,
}

/// 剧本保存里对一集的改动：`key` 为空新建一集
#[derive(Clone, Debug, Default, Serialize)]
pub struct ScriptEpisodePatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenplay: Option<String>,
    #[serde(rename = "targetSeconds", skip_serializing_if = "Option::is_none")]
    pub target_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shots: Option<Vec<ShotContentPatch>>,
}

/// 对剧本的一次改动，只写给出的项；世界观整篇替换，可以单独保存
#[derive(Clone, Debug, Default, Serialize)]
pub struct ScriptPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worldview: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<ScriptSpec>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episodes: Option<Vec<ScriptEpisodePatch>>,
    /// 以段落标识为键
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shots: Option<BTreeMap<String, ShotContentPatch>>,
    /// 编辑器载入内容时的剧本版本号，早于当前版本时服务端只写入用户改过的段落
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<i64>,
    /// 编辑器所在页面的标识与这次保存的递增序号，同一页面较早发出、较晚到达的保存由服务端忽略
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client: Option<String>,
    #[serde(rename = "clientSeq", skip_serializing_if = "Option::is_none")]
    pub client_seq: Option<i64>,
}

/// 保存剧本的结果：`merged` 为按 `base` 合并写入
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptSaved {
    pub version: i64,
    #[serde(default)]
    pub merged: bool,
}

#[derive(Deserialize)]
struct VersionNumber {
    version: i64,
}

/// 剧本的一个历史版本：`author` 为 `user` 或 `agent`，`edited` 为用户改过的段落标识
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptVersionSummary {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub author: String,
    #[serde(default, deserialize_with = "nullable")]
    pub edited: Vec<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 历史版本里的一集
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptSnapshotEpisode {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub synopsis: String,
    #[serde(default)]
    pub screenplay: String,
}

/// 历史版本里的一个段落
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptSnapshotShot {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "shotSize")]
    pub shot_size: String,
    #[serde(default)]
    pub camera: String,
    #[serde(default)]
    pub seconds: f64,
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub dialogue: String,
    #[serde(default, deserialize_with = "nullable")]
    pub assets: Vec<String>,
    #[serde(default)]
    pub prompt: String,
    #[serde(default)]
    pub scene: String,
}

/// 历史版本里的剧本文档
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptSnapshotDocument {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub spec: ScriptSpec,
    #[serde(default)]
    pub worldview: String,
}

/// 一个剧本版本的完整快照，用于预览：`shots` 以集号为键
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptVersionDetail {
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub author: String,
    #[serde(default, deserialize_with = "nullable")]
    pub edited: Vec<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default)]
    pub document: Option<ScriptSnapshotDocument>,
    #[serde(default, deserialize_with = "nullable")]
    pub episodes: Vec<ScriptSnapshotEpisode>,
    #[serde(default)]
    pub shots: Option<BTreeMap<String, Vec<ScriptSnapshotShot>>>,
}

/// 一集可以修改的设置，只修改给出的项：`ratio` 与 `resolution` 为空字符串时沿用项目，`target_seconds` 为 0 时清除目标时长
#[derive(Clone, Debug, Default, Serialize)]
pub struct EpisodeSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub synopsis: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(rename = "targetSeconds", skip_serializing_if = "Option::is_none")]
    pub target_seconds: Option<i64>,
}

/// 剧本文档上的选区和意见，位置按编辑器文档中的 UTF-16 单元计
#[derive(Clone, Debug, Serialize)]
pub struct ScriptNoteInput {
    pub doc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub episode: Option<String>,
    pub quote: String,
    pub position: i64,
    pub note: String,
}

impl Client {
    pub async fn add_script_note(&self, project: &str, input: &ScriptNoteInput) -> Result<ProjectNote, Error> {
        let path = format!("/api/agent/projects/{project}/notes");
        let request = self.request(reqwest::Method::POST, &path)?.timeout(std::time::Duration::from_secs(25));
        self.json(request.json(input)).await
    }

    pub async fn remove_script_notes(&self, project: &str, keys: &[String]) -> Result<(), Error> {
        let path = format!("/api/agent/projects/{project}/notes/remove");
        let request = self.request(reqwest::Method::POST, &path)?.timeout(std::time::Duration::from_secs(25));
        self.json(request.json(&serde_json::json!({ "keys": keys }))).await
    }

    /// 保存用户对剧本的改动；没有实际改动时不写新版本
    pub async fn save_script(&self, project: &str, patch: &ScriptPatch) -> Result<ScriptSaved, Error> {
        self.put(&format!("/api/agent/projects/{project}/script"), patch).await
    }

    /// 确认当前剧本版本，返回版本号
    pub async fn confirm_script(&self, project: &str) -> Result<i64, Error> {
        let result: VersionNumber = self.call(reqwest::Method::POST, &format!("/api/agent/projects/{project}/script/confirm")).await?;

        Ok(result.version)
    }

    /// 剧本的历史版本，新的在前
    pub async fn script_versions(&self, project: &str) -> Result<Vec<ScriptVersionSummary>, Error> {
        Ok(self
            .get::<Option<Vec<ScriptVersionSummary>>>(&format!("/api/agent/projects/{project}/script/versions"))
            .await?
            .unwrap_or_default())
    }

    pub async fn script_version(&self, project: &str, number: i64) -> Result<ScriptVersionDetail, Error> {
        self.get(&format!("/api/agent/projects/{project}/script/versions/{number}")).await
    }

    /// 把历史版本恢复为新版本，返回新版本号；被覆盖的镜头有采用媒体或改写了用户改过的段落时为 409（`Error::Status`）
    pub async fn restore_script(&self, project: &str, number: i64) -> Result<i64, Error> {
        let result: VersionNumber =
            self.call(reqwest::Method::POST, &format!("/api/agent/projects/{project}/script/versions/{number}/restore")).await?;

        Ok(result.version)
    }

    /// 在项目末尾新增一集，标题为空时由站点取默认标题
    pub async fn add_episode(&self, project: &str, title: &str) -> Result<Episode, Error> {
        self.post(&format!("/api/agent/projects/{project}/episodes"), &serde_json::json!({ "title": title })).await
    }

    /// 在第 `index` 个位置（从 0 开始）插入新的一集，其后各集的集号依次后移
    pub async fn insert_episode(&self, project: &str, index: usize, title: &str) -> Result<Episode, Error> {
        self.post(&format!("/api/agent/projects/{project}/episodes/insert"), &serde_json::json!({ "index": index, "title": title })).await
    }

    /// 按给出的顺序排列项目的各集，`keys` 须恰好是项目的全部集
    pub async fn reorder_episodes(&self, project: &str, keys: &[String]) -> Result<(), Error> {
        self.put(&format!("/api/agent/projects/{project}/episodes/order"), &serde_json::json!({ "keys": keys })).await
    }

    pub async fn update_episode(&self, episode: &str, settings: &EpisodeSettings) -> Result<(), Error> {
        self.patch(&format!("/api/agent/episodes/{episode}"), settings).await
    }

    pub async fn delete_episode(&self, episode: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/episodes/{episode}")).await
    }
}
