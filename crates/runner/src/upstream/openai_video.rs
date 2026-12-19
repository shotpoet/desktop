//! OpenAI Videos API：以表单提交任务，轮询任务状态，完成后从任务的 `content` 路径下载

use reqwest::{Method, multipart};
use serde::Deserialize;

use super::{
    Channel, Ctx, Error, Result, TaskResult, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, detect_content_type},
    ratio_value,
    task::{new_task, task_path},
};

impl Channel {
    /// 按 OpenAI Videos API 生成视频：`POST /videos` 以表单提交模型、提示词、时长与尺寸，有参考图时第一张作为 `input_reference` 首帧；
    /// 受理后轮询 `GET /videos/<任务>`，完成后从 `GET /videos/<任务>/content` 下载；实现同一套接口的自部署服务与中转同样适用
    pub(crate) async fn openai_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut form = multipart::Form::new()
            .text("model", self.model.clone())
            .text("prompt", image.prompt.clone())
            .text("size", video_size(&image.ratio, &image.resolution));

        if request.duration > 0 {
            form = form.text("seconds", request.duration.to_string());
        }

        if let Some(reference) = image.references.first() {
            let part = multipart::Part::bytes(reference.clone())
                .file_name("reference")
                .mime_str(detect_content_type(reference))
                .map_err(|error| Error::msg(error.to_string()))?;

            form = form.part("input_reference", part);
        }

        let body = self.send(client().request(Method::POST, self.endpoint("/videos")).multipart(form), MAX_MODELS_RESPONSE).await?;

        #[derive(Deserialize)]
        struct Created {
            id: Option<String>,
        }

        let created = serde_json::from_slice::<Created>(&body).map_err(|error| Error::Message(format!("上游没有返回视频任务：{error}")))?;

        let Some(id) = created.id.filter(|id| !id.is_empty()) else {
            return Err(Error::msg("上游没有返回视频任务：%!w(<nil>)"));
        };

        let task = new_task(&id, "/videos/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

/// 解析视频任务的状态：`completed` 时结果在任务的 `content` 路径，`failed` 时带上游的错误
pub(crate) fn decode_openai_video(body: &[u8]) -> Result<TaskResult> {
    #[derive(Deserialize)]
    struct Response {
        id: Option<String>,
        status: Option<String>,
        error: Option<Failure>,
    }

    #[derive(Deserialize)]
    struct Failure {
        code: Option<String>,
        message: Option<String>,
    }

    let task: Response = serde_json::from_slice(body)?;
    let status = task.status.unwrap_or_default();
    let mut result = TaskResult { status: status.clone(), ..Default::default() };

    if let Some(error) = task.error {
        result.code = error.code.unwrap_or_default();
        result.reason = error.message.unwrap_or_default();
    }

    if status.eq_ignore_ascii_case("completed") {
        result.address = format!("/videos/{}/content", task_path(&task.id.unwrap_or_default())?);
    }

    Ok(result)
}

/// 按比例与分辨率算出视频的宽 x 高：短边取分辨率（如 `720p` 为 720），长边按比例取偶数；`auto` 与无法识别的比例按 16:9 横屏
pub(crate) fn video_size(ratio: &str, resolution: &str) -> String {
    let short: i64 = match resolution {
        "2K" => 1440,
        "4K" => 2160,
        _ => resolution.strip_suffix('p').unwrap_or(resolution).parse::<i64>().ok().filter(|value| *value > 0).unwrap_or(720),
    };

    let mut value = ratio_value(ratio);

    if value <= 0.0 {
        value = 16.0 / 9.0;
    }

    let long = ((short as f64 * value.max(1.0 / value) / 2.0).round() as i64) * 2;

    if value >= 1.0 { format!("{long}x{short}") } else { format!("{short}x{long}") }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::upstream::{
        ImageRequest,
        testing::{Reply, fast_waits, serve},
    };

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "openai".into(),
            kind: "video".into(),
            base_url: base.into(),
            api_key: "key".into(),
            model: "sora-2".into(),
            ..Default::default()
        }
    }

    #[test]
    fn video_sizes() {
        assert_eq!(video_size("16:9", "720p"), "1280x720");
        assert_eq!(video_size("9:16", "720p"), "720x1280");
        assert_eq!(video_size("auto", ""), "1280x720");
        assert_eq!(video_size("1:1", "1080p"), "1080x1080");
        assert_eq!(video_size("4:3", "2K"), "1920x1440");
        assert_eq!(video_size("21:9", "4K"), "5040x2160");
        assert_eq!(video_size("16:9", "bogus"), "1280x720");
        assert_eq!(video_size("3:4", "480p"), "480x640");
    }

    #[test]
    fn decodes_states() {
        let task = decode_openai_video(br#"{"id":"v/1","status":"Completed"}"#).unwrap();
        assert_eq!(task.address, "/videos/v%2F1/content");

        let task = decode_openai_video(br#"{"id":"v","status":"failed","error":{"code":"moderation_blocked","message":"no"}}"#).unwrap();
        assert_eq!(
            (task.status.as_str(), task.code.as_str(), task.reason.as_str(), task.address.as_str()),
            ("failed", "moderation_blocked", "no", "")
        );

        assert_eq!(decode_openai_video(br#"{"status":"completed"}"#).unwrap_err().to_string(), "上游未返回任务 ID");
        assert!(decode_openai_video(b"x").is_err());
        assert_eq!(decode_openai_video(br#"{"id":"v","status":"in_progress","error":null}"#).unwrap().address, "");
    }

    #[tokio::test]
    async fn submits_a_form_polls_and_downloads() {
        fast_waits();

        let polls = std::sync::atomic::AtomicUsize::new(0);
        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/videos") => Reply::json(200, json!({"id": "video_1", "status": "queued"})),
            ("GET", "/videos/video_1") => {
                let count = polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;

                if count < 2 {
                    Reply::json(200, json!({"id": "video_1", "status": "in_progress"}))
                } else {
                    Reply::json(200, json!({"id": "video_1", "status": "completed"}))
                }
            }
            ("GET", "/videos/video_1/content") => Reply::bytes(200, b"mp4data".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let request = VideoRequest {
            image: ImageRequest {
                prompt: "p".into(),
                ratio: "9:16".into(),
                resolution: "720p".into(),
                references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
                ..Default::default()
            },
            duration: 8,
            ..Default::default()
        };

        let result = channel(&mock.base).openai_video(&Ctx::default(), &request).await.unwrap();
        let recorded = mock.requests();
        let text = recorded[0].text();

        assert_eq!(result.data, b"mp4data");
        assert_eq!(recorded[0].path, "/videos");
        assert!(text.contains("name=\"model\"\r\n\r\nsora-2"));
        assert!(text.contains("name=\"prompt\"\r\n\r\np"));
        assert!(text.contains("name=\"size\"\r\n\r\n720x1280"));
        assert!(text.contains("name=\"seconds\"\r\n\r\n8"));
        assert!(text.contains("name=\"input_reference\"; filename=\"reference\"\r\nContent-Type: image/png"));
        assert_eq!(recorded.last().unwrap().headers["authorization"], "Bearer key");
    }

    #[tokio::test]
    async fn rejects_a_response_without_a_task() {
        let mock = serve(|_| Reply::json(200, json!({"status": "queued"}))).await;
        let request = VideoRequest::default();
        let error = channel(&mock.base).openai_video(&Ctx::default(), &request).await.unwrap_err();

        assert_eq!(error.to_string(), "上游没有返回视频任务：%!w(<nil>)");
    }
}
