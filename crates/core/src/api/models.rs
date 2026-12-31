//! 模型目录与生成开放状态：`GET /api/models`、`/api/generation-availability`、`/api/enhancement` 均不要求登录，
//! 数据形状与站点 `internal/server/models.go`、`internal/upstream/provider.go` 一致，计价规则与旧前端 `ui/src/models.ts` 一致

use std::{collections::HashMap, sync::LazyLock};

use reqwest::header;
use serde::Deserialize;

use super::{Client, Error, site::null_default};

/// 模型类型
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    #[default]
    Image,
    Video,
    #[serde(other)]
    Other,
}

/// 生成方式：`text` 没有参考图，`image` 有一张参考图，`reference` 有两张及以上参考图，`frames` 同时有首帧与尾帧，`video` 带参考视频或参考音频
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "lowercase")]
pub enum InputMode {
    Text,
    Image,
    Reference,
    Frames,
    Video,
    #[serde(other)]
    Other,
}

/// 草稿中的参考文件：参考图数量（首帧与标注原图计入）、有无尾帧、参考视频数量与参考音频数量
#[derive(Clone, Copy, Debug, Default)]
pub struct InputCounts {
    pub references: u32,
    pub end_frame: bool,
    pub videos: u32,
    pub audios: u32,
}

impl InputMode {
    /// 草稿的生成方式，尾帧、参考视频与参考音频只用于视频
    pub fn of(kind: Kind, counts: InputCounts) -> Self {
        if kind == Kind::Video && counts.videos + counts.audios > 0 {
            Self::Video
        } else if kind == Kind::Video && counts.end_frame {
            Self::Frames
        } else if counts.references > 1 {
            Self::Reference
        } else if counts.references > 0 {
            Self::Image
        } else {
            Self::Text
        }
    }

    /// 单独定价时 `input_pricing` 使用的键，文生没有单独定价
    pub fn pricing_name(self) -> Option<&'static str> {
        match self {
            Self::Image => Some("image"),
            Self::Reference => Some("reference"),
            Self::Frames => Some("frames"),
            Self::Video => Some("video"),
            Self::Text | Self::Other => None,
        }
    }
}

/// 厂商图标：`url` 为公开读取地址，`mono` 为真时按文字颜色显示
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ModelIcon {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub mono: bool,
}

/// 模型的参数规格：`sound` 为 `on`、`off` 或 `optional`，`qualities` 为在至少一个开放分辨率中定过价的质量档位
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Capabilities {
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub transparent: bool,
    #[serde(default, rename = "endFrame")]
    pub end_frame: bool,
    #[serde(default, rename = "endFrameRequired")]
    pub end_frame_required: bool,
    #[serde(default, rename = "minVideos")]
    pub min_videos: i64,
    #[serde(default, rename = "maxVideos")]
    pub max_videos: i64,
    /// 上游按参考视频的时长计费，参考视频的秒数按同一每秒单价计入积分
    #[serde(default, rename = "videoSeconds")]
    pub video_seconds: bool,
    #[serde(default, rename = "maxAudios")]
    pub max_audios: i64,
    #[serde(default, rename = "minAudioSeconds")]
    pub min_audio_seconds: i64,
    #[serde(default, rename = "maxAudioSeconds")]
    pub max_audio_seconds: i64,
    #[serde(default, rename = "minReferences")]
    pub min_references: i64,
    #[serde(default, rename = "ratiosByResolution", deserialize_with = "null_default")]
    pub ratios_by_resolution: HashMap<String, Vec<String>>,
    #[serde(default, deserialize_with = "null_default")]
    pub ratios: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub resolutions: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub durations: Vec<i64>,
    #[serde(default, rename = "durationByResolution", deserialize_with = "null_default")]
    pub duration_by_resolution: HashMap<String, Vec<i64>>,
    #[serde(default, rename = "maxReferences")]
    pub max_references: i64,
    #[serde(default)]
    pub sound: String,
    #[serde(default, deserialize_with = "null_default")]
    pub qualities: Vec<String>,
    #[serde(default, rename = "maxPrompt")]
    pub max_prompt: i64,
}

static UNSUPPORTED: LazyLock<Capabilities> = LazyLock::new(Capabilities::default);

/// 产品端可见的模型：`pricing` 的键见 `pricing_key`，图片按张计、视频按秒计，只含已开放的键
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Model {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub name: String,
    /// 厂商图标，为空时使用通用图标
    #[serde(default)]
    pub icon: Option<ModelIcon>,
    #[serde(default)]
    pub description: String,
    #[serde(default, rename = "new")]
    pub is_new: bool,
    #[serde(default, rename = "subscription")]
    pub is_subscription: bool,
    #[serde(default, rename = "freeCredits")]
    pub free_credits: bool,
    /// 勾选了这个模型的免费积分分类
    #[serde(default, rename = "freeCategories", deserialize_with = "null_default")]
    pub free_categories: Vec<String>,
    /// 限定了档位的分类可用的档位
    #[serde(default, rename = "freeTiers", deserialize_with = "null_default")]
    pub free_tiers: HashMap<String, Vec<String>>,
    #[serde(default, rename = "default")]
    pub is_default: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub pricing: HashMap<String, i64>,
    /// 各生成方式单独的积分单价，外层键为 `InputMode::pricing_name`，内层键同 `pricing`
    #[serde(default, rename = "inputPricing", deserialize_with = "null_default")]
    pub input_pricing: HashMap<String, HashMap<String, i64>>,
    #[serde(default, rename = "durationPricing", deserialize_with = "null_default")]
    pub duration_pricing: HashMap<String, HashMap<String, HashMap<String, i64>>>,
    #[serde(default, rename = "referencePricing", deserialize_with = "null_default")]
    pub reference_pricing: HashMap<String, i64>,
    #[serde(default, rename = "variablePrice")]
    pub variable_price: bool,
    /// 多图参考第 3 张参考图起每张加收的积分，不按张加收时为空
    #[serde(default, rename = "referenceCredits")]
    pub reference_credits: Option<i64>,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default, rename = "capabilitiesByInput", deserialize_with = "null_default")]
    pub capabilities_by_input: HashMap<InputMode, Capabilities>,
    /// 图片模型的图生方式照着参考图改画，不能把参考图当作风格或角色参考
    #[serde(default, rename = "imageToImage")]
    pub image_to_image: bool,
}

/// 积分单价的键：没有质量档位时为分辨率，有质量档位时为「分辨率:质量」，如 `2K:high`
pub fn pricing_key(resolution: &str, quality: &str) -> String {
    if quality.is_empty() { resolution.to_owned() } else { format!("{resolution}:{quality}") }
}

impl Model {
    /// 一种生成方式的积分单价：这种方式单独定价时取单独单价，否则取基础单价；未定价时为 `None`
    pub fn unit_price(&self, key: &str, mode: InputMode) -> Option<i64> {
        let base = *self.pricing.get(key)?;

        Some(mode.pricing_name().and_then(|name| self.input_pricing.get(name)?.get(key).copied()).unwrap_or(base))
    }

    /// 指定时长有单独的每秒价格时，优先于该生成方式的通用单价
    pub fn timed_unit_price(&self, key: &str, mode: InputMode, seconds: i64) -> Option<i64> {
        self.duration_pricing
            .get(mode.pricing_name().unwrap_or("text"))
            .and_then(|tiers| tiers.get(key))
            .and_then(|rates| rates.get(&seconds.to_string()))
            .copied()
            .or_else(|| self.unit_price(key, mode))
    }

    /// 起始积分单价：已开放档位中大于 0 的最低一档
    pub fn starting_price(&self) -> Option<i64> {
        self.pricing.values().copied().filter(|price| *price > 0).min()
    }

    /// 草稿给出参考文件时取对应生成方式的参数，没有分方式的参数时取模型整体的参数。模型不能以该方式生成时各项为空
    pub fn capabilities_of(&self, mode: Option<InputMode>) -> &Capabilities {
        let Some(mode) = mode else { return &self.capabilities };

        if self.capabilities_by_input.is_empty() {
            return &self.capabilities;
        }

        let by = &self.capabilities_by_input;
        let fallback = match mode {
            InputMode::Text => by.get(&InputMode::Image).or_else(|| by.get(&InputMode::Reference)),
            InputMode::Reference => by.get(&InputMode::Image),
            _ => None,
        };

        by.get(&mode).or(fallback).unwrap_or(&UNSUPPORTED)
    }

    /// 分辨率已定价的质量档位，按上游顺序排列；模型没有质量档位时为空
    pub fn qualities_of(&self, resolution: &str, capabilities: &Capabilities) -> Vec<String> {
        capabilities.qualities.iter().filter(|quality| self.pricing.contains_key(&pricing_key(resolution, quality))).cloned().collect()
    }

    /// 能用于模型在档位 `tier`（积分单价的键）下生成的免费积分分类
    pub fn free_categories_of(&self, tier: &str) -> Vec<&str> {
        self.free_categories
            .iter()
            .filter(|category| self.free_tiers.get(*category).is_none_or(|tiers| tiers.iter().any(|item| item == tier)))
            .map(String::as_str)
            .collect()
    }

    /// 图片的积分：张数乘单价，未定价按 0 计
    pub fn image_cost(&self, resolution: &str, quality: &str, outputs: i64, mode: InputMode) -> i64 {
        outputs * self.unit_price(&pricing_key(resolution, quality), mode).unwrap_or(0)
    }

    /// 视频的积分：条数乘时长乘单价；上游按参考视频时长计费时，参考视频的秒数 `video_seconds` 同样计入
    pub fn video_cost(&self, resolution: &str, quality: &str, duration: i64, outputs: i64, mode: InputMode, video_seconds: i64) -> i64 {
        let extra =
            if self.capabilities_by_input.get(&mode).is_some_and(|capabilities| capabilities.video_seconds) { video_seconds } else { 0 };

        outputs * (duration + extra) * self.unit_price(&pricing_key(resolution, quality), mode).unwrap_or(0)
    }
}

/// 模型目录的读取结果，站点以配置版本作为 ETag
#[derive(Clone, Debug)]
pub enum Catalog {
    /// 内容有变化（或没有带 ETag），`etag` 供下次条件读取
    Fresh { models: Vec<Model>, etag: Option<String> },
    /// 304：沿用上次读取的目录
    NotModified,
}

/// 每种类型的默认模型：指定了默认的取默认，否则取该类型的第一个，没有可用模型时为 `None`
pub fn default_model(models: &[Model], kind: Kind) -> Option<&Model> {
    let mut candidates = models.iter().filter(|model| model.kind == kind);
    let first = candidates.next()?;

    Some(std::iter::once(first).chain(candidates).find(|model| model.is_default).unwrap_or(first))
}

/// 生成的开放状态：`paused` 为暂停受理，`messages` 为各语言的维护说明
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Availability {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub paused: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub messages: HashMap<String, String>,
}

impl Client {
    /// 能用于生成的模型，按管理端配置的顺序
    pub async fn models(&self) -> Result<Vec<Model>, Error> {
        self.public_json("/api/models").await
    }

    /// 条件读取模型目录：带上次的 `etag` 时，站点配置没有变化返回 `NotModified`
    pub async fn models_if_changed(&self, etag: Option<&str>) -> Result<Catalog, Error> {
        let mut request = self.http.get(self.site.join("/api/models").expect("valid path"));

        if let Some(etag) = etag {
            request = request.header(header::IF_NONE_MATCH, etag);
        }

        let response = request.send().await?;
        let status = response.status();
        let etag = response.headers().get(header::ETAG).and_then(|value| value.to_str().ok()).map(str::to_owned);
        let reply = super::Reply { status, headers: response.headers().clone(), body: response.bytes().await?.to_vec() };

        if status == reqwest::StatusCode::NOT_MODIFIED {
            return Ok(Catalog::NotModified);
        }

        Ok(Catalog::Fresh { models: reply.into_json()?, etag })
    }

    /// 生成的开放状态
    pub async fn generation_availability(&self) -> Result<Availability, Error> {
        self.public_json("/api/generation-availability").await
    }

    /// 提示词优化是否开放
    pub async fn enhancement_available(&self) -> Result<bool, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            available: bool,
        }

        Ok(self.public_json::<Body>("/api/enhancement").await?.available)
    }

    /// 读取模型的图标：`key` 为图标地址带的存储键，返回文件内容与 `Content-Type`
    pub async fn model_icon(&self, model: &str, key: Option<&str>) -> Result<(Vec<u8>, Option<String>), Error> {
        self.public_file(&super::with_query(&format!("/api/models/{model}/icon"), &[("key", key.map(str::to_owned))])).await
    }
}
