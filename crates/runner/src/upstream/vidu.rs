//! Vidu：参考生图与文生、图生视频，受理后按 `/tasks/<任务>/creations` 查询结果

use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Channel, Ctx, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult,
    http::data_url,
    task::{decode_task_id, new_task},
};

#[derive(Deserialize, Default)]
#[serde(default)]
struct TaskResponse {
    state: Option<String>,
    err_code: Option<String>,
    message: Option<String>,
    creations: Option<Vec<Creation>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Creation {
    url: Option<String>,
}

impl Channel {
    pub(crate) async fn vidu_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let resolution = if request.resolution == "1K" { "1080p" } else { request.resolution.as_str() };
        let images: Vec<String> = request.references.iter().map(|reference| data_url(reference)).collect();

        let body = self
            .json_post("/reference2image", &json!({"model": self.model, "prompt": request.prompt, "images": images, "aspect_ratio": request.ratio, "resolution": resolution}))
            .await?;
        let task = vidu_task(&body)?;

        self.collect(ctx, &self.submitted(ctx, task)).await
    }

    pub(crate) async fn vidu_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut path = "/text2video";
        let mut payload = json!({"model": self.model, "prompt": image.prompt, "duration": request.duration, "resolution": image.resolution, "aspect_ratio": image.ratio, "audio": request.sound});

        if let Some(first) = image.references.first() {
            path = "/img2video";
            payload["images"] = Value::Array(vec![Value::String(data_url(first))]);
            payload.as_object_mut().map(|map| map.remove("aspect_ratio"));
        }

        let body = self.json_post(path, &payload).await?;
        let task = vidu_task(&body)?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

/// 读出受理响应中的任务标识，结果在任务的 `creations` 中查询
fn vidu_task(body: &[u8]) -> Result<Task> {
    let id = decode_task_id(body, "task_id")?;

    new_task(&id, "/tasks/%s/creations")
}

pub(crate) fn decode_vidu_task(body: &[u8]) -> Result<TaskResult> {
    let response: TaskResponse = serde_json::from_slice(body)?;
    let address =
        response.creations.and_then(|creations| creations.into_iter().next()).and_then(|creation| creation.url).unwrap_or_default();

    Ok(TaskResult {
        status: response.state.unwrap_or_default(),
        address,
        code: response.err_code.unwrap_or_default(),
        reason: response.message.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str) -> Channel {
        Channel { provider: "vidu".into(), base_url: base.into(), api_key: "k".into(), model: "viduq2".into(), ..Default::default() }
    }

    #[test]
    fn decodes_task_states() {
        let task = decode_vidu_task(br#"{"state":"success","creations":[{"url":"https://x/a.mp4"}]}"#).unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str()), ("success", "https://x/a.mp4"));

        let task = decode_vidu_task(br#"{"state":"failed","err_code":"CreditInsufficient","message":"m"}"#).unwrap();
        assert_eq!(
            (task.status.as_str(), task.code.as_str(), task.reason.as_str(), task.address.as_str()),
            ("failed", "CreditInsufficient", "m", "")
        );
    }

    #[tokio::test]
    async fn video_text_and_image_requests() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"MP4".to_vec())).await;
        let address = format!("{}/a.mp4", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"task_id": "t1"})),
            _ => Reply::json(200, json!({"state": "success", "creations": [{"url": address}]})),
        })
        .await;

        let mut image = ImageRequest { prompt: "p".into(), ratio: "16:9".into(), resolution: "720p".into(), ..Default::default() };
        let request = VideoRequest { image: image.clone(), duration: 5, sound: true, ..Default::default() };

        assert_eq!(channel(&mock.base).vidu_video(&Ctx::default(), &request).await.unwrap().data, b"MP4");

        image.references = vec![b"\x89PNG\r\n\x1a\n".to_vec()];
        channel(&mock.base).vidu_video(&Ctx::default(), &VideoRequest { image, duration: 5, ..Default::default() }).await.unwrap();

        let sent = mock.requests();
        assert_eq!(sent[0].path, "/text2video");
        assert_eq!(sent[0].headers["authorization"], "Token k");
        assert_eq!(
            sent[0].json(),
            json!({"model": "viduq2", "prompt": "p", "duration": 5, "resolution": "720p", "aspect_ratio": "16:9", "audio": true})
        );
        assert_eq!(sent[1].path, "/tasks/t1/creations");

        let image_request = sent.iter().find(|item| item.path == "/img2video").unwrap();
        assert_eq!(
            image_request.json(),
            json!({"model": "viduq2", "prompt": "p", "duration": 5, "resolution": "720p", "audio": false, "images": ["data:image/png;base64,iVBORw0KGgo="]})
        );
    }

    #[tokio::test]
    async fn image_maps_one_k_to_1080p() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"PNG".to_vec())).await;
        let address = format!("{}/a.png", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"task_id": "t2"})),
            _ => Reply::json(200, json!({"state": "success", "creations": [{"url": address}]})),
        })
        .await;

        let request = ImageRequest {
            prompt: "p".into(),
            ratio: "1:1".into(),
            resolution: "1K".into(),
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
            ..Default::default()
        };

        assert_eq!(channel(&mock.base).vidu_image(&Ctx::default(), &request).await.unwrap().data, b"PNG");
        assert_eq!(
            mock.requests()[0].json(),
            json!({"model": "viduq2", "prompt": "p", "images": ["data:image/png;base64,iVBORw0KGgo="], "aspect_ratio": "1:1", "resolution": "1080p"})
        );
    }

    #[tokio::test]
    async fn missing_task_id_is_rejected() {
        let mock = serve(|_| Reply::json(200, json!({"task_id": ""}))).await;
        let error = channel(&mock.base).vidu_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "上游未返回任务 ID");
    }
}
