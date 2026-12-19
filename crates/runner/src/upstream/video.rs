//! 视频生成请求与结果

use std::time::{Duration, Instant};

use super::{Channel, Ctx, Error, ImageRequest, Result};

/// 单个视频文件的最大字节数
pub const MAX_VIDEO_SIZE: u64 = 512 << 20;

/// 上游未返回视频文件
pub(crate) const NO_VIDEO: &str = "上游的响应中没有视频";

/// 样片的分辨率、补全后正式视频的分辨率与样片可以补全的时长
pub const DRAFT_RESOLUTION: &str = "480p";
pub const FINAL_RESOLUTION: &str = "1080p";
pub const DRAFT_EXPIRY: Duration = Duration::from_secs(7 * 24 * 3600);

/// 一次视频生成请求，参考图为首帧或供应商支持的主体参考；`draft` 为真时按样片方式生成，分辨率为 `DRAFT_RESOLUTION`
#[derive(Clone, Debug, Default)]
pub struct VideoRequest {
    pub image: ImageRequest,
    pub duration: i32,
    pub sound: bool,
    pub draft: bool,
}

/// 需要保存到本站的视频文件，`draft_id` 是样片在上游的任务标识，不是样片时为空
#[derive(Clone, Debug, Default)]
pub struct VideoResult {
    pub data: Vec<u8>,
    pub draft_id: String,
    pub(crate) response: Vec<u8>,
}

impl Channel {
    /// 把样片补全为正式视频，提示词、参考文件与时长等由上游按样片沿用；目前只有 Atlas Cloud 提供
    pub async fn complete_draft(&self, ctx: &Ctx, draft_id: &str) -> Result<VideoResult> {
        let mut channel = self.clone().resolved();

        let Some(complete) = channel.model_spec.as_ref().map(|spec| spec.draft_complete.clone()).filter(|complete| !complete.is_empty())
        else {
            return Err(Error::msg("该通道不支持补全样片"));
        };

        if channel.provider != "atlascloud" {
            return Err(Error::msg("该通道不支持补全样片"));
        }

        channel.kind = "video".to_owned();
        channel.model = complete;

        let started = Instant::now();
        let result = channel.atlas_complete_draft(ctx, draft_id).await;

        channel.observe(ctx, &video_response_body(&result), started, result.as_ref().err());

        result
    }

    /// 创建一次任务并等待结果，查询请求不重复创建任务；上游受理任务后经 `Ctx::on_submitted` 设置的回调通知调用方
    pub async fn generate_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let mut channel = self.clone().resolved();
        channel.kind = "video".to_owned();

        let started = Instant::now();
        let result = channel.dispatch_video(ctx, request).await;

        channel.observe(ctx, &video_response_body(&result), started, result.as_ref().err());

        result
    }

    async fn dispatch_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        match self.provider.as_str() {
            "atlascloud" => self.atlas_video(ctx, request).await,
            "ark" => self.ark_video(ctx, request).await,
            "openai" => self.openai_video(ctx, request).await,
            "gemini" => self.gemini_video(ctx, request).await,
            "dashscope" => self.dashscope_video(ctx, request).await,
            "xai" => self.xai_video(ctx, request).await,
            "minimax" => self.minimax_video(ctx, request).await,
            "kling" => self.kling_video(ctx, request).await,
            "vidu" => self.vidu_video(ctx, request).await,
            "tencent-vod" => self.tencent_video(ctx, request).await,
            "runway" => self.runway_video(ctx, request).await,
            "luma" => self.luma_video(ctx, request).await,
            "replicate" => self.replicate_video(ctx, request).await,
            "fal" => self.fal_video(ctx, request).await,
            "pika" => self.pika_video(ctx, request).await,
            "comfyui" => self.comfy_video(ctx, request).await,
            other => Err(Error::Message(format!("{other} 不支持视频生成"))),
        }
    }
}

fn video_response_body(result: &Result<VideoResult>) -> Vec<u8> {
    match result {
        Ok(result) => result.response.clone(),
        Err(Error::Api(failure)) => failure.body.clone(),
        Err(_) => Vec::new(),
    }
}
