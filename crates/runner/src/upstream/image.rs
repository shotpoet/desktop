//! 图片生成请求与结果，以及 OpenAI 格式图片响应的解析

use std::time::Instant;

use base64::Engine as _;
use serde::Deserialize;

use super::{Channel, Ctx, Error, Result, http::download};

pub(crate) const MAX_IMAGE_RESPONSE: u64 = 128 << 20;

/// 上游的响应中没有图片
pub(crate) const NO_IMAGE: &str = "上游的响应中没有图片";

/// 包含生成尺寸与参考文件，`reference_count`、`has_end_frame`、`video_count` 与 `audio_count` 供扣款前校验
/// `references` 是参考图，视频的首帧排在最前；`end_frame` 是视频的尾帧，`videos` 是参考视频，`audios` 是参考音频，只用于声明支持的视频路由
/// `draft_id` 不为空时为补全这个样片，其余参数由上游按样片沿用，不再发给上游
/// `enhanced` 表示提示词已由本站优化过，上游自带的提示词深度优化随之关闭；`transparent` 表示图片要求透明背景
#[derive(Clone, Debug, Default)]
pub struct ImageRequest {
    pub draft_id: String,
    pub prompt: String,
    pub enhanced: bool,
    pub transparent: bool,
    pub width: i32,
    pub height: i32,
    pub ratio: String,
    pub resolution: String,
    pub quality: String,
    pub reference_count: usize,
    pub references: Vec<Vec<u8>>,
    pub has_end_frame: bool,
    pub end_frame: Vec<u8>,
    pub video_count: usize,
    pub videos: Vec<Vec<u8>>,
    pub audio_count: usize,
    pub audios: Vec<Vec<u8>>,
}

impl ImageRequest {
    /// 以像素表示的请求尺寸，宽或高不是正数时为空
    pub fn size(&self) -> String {
        if self.width <= 0 || self.height <= 0 {
            return String::new();
        }

        format!("{}x{}", self.width, self.height)
    }
}

/// 一张图片及上游实际使用的提示词；视频结果也以此交给生成服务保存，`draft_id` 是样片在上游的任务标识
#[derive(Clone, Debug, Default)]
pub struct ImageResult {
    pub data: Vec<u8>,
    pub revised_prompt: String,
    pub draft_id: String,
    /// 上游的响应正文，用于读出用量
    pub(crate) response: Vec<u8>,
}

#[derive(Deserialize)]
struct ImageResponse {
    #[serde(default)]
    data: Vec<ImageItem>,
}

#[derive(Deserialize)]
struct ImageItem {
    #[serde(default)]
    b64_json: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    revised_prompt: String,
}

impl Channel {
    /// 按供应商的官方协议生成一张图片
    pub async fn generate_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut channel = self.clone().resolved();
        channel.kind = "image".to_owned();

        let started = Instant::now();
        let result = channel.dispatch_image(ctx, request).await;

        channel.observe(ctx, &response_body(&result), started, result.as_ref().err());

        result
    }

    async fn dispatch_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        match self.provider.as_str() {
            "atlascloud" => self.atlas_image(ctx, request).await,
            "gemini" => self.gemini_image(ctx, request).await,
            "ark" => self.ark_image(ctx, request).await,
            "dashscope" => self.dashscope_image(ctx, request).await,
            "xai" => self.xai_image(ctx, request).await,
            "recraft" => self.recraft_image(ctx, request).await,
            "openai" => self.openai_image(ctx, request).await,
            "minimax" => self.minimax_image(ctx, request).await,
            "kling" => self.kling_image(ctx, request).await,
            "vidu" => self.vidu_image(ctx, request).await,
            "tencent-vod" => self.tencent_image(ctx, request).await,
            other => Err(Error::Message(format!("{other} 不支持图片生成"))),
        }
    }
}

/// 成功结果的响应正文，或失败时错误响应的正文
pub(crate) fn response_body(result: &Result<ImageResult>) -> Vec<u8> {
    match result {
        Ok(result) => result.response.clone(),
        Err(Error::Api(failure)) => failure.body.clone(),
        Err(_) => Vec::new(),
    }
}

/// 读取 OpenAI 格式的图片结果，下载临时地址时不带通道密钥
pub(crate) async fn decode_image(body: &[u8]) -> Result<ImageResult> {
    let mut result = ImageResult { response: body.to_vec(), ..Default::default() };
    let response: ImageResponse = serde_json::from_slice(body)?;

    let Some(item) = response.data.first() else { return Err(Error::msg(NO_IMAGE)) };

    result.revised_prompt = item.revised_prompt.trim().to_owned();
    result.data = image_data(&item.b64_json, &item.url).await?;

    Ok(result)
}

pub(crate) async fn image_data(encoded: &str, address: &str) -> Result<Vec<u8>> {
    if !encoded.is_empty() {
        let encoded = match encoded.strip_prefix("data:") {
            Some(rest) => rest.split_once(',').map(|(_, data)| data).unwrap_or(""),
            None => encoded,
        };

        return Ok(base64::engine::general_purpose::STANDARD.decode(encoded)?);
    }

    if !address.is_empty() {
        return download(address, MAX_IMAGE_RESPONSE).await;
    }

    Err(Error::msg(NO_IMAGE))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn decodes_base64_and_data_url_results() {
        let result = decode_image(br#"{"data":[{"b64_json":"aGVsbG8=","revised_prompt":" p "}]}"#).await.unwrap();

        assert_eq!(result.data, b"hello");
        assert_eq!(result.revised_prompt, "p");

        let result = decode_image(br#"{"data":[{"b64_json":"data:image/png;base64,aGVsbG8="}]}"#).await.unwrap();
        assert_eq!(result.data, b"hello");
    }

    #[tokio::test]
    async fn rejects_empty_results() {
        assert_eq!(decode_image(br#"{"data":[]}"#).await.unwrap_err().to_string(), NO_IMAGE);
        assert_eq!(decode_image(br#"{"data":[{}]}"#).await.unwrap_err().to_string(), NO_IMAGE);
    }

    #[test]
    fn size_needs_both_edges() {
        let mut request = ImageRequest { width: 1024, ..Default::default() };
        assert_eq!(request.size(), "");
        request.height = 768;
        assert_eq!(request.size(), "1024x768");
    }
}
