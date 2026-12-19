//! Luma：按 Agents API 生成视频，`POST /generations` 提交后轮询 `GET /generations/<任务>`

use base64::Engine as _;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use super::{
    Channel, Ctx, Result, TaskResult, VideoRequest, VideoResult,
    http::media_type,
    ratio::RATIO_AUTO,
    task::{decode_task_id, new_task},
};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Generation {
    state: Option<String>,
    output: Option<Vec<Output>>,
    failure_code: Option<String>,
    failure_reason: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Output {
    #[serde(rename = "type")]
    kind: Option<String>,
    url: Option<String>,
}

impl Channel {
    /// 提交提示词、比例、时长与分辨率，有参考图时第一张以 base64 作为首帧
    pub(crate) async fn luma_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut video = Map::new();

        video.insert("resolution".to_owned(), Value::String(image.resolution.to_lowercase()));

        if request.duration > 0 {
            video.insert("duration".to_owned(), Value::String(format!("{}s", request.duration)));
        }

        if let Some(first) = image.references.first() {
            let (content_type, _) = media_type(first);

            video.insert(
                "start_frame".to_owned(),
                json!({"data": base64::engine::general_purpose::STANDARD.encode(first), "media_type": content_type}),
            );
        }

        let mut payload = json!({"model": self.model, "type": "video", "prompt": image.prompt, "video": video});

        if !image.ratio.is_empty() && image.ratio != RATIO_AUTO {
            payload["aspect_ratio"] = Value::String(image.ratio.clone());
        }

        let body = self.json_post("/generations", &payload).await?;
        let id = decode_task_id(&body, "id")?;
        let task = new_task(&id, "/generations/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

/// 解析生成的状态：`completed` 时 `output` 中类型为 `video` 的一项为视频地址，`failed` 时带 `failure_code` 与 `failure_reason`
pub(crate) fn decode_luma_task(body: &[u8]) -> Result<TaskResult> {
    let generation: Generation = serde_json::from_slice(body)?;
    let address = generation
        .output
        .unwrap_or_default()
        .into_iter()
        .find(|output| output.kind.as_deref() == Some("video") && output.url.as_deref().is_some_and(|url| !url.is_empty()))
        .and_then(|output| output.url)
        .unwrap_or_default();

    Ok(TaskResult {
        status: generation.state.unwrap_or_default(),
        address,
        code: generation.failure_code.unwrap_or_default(),
        reason: generation.failure_reason.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{
        ImageRequest,
        testing::{Reply, fast_waits, serve},
    };

    #[test]
    fn decodes_task_states() {
        let task =
            decode_luma_task(br#"{"state":"completed","output":[{"type":"image","url":"i"},{"type":"video","url":"https://x/v.mp4"}]}"#)
                .unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str()), ("completed", "https://x/v.mp4"));

        let task = decode_luma_task(br#"{"state":"failed","failure_code":"moderation","failure_reason":"no","output":null}"#).unwrap();
        assert_eq!(
            (task.status.as_str(), task.code.as_str(), task.reason.as_str(), task.address.as_str()),
            ("failed", "moderation", "no", "")
        );
    }

    #[tokio::test]
    async fn video_request_and_flow() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"MP4".to_vec())).await;
        let address = format!("{}/v.mp4", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"id": "g1"})),
            _ => Reply::json(200, json!({"state": "completed", "output": [{"type": "video", "url": address}]})),
        })
        .await;
        let channel = Channel {
            provider: "luma".into(),
            base_url: mock.base.clone(),
            api_key: "k".into(),
            model: "ray-3".into(),
            ..Default::default()
        };

        let image = ImageRequest {
            prompt: "p".into(),
            ratio: "16:9".into(),
            resolution: "720P".into(),
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
            ..Default::default()
        };
        let result = channel.luma_video(&Ctx::default(), &VideoRequest { image, duration: 5, ..Default::default() }).await.unwrap();

        assert_eq!(result.data, b"MP4");

        let sent = mock.requests();
        assert_eq!(
            sent[0].json(),
            json!({
                "model": "ray-3",
                "type": "video",
                "prompt": "p",
                "video": {"resolution": "720p", "duration": "5s", "start_frame": {"data": "iVBORw0KGgo=", "media_type": "image/png"}},
                "aspect_ratio": "16:9",
            })
        );
        assert_eq!(sent[1].path, "/generations/g1");

        let image = ImageRequest { prompt: "p".into(), ratio: "auto".into(), resolution: "540p".into(), ..Default::default() };
        channel.luma_video(&Ctx::default(), &VideoRequest { image, ..Default::default() }).await.unwrap();

        let second = mock.requests().into_iter().filter(|item| item.method == "POST").nth(1).unwrap();
        assert_eq!(second.json(), json!({"model": "ray-3", "type": "video", "prompt": "p", "video": {"resolution": "540p"}}));
    }
}
