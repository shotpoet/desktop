//! 供应商清单、通道的协议与默认地址、公开支持的生成参数及其校验

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{Channel, Error, ImageRequest, Result, atlascloud::atlas_base_url};

/// 管理端可配置的生成服务，`base_url` 可由管理员按地域覆盖
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Provider {
    pub id: &'static str,
    pub name: &'static str,
    #[serde(rename = "baseUrl")]
    pub base_url: &'static str,
    pub documentation: &'static str,
    pub sdk: &'static str,
    pub credential: &'static str,
    pub dialogue: bool,
    pub balance: bool,
}

const fn provider(
    id: &'static str,
    name: &'static str,
    base_url: &'static str,
    documentation: &'static str,
    sdk: &'static str,
    credential: &'static str,
    dialogue: bool,
    balance: bool,
) -> Provider {
    Provider { id, name, base_url, documentation, sdk, credential, dialogue, balance }
}

/// 生成服务及其官方接入文档
pub const PROVIDERS: &[Provider] = &[
    provider(
        "openai",
        "OpenAI / OpenAI 兼容",
        "https://api.openai.com/v1",
        "https://developers.openai.com/api/docs/guides/image-generation",
        "github.com/openai/openai-go/v3",
        "API Key",
        true,
        false,
    ),
    provider("atlascloud", "Atlas Cloud", "https://api.atlascloud.ai", "https://www.atlascloud.ai/docs/zh", "", "API Key", true, true),
    provider(
        "gemini",
        "Google Gemini / Veo",
        "https://generativelanguage.googleapis.com",
        "https://ai.google.dev/gemini-api/docs/image-generation",
        "google.golang.org/genai",
        "API Key",
        false,
        false,
    ),
    provider(
        "ark",
        "火山方舟 / BytePlus",
        "https://ark.cn-beijing.volces.com/api/v3",
        "https://github.com/volcengine/ark-runtime-go",
        "github.com/volcengine/ark-runtime-go",
        "API Key",
        false,
        false,
    ),
    provider(
        "dashscope",
        "阿里云百炼（万相 / 千问）",
        "https://dashscope.aliyuncs.com/api/v1",
        "https://help.aliyun.com/zh/model-studio/text-to-video-api-reference",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "xai",
        "xAI Grok Imagine",
        "https://api.x.ai/v1",
        "https://docs.x.ai/developers/model-capabilities/video/generation",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "recraft",
        "Recraft",
        "https://external.api.recraft.ai/v1",
        "https://www.recraft.ai/docs/api-reference/endpoints",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "minimax",
        "MiniMax / Hailuo",
        "https://api.minimax.io/v1",
        "https://platform.minimax.cn/docs/api-reference/video-generation-v2-create",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "kling",
        "可灵 Kling",
        "https://api-singapore.klingai.com/v1",
        "https://kling.ai/document-api/api/get-started/authentication",
        "",
        "API Key 或 AccessKey:SecretKey",
        false,
        false,
    ),
    provider(
        "vidu",
        "Vidu",
        "https://api.vidu.com/ent/v2",
        "https://platform.vidu.com/docs/api-reference/image-generation",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "tencent-vod",
        "腾讯云点播（混元）",
        "https://vod.tencentcloudapi.com",
        "https://cloud.tencent.com/document/api/266/126240",
        "github.com/tencentcloud/tencentcloud-sdk-go/tencentcloud/vod",
        "SecretId:SecretKey:SubAppId",
        false,
        false,
    ),
    // 以下只有客户端有适配，供自定义模型使用
    provider("runway", "Runway", "https://api.dev.runwayml.com/v1", "https://docs.dev.runwayml.com/api/", "", "API Key", false, false),
    provider(
        "luma",
        "Luma AI",
        "https://agents.lumalabs.ai/v1",
        "https://docs.agents.lumalabs.ai/guides/video-generation",
        "",
        "API Key",
        false,
        false,
    ),
    provider(
        "replicate",
        "Replicate",
        "https://api.replicate.com/v1",
        "https://replicate.com/docs/reference/http",
        "",
        "API Token",
        false,
        false,
    ),
    provider(
        "fal",
        "fal.ai",
        "https://queue.fal.run",
        "https://fal.ai/docs/documentation/model-apis/inference/queue",
        "",
        "API Key",
        false,
        false,
    ),
    provider("pika", "Pika", "https://api.dev.pika.art", "https://dev.pika.art/", "", "API Key", false, false),
    provider(
        "comfyui",
        "ComfyUI",
        "",
        "https://docs.comfy.org/development/comfyui-server/comms_routes",
        "",
        "API Key（可留空）",
        false,
        false,
    ),
];

/// 视频时长的秒数上限，与云端一致
pub const MAX_DURATION: i32 = 45;

/// 通道公开支持的生成参数
/// 首帧与普通参考图一样计入参考图数量；`end_frame` 表示接受尾帧，`end_frame_required` 表示尾帧必填，尾帧不计入参考图数量；`min_videos` 与 `max_videos` 是参考视频的数量范围
/// `draft` 表示视频可以先按样片分辨率生成样片，再在有效期内补全为正式视频；`transparent` 表示图片可以输出透明背景
/// `video_seconds` 表示上游按参考视频的时长计费，参考视频的秒数按输出的每秒单价计入积分
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Capabilities {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub transparent: bool,
    #[serde(default, rename = "endFrame", skip_serializing_if = "std::ops::Not::not")]
    pub end_frame: bool,
    #[serde(default, rename = "endFrameRequired", skip_serializing_if = "std::ops::Not::not")]
    pub end_frame_required: bool,
    #[serde(default, rename = "minVideos", skip_serializing_if = "is_zero")]
    pub min_videos: i32,
    #[serde(default, rename = "maxVideos", skip_serializing_if = "is_zero")]
    pub max_videos: i32,
    #[serde(default, rename = "videoSeconds", skip_serializing_if = "std::ops::Not::not")]
    pub video_seconds: bool,
    #[serde(default, rename = "minReferences", skip_serializing_if = "is_zero")]
    pub min_references: i32,
    #[serde(default, rename = "ratiosByResolution", skip_serializing_if = "BTreeMap::is_empty")]
    pub ratios_by_resolution: BTreeMap<String, Vec<String>>,
    #[serde(default, deserialize_with = "null_default")]
    pub ratios: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub resolutions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub durations: Vec<i32>,
    #[serde(default, rename = "durationByResolution", skip_serializing_if = "BTreeMap::is_empty")]
    pub duration_by_resolution: BTreeMap<String, Vec<i32>>,
    #[serde(default, rename = "maxReferences")]
    pub max_references: i32,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sound: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qualities: Vec<String>,
}

fn is_zero(value: &i32) -> bool {
    *value == 0
}

/// Go 把空切片序列化为 `null`，读入时按空处理
fn null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

impl Channel {
    /// 确定接口协议与默认地址，已有自定义兼容通道按 OpenAI 协议调用
    pub fn resolved(mut self) -> Channel {
        self.provider = self.provider.trim().to_lowercase();

        self.provider = match self.provider.as_str() {
            "atlas" | "atlas cloud" | "atlas-cloud" => "atlascloud".to_owned(),
            "google" | "google gemini" => "gemini".to_owned(),
            "volcengine" | "byteplus" | "火山方舟" => "ark".to_owned(),
            "aliyun" | "alibaba" | "wan" | "阿里云" => "dashscope".to_owned(),
            "grok" | "x.ai" => "xai".to_owned(),
            "tencent" | "hunyuan" | "混元" => "tencent-vod".to_owned(),
            other => other.to_owned(),
        };

        if !PROVIDERS.iter().any(|item| item.id == self.provider) {
            self.provider = "openai".to_owned();
        }

        self.base_url = self.base_url.trim().trim_end_matches('/').to_owned();

        if self.base_url.is_empty()
            && let Some(item) = PROVIDERS.iter().find(|item| item.id == self.provider)
        {
            self.base_url = item.base_url.to_owned();
        }

        if self.provider == "atlascloud" {
            self.base_url = atlas_base_url(&self.base_url);
        }

        self
    }

    /// 在创建任务与扣积分之前检查通道凭证与专属请求要求
    pub fn validate(&self, kind: &str, request: &ImageRequest) -> Result<()> {
        let channel = self.clone().resolved();

        if channel.api_key.is_empty() {
            return Err(Error::msg("this model is missing API credentials"));
        }

        if channel.provider == "atlascloud" {
            match &channel.model_spec {
                Some(spec) if spec.model == channel.model && spec.kind == kind => spec.capabilities.validate_media(request)?,
                _ => return Err(Error::msg("this model is missing its upstream specification")),
            }
        }

        Ok(())
    }
}

/// 判断管理端选用的协议是否有官方默认地址
pub fn known_provider(id: &str) -> bool {
    PROVIDERS.iter().any(|item| item.id == id)
}

/// 判断供应商是否提供本站支持的对话协议
pub fn supports_dialogue(id: &str) -> bool {
    PROVIDERS.iter().any(|item| item.id == id && item.dialogue)
}

impl Capabilities {
    /// 检查模型当前开放的生成参数
    pub fn validate(&self, kind: &str, request: &ImageRequest, duration: i32, sound: bool) -> Result<()> {
        let by_resolution = self.ratios_by_resolution.get(&request.resolution).filter(|ratios| !ratios.is_empty());
        let durations = self.duration_by_resolution.get(&request.resolution).filter(|durations| !durations.is_empty());

        if !self.resolutions.contains(&request.resolution) {
            return Err(Error::Message(format!("this model does not support {}", request.resolution)));
        }

        if let Some(ratios) = by_resolution
            && !ratios.contains(&request.ratio)
        {
            return Err(Error::Message(format!("the selected resolution does not support the {} ratio", request.ratio)));
        }

        if !self.ratios.contains(&request.ratio) {
            return Err(Error::Message(format!("this model does not support the {} ratio", request.ratio)));
        }

        if request.reference_count as i64 > self.max_references as i64 {
            return Err(Error::Message(format!("this model accepts up to {} reference images", self.max_references)));
        }

        if request.video_count as i64 > self.max_videos as i64 {
            return Err(Error::Message(format!("this model accepts up to {} reference videos", self.max_videos)));
        }

        if kind == "video" {
            if !self.durations.contains(&duration) {
                return Err(Error::Message(format!("this model does not support a {duration}-second video")));
            }

            if self.sound == "on" && !sound {
                return Err(Error::msg("this model generates videos with sound"));
            }

            if self.sound == "off" && sound {
                return Err(Error::msg("this model generates silent videos"));
            }

            if let Some(durations) = durations
                && !durations.contains(&duration)
            {
                return Err(Error::Message(format!("the selected resolution does not support a {duration}-second video")));
            }
        }

        self.validate_media(request)
    }

    /// 检查参考图、尾帧与参考视频的必填要求
    pub(crate) fn validate_media(&self, request: &ImageRequest) -> Result<()> {
        if (request.reference_count as i64) < self.min_references as i64 {
            return Err(Error::Message(format!("this model requires at least {} reference images", self.min_references)));
        }

        if request.has_end_frame && !self.end_frame {
            return Err(Error::msg("this model does not support an end frame"));
        }

        if !request.has_end_frame && self.end_frame_required {
            return Err(Error::msg("this model requires an end frame"));
        }

        if (request.video_count as i64) < self.min_videos as i64 {
            return Err(Error::Message(format!("this model requires at least {} reference videos", self.min_videos)));
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_aliases_and_default_addresses() {
        let resolve = |provider: &str, base_url: &str| {
            let channel = Channel { provider: provider.to_owned(), base_url: base_url.to_owned(), ..Default::default() }.resolved();
            (channel.provider, channel.base_url)
        };

        assert_eq!(resolve(" Atlas-Cloud ", ""), ("atlascloud".to_owned(), "https://api.atlascloud.ai".to_owned()));
        assert_eq!(resolve("atlascloud", "https://x.example/api/v1/"), ("atlascloud".to_owned(), "https://x.example".to_owned()));
        assert_eq!(resolve("火山方舟", ""), ("ark".to_owned(), "https://ark.cn-beijing.volces.com/api/v3".to_owned()));
        assert_eq!(resolve("whatever", " https://relay.example/v1/ "), ("openai".to_owned(), "https://relay.example/v1".to_owned()));
        assert_eq!(resolve("comfyui", ""), ("comfyui".to_owned(), String::new()));
        assert_eq!(resolve("混元", "").0, "tencent-vod");
    }

    fn capabilities() -> Capabilities {
        Capabilities {
            resolutions: vec!["720p".into(), "1080p".into()],
            ratios: vec!["16:9".into(), "9:16".into()],
            ratios_by_resolution: BTreeMap::from([("1080p".to_owned(), vec!["16:9".to_owned()])]),
            durations: vec![5, 10],
            max_references: 2,
            sound: "optional".into(),
            ..Default::default()
        }
    }

    fn request(resolution: &str, ratio: &str) -> ImageRequest {
        ImageRequest { resolution: resolution.into(), ratio: ratio.into(), ..Default::default() }
    }

    #[test]
    fn validates_generation_parameters() {
        let capabilities = capabilities();
        let message = |result: Result<()>| result.unwrap_err().to_string();

        assert!(capabilities.validate("video", &request("720p", "9:16"), 5, true).is_ok());
        assert_eq!(message(capabilities.validate("video", &request("480p", "16:9"), 5, false)), "this model does not support 480p");
        assert_eq!(
            message(capabilities.validate("video", &request("1080p", "9:16"), 5, false)),
            "the selected resolution does not support the 9:16 ratio"
        );
        assert_eq!(message(capabilities.validate("video", &request("720p", "1:1"), 5, false)), "this model does not support the 1:1 ratio");
        assert_eq!(
            message(capabilities.validate("video", &request("720p", "16:9"), 7, false)),
            "this model does not support a 7-second video"
        );

        let mut many = request("720p", "16:9");
        many.reference_count = 3;
        assert_eq!(message(capabilities.validate("video", &many, 5, false)), "this model accepts up to 2 reference images");
    }

    #[test]
    fn validates_sound_and_media_requirements() {
        let mut capabilities = capabilities();
        capabilities.sound = "on".into();
        assert_eq!(
            capabilities.validate("video", &request("720p", "16:9"), 5, false).unwrap_err().to_string(),
            "this model generates videos with sound"
        );

        capabilities.sound = "off".into();
        assert_eq!(
            capabilities.validate("video", &request("720p", "16:9"), 5, true).unwrap_err().to_string(),
            "this model generates silent videos"
        );

        capabilities.end_frame_required = true;
        assert_eq!(capabilities.validate_media(&request("720p", "16:9")).unwrap_err().to_string(), "this model requires an end frame");

        let mut with_frame = request("720p", "16:9");
        with_frame.has_end_frame = true;
        capabilities.end_frame = false;
        capabilities.end_frame_required = false;
        assert_eq!(capabilities.validate_media(&with_frame).unwrap_err().to_string(), "this model does not support an end frame");
    }

    #[test]
    fn capabilities_json_matches_go() {
        let parsed: Capabilities = serde_json::from_str(
            r#"{"endFrame":true,"ratios":null,"resolutions":["720p"],"maxReferences":4,"ratiosByResolution":{"720p":["16:9"]}}"#,
        )
        .unwrap();

        assert!(parsed.end_frame && parsed.ratios.is_empty());
        assert_eq!(
            serde_json::to_string(&parsed).unwrap(),
            r#"{"endFrame":true,"ratiosByResolution":{"720p":["16:9"]},"ratios":[],"resolutions":["720p"],"maxReferences":4}"#
        );
    }
}
