//! 自带渠道与自定义模型：云端只保存元数据，API Key 与 ComfyUI 工作流只存本机（`crate::credentials::Store`），请求体里没有凭证；
//! 字段与站点 `internal/server/local_tasks.go`、`own_models.go` 一致

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Client, Error};
use crate::{agent::nullable, credentials::Entry};

/// 渠道名称的最多字符数，与后端一致
pub const MAX_NAME_LENGTH: usize = 60;

/// 自带渠道：`model` 是产品模型，`upstream_model` 是上游模型 ID（方舟另可填推理接入点 ID），为空时沿用平台同一供应商的路由
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Channel {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, rename = "upstreamModel")]
    pub upstream_model: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 新建与修改渠道的请求体，修改时供应商与产品模型不可改；`enabled` 为 `None` 时不发送
#[derive(Clone, Debug, Default, Serialize)]
pub struct ChannelInput {
    pub name: String,
    pub provider: String,
    pub model: String,
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "upstreamModel")]
    pub upstream_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl ChannelInput {
    /// 以现有渠道为底，只改启用状态（列表里的启用开关）
    pub fn toggled(channel: &Channel, enabled: bool) -> Self {
        Self {
            name: channel.name.clone(),
            provider: channel.provider.clone(),
            model: channel.model.clone(),
            base_url: channel.base_url.clone(),
            upstream_model: channel.upstream_model.clone(),
            enabled: Some(enabled),
        }
    }
}

/// 供应商协议下能承接的产品模型：`routed` 表示平台的路由有这个供应商，可以不填上游模型 ID
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct ProviderModel {
    pub id: String,
    #[serde(default)]
    pub routed: bool,
}

/// 供应商协议：`balance` 表示保存前由执行器查一次余额，`upstream_model` 表示能填写上游模型 ID，`credential` 为凭证的形式
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Provider {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
    #[serde(default)]
    pub documentation: String,
    #[serde(default)]
    pub credential: String,
    #[serde(default)]
    pub balance: bool,
    #[serde(default, rename = "upstreamModel")]
    pub upstream_model: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub models: Vec<ProviderModel>,
}

/// 自定义模型支持的生成方式与参数；`sound` 为 `''`、`on`、`off` 或 `optional`，没有时省略
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct OwnModelSpec {
    #[serde(default, deserialize_with = "nullable")]
    pub modes: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub ratios: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub resolutions: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub durations: Vec<i64>,
    #[serde(default, rename = "maxReferences", skip_serializing_if = "is_zero")]
    pub max_references: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sound: String,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// 自定义视频模型：`id` 为产品模型 ID（`own:<标识>`），凭证只存本机
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct OwnModel {
    pub key: String,
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default, rename = "baseUrl")]
    pub base_url: String,
    #[serde(default, rename = "upstreamModel")]
    pub upstream_model: String,
    #[serde(default)]
    pub spec: OwnModelSpec,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 新建与修改自定义模型的请求体；`enabled` 为 `None` 时不发送
#[derive(Clone, Debug, Default, Serialize)]
pub struct OwnModelInput {
    pub name: String,
    pub provider: String,
    #[serde(rename = "baseUrl")]
    pub base_url: String,
    #[serde(rename = "upstreamModel")]
    pub upstream_model: String,
    pub spec: OwnModelSpec,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

impl OwnModelInput {
    /// 以现有自定义模型为底，只改启用状态
    pub fn toggled(model: &OwnModel, enabled: bool) -> Self {
        Self {
            name: model.name.clone(),
            provider: model.provider.clone(),
            base_url: model.base_url.clone(),
            upstream_model: model.upstream_model.clone(),
            spec: model.spec.clone(),
            enabled: Some(enabled),
        }
    }
}

/// 本机凭证的状态：`Stale` 表示保存凭证后改过供应商或 Base URL，或凭证已被上游拒绝，执行时不会使用，需要重新保存
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyState {
    Saved,
    Missing,
    Stale,
}

/// 渠道或自定义模型在本机的凭证状态：`saved` 是 `credentials::Store::list` 的结果
pub fn key_state(key: &str, provider: &str, base_url: &str, saved: &BTreeMap<String, Entry>) -> KeyState {
    match saved.get(key) {
        None => KeyState::Missing,
        Some(entry) if !entry.rejected && entry.provider == provider && entry.base_url == base_url => KeyState::Saved,
        Some(_) => KeyState::Stale,
    }
}

impl Channel {
    pub fn key_state(&self, saved: &BTreeMap<String, Entry>) -> KeyState {
        key_state(&self.key, &self.provider, &self.base_url, saved)
    }
}

impl OwnModel {
    pub fn key_state(&self, saved: &BTreeMap<String, Entry>) -> KeyState {
        key_state(&self.key, &self.provider, &self.base_url, saved)
    }
}

/// 启用了自带渠道的产品模型与启用的自定义模型的标识，模型选择器据此标出「自带渠道」
pub fn own_channel_models(channels: &[Channel], own: &[OwnModel]) -> Vec<String> {
    channels
        .iter()
        .filter(|channel| channel.enabled)
        .map(|channel| channel.model.clone())
        .chain(own.iter().filter(|model| model.enabled).map(|model| model.id.clone()))
        .collect()
}

impl Client {
    /// 当前账户的自带渠道
    pub async fn channels(&self) -> Result<Vec<Channel>, Error> {
        self.get("/api/agent/channels").await
    }

    /// 可选的供应商协议与各自能承接的产品模型
    pub async fn channel_providers(&self) -> Result<Vec<Provider>, Error> {
        self.get("/api/agent/channels/providers").await
    }

    /// 按供应商协议列出可添加渠道的产品模型（旧版接口），键为供应商标识
    pub async fn channel_models(&self) -> Result<BTreeMap<String, Vec<String>>, Error> {
        let models: Option<BTreeMap<String, Option<Vec<String>>>> = self.get("/api/agent/channels/models").await?;

        Ok(models.unwrap_or_default().into_iter().map(|(provider, models)| (provider, models.unwrap_or_default())).collect())
    }

    /// 新建渠道；API Key 由调用方另存本机，不经过云端
    pub async fn create_channel(&self, input: &ChannelInput) -> Result<Channel, Error> {
        self.post("/api/agent/channels", input).await
    }

    pub async fn update_channel(&self, key: &str, input: &ChannelInput) -> Result<Channel, Error> {
        self.patch(&format!("/api/agent/channels/{key}"), input).await
    }

    pub async fn delete_channel(&self, key: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/channels/{key}")).await
    }

    /// 当前账户的自定义模型
    pub async fn own_models(&self) -> Result<Vec<OwnModel>, Error> {
        self.get("/api/agent/own-models").await
    }

    pub async fn create_own_model(&self, input: &OwnModelInput) -> Result<OwnModel, Error> {
        self.post("/api/agent/own-models", input).await
    }

    pub async fn update_own_model(&self, key: &str, input: &OwnModelInput) -> Result<OwnModel, Error> {
        self.patch(&format!("/api/agent/own-models/{key}"), input).await
    }

    pub async fn delete_own_model(&self, key: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/own-models/{key}")).await
    }
}
