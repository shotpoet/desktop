//! xAI：图片按 OpenAI 格式生成与编辑，视频先提交任务再按任务标识查询

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Channel, Ctx, ImageRequest, ImageResult, Result, TaskResult, VideoRequest, VideoResult,
    http::data_url,
    image::decode_image,
    task::{decode_task_id, new_task},
};

impl Channel {
    pub(crate) async fn xai_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut payload = json!({
            "model": self.model,
            "prompt": request.prompt,
            "n": 1,
            "aspect_ratio": request.ratio,
            "resolution": request.resolution.to_lowercase(),
            "response_format": "b64_json",
        });
        let mut path = "/images/generations";

        if !request.references.is_empty() {
            path = "/images/edits";

            let mut images: Vec<Value> =
                request.references.iter().map(|reference| json!({"url": data_url(reference), "type": "image_url"})).collect();

            if images.len() == 1 {
                payload["image"] = images.remove(0);
            } else {
                payload["images"] = Value::Array(images);
            }
        }

        let body = self.json_post(path, &payload).await?;

        decode_image(&body).await
    }

    pub(crate) async fn xai_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut payload = json!({
            "model": self.model,
            "prompt": image.prompt,
            "duration": request.duration,
            "aspect_ratio": image.ratio,
            "resolution": image.resolution,
        });

        if let Some(reference) = image.references.first() {
            payload["image"] = json!({"url": data_url(reference)});
        }

        let body = self.json_post("/videos/generations", &payload).await?;
        let id = decode_task_id(&body, "request_id")?;
        let task = new_task(&id, "/videos/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

/// 解析 xAI 的视频任务查询响应
pub(crate) fn decode_xai_task(body: &[u8]) -> Result<TaskResult> {
    #[derive(Deserialize)]
    struct Response {
        status: Option<String>,
        video: Option<Video>,
        error: Option<Failure>,
    }

    #[derive(Deserialize)]
    struct Video {
        url: Option<String>,
    }

    #[derive(Deserialize)]
    struct Failure {
        code: Option<String>,
        message: Option<String>,
    }

    let response: Response = serde_json::from_slice(body)?;
    let error = response.error;

    Ok(TaskResult {
        status: response.status.unwrap_or_default(),
        address: response.video.and_then(|video| video.url).unwrap_or_default(),
        code: error.as_ref().and_then(|error| error.code.clone()).unwrap_or_default(),
        reason: error.and_then(|error| error.message).unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str, kind: &str) -> Channel {
        Channel {
            provider: "xai".into(),
            kind: kind.into(),
            base_url: base.into(),
            api_key: "key".into(),
            model: "grok".into(),
            ..Default::default()
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

    #[tokio::test]
    async fn image_request_without_references() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let request = ImageRequest { prompt: "p".into(), ratio: "1:1".into(), resolution: "2K".into(), ..Default::default() };

        let result = channel(&mock.base, "image").xai_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!(result.data, b"hello");
        assert_eq!(recorded.path, "/images/generations");
        assert_eq!(
            recorded.json(),
            json!({"model": "grok", "prompt": "p", "n": 1, "aspect_ratio": "1:1", "resolution": "2k", "response_format": "b64_json"})
        );
    }

    #[tokio::test]
    async fn image_edit_uses_image_for_one_reference_and_images_for_several() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let mut request = ImageRequest { prompt: "p".into(), references: vec![PNG.to_vec()], ..Default::default() };
        let channel = channel(&mock.base, "image");

        channel.xai_image(&Ctx::default(), &request).await.unwrap();
        request.references.push(PNG.to_vec());
        channel.xai_image(&Ctx::default(), &request).await.unwrap();

        let recorded = mock.requests();
        let item = json!({"url": "data:image/png;base64,iVBORw0KGgo=", "type": "image_url"});

        assert_eq!(recorded[0].path, "/images/edits");
        assert_eq!(recorded[0].json()["image"], item);
        assert!(recorded[0].json().get("images").is_none());
        assert_eq!(recorded[1].json()["images"], json!([item, item]));
        assert!(recorded[1].json().get("image").is_none());
    }

    #[tokio::test]
    async fn video_is_submitted_polled_and_downloaded() {
        fast_waits();

        let mock = serve(|request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/videos/generations") => Reply::json(200, json!({"request_id": "r/1"})),
            ("GET", "/videos/r%2F1") => Reply::json(200, json!({"status": "done", "video": {"url": "/file"}})),
            ("GET", "/file") => Reply::bytes(200, b"video".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let request = VideoRequest {
            image: ImageRequest {
                prompt: "p".into(),
                ratio: "16:9".into(),
                resolution: "720p".into(),
                references: vec![PNG.to_vec()],
                ..Default::default()
            },
            duration: 5,
            ..Default::default()
        };

        let result = channel(&mock.base, "video").xai_video(&Ctx::default(), &request).await.unwrap();
        let recorded = mock.requests();

        assert_eq!(result.data, b"video");
        assert_eq!(
            recorded[0].json(),
            json!({"model": "grok", "prompt": "p", "duration": 5, "aspect_ratio": "16:9", "resolution": "720p", "image": {"url": "data:image/png;base64,iVBORw0KGgo="}})
        );
    }

    #[test]
    fn decodes_task_states() {
        let task = decode_xai_task(br#"{"status":"done","video":{"url":"https://x/v.mp4"}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str()), ("done", "https://x/v.mp4"));

        let task = decode_xai_task(br#"{"status":"failed","error":{"code":"content_filter","message":"blocked"}}"#).unwrap();
        assert_eq!((task.code.as_str(), task.reason.as_str()), ("content_filter", "blocked"));

        let task = decode_xai_task(br#"{"status":"pending","video":null,"error":null}"#).unwrap();
        assert_eq!(task.address, "");
        assert!(decode_xai_task(b"nope").is_err());
    }
}
