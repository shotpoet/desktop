//! 阿里云百炼 DashScope：千问图片走同步的多模态生成接口，万相视频先提交异步任务再按 `/tasks/<任务>` 查询

use reqwest::{
    Method,
    header::{HeaderMap, HeaderValue},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Channel, Ctx, Error, ImageRequest, ImageResult, Result, TaskResult, VideoRequest, VideoResult,
    http::{data_url, download},
    image::{MAX_IMAGE_RESPONSE, NO_IMAGE},
    task::new_task,
};

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageResponse {
    code: Option<String>,
    message: Option<String>,
    output: Option<ImageOutput>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageOutput {
    choices: Option<Vec<ImageChoice>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageChoice {
    message: Option<ImageMessage>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageMessage {
    content: Option<Vec<ImageContent>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ImageContent {
    image: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SubmitResponse {
    output: Option<SubmitOutput>,
    code: Option<String>,
    message: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SubmitOutput {
    task_id: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TaskResponse {
    code: Option<String>,
    message: Option<String>,
    output: Option<TaskOutput>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct TaskOutput {
    task_status: Option<String>,
    video_url: Option<String>,
    code: Option<String>,
    message: Option<String>,
}

impl Channel {
    pub(crate) async fn dashscope_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut content: Vec<Value> = request.references.iter().map(|reference| json!({"image": data_url(reference)})).collect();

        content.push(json!({"text": request.prompt}));

        let payload = json!({
            "model": self.model,
            "input": {"messages": [{"role": "user", "content": content}]},
            "parameters": {"size": request.size().replace('x', "*"), "n": 1, "watermark": false, "prompt_extend": false},
        });

        let body = self.json_post("/services/aigc/multimodal-generation/generation", &payload).await?;
        let response: ImageResponse = serde_json::from_slice(&body)?;

        if let Some(code) = response.code.as_deref().filter(|code| !code.is_empty()) {
            return Err(self.task_error(code, response.message.as_deref().unwrap_or_default()));
        }

        let choices = response.output.and_then(|output| output.choices).unwrap_or_default();

        for choice in choices {
            for item in choice.message.and_then(|message| message.content).unwrap_or_default() {
                if let Some(address) = item.image.filter(|address| !address.is_empty()) {
                    let data = download(&address, MAX_IMAGE_RESPONSE).await?;

                    return Ok(ImageResult { data, response: body, ..Default::default() });
                }
            }
        }

        Err(Error::msg(NO_IMAGE))
    }

    pub(crate) async fn dashscope_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut input = json!({"prompt": image.prompt});

        if let Some(first) = image.references.first() {
            if self.model.contains("wan2.7") {
                input["media"] = json!([{"type": "first_frame", "url": data_url(first)}]);
            } else {
                input["img_url"] = json!(data_url(first));
            }
        }

        let mut parameters = json!({"resolution": image.resolution.to_uppercase(), "ratio": image.ratio, "duration": request.duration, "watermark": false, "prompt_extend": false});

        let name = if image.references.is_empty() {
            self.model.replacen("-i2v", "-t2v", 1)
        } else {
            parameters.as_object_mut().map(|map| map.remove("ratio"));

            self.model.replacen("-t2v", "-i2v", 1)
        };

        let payload = json!({"model": name, "input": input, "parameters": parameters});
        let mut headers = HeaderMap::new();

        headers.insert("X-Dashscope-Async", HeaderValue::from_static("enable"));

        let body =
            self.json_request(Method::POST, "/services/aigc/video-generation/video-synthesis", Some(&payload), Some(&headers)).await?;
        let response: SubmitResponse = serde_json::from_slice(&body)?;

        if let Some(code) = response.code.as_deref().filter(|code| !code.is_empty()) {
            return Err(self.task_error(code, response.message.as_deref().unwrap_or_default()));
        }

        let id = response.output.and_then(|output| output.task_id).unwrap_or_default();
        let task = new_task(&id, "/tasks/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

/// 解析任务查询响应：响应顶层带 `code` 时按失败处理
pub(crate) fn decode_dashscope_task(body: &[u8]) -> Result<TaskResult> {
    let response: TaskResponse = serde_json::from_slice(body)?;

    if let Some(code) = response.code.filter(|code| !code.is_empty()) {
        return Ok(TaskResult { status: "failed".to_owned(), code, reason: response.message.unwrap_or_default(), ..Default::default() });
    }

    let output = response.output.unwrap_or_default();

    Ok(TaskResult {
        status: output.task_status.unwrap_or_default(),
        address: output.video_url.unwrap_or_default(),
        code: output.code.unwrap_or_default(),
        reason: output.message.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str, model: &str) -> Channel {
        Channel {
            provider: "dashscope".into(),
            base_url: base.into(),
            api_key: "sk-test".into(),
            model: model.into(),
            ..Default::default()
        }
    }

    #[test]
    fn decodes_task_states() {
        let task = decode_dashscope_task(br#"{"output":{"task_status":"SUCCEEDED","video_url":"https://x/v.mp4"}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str()), ("SUCCEEDED", "https://x/v.mp4"));

        let task = decode_dashscope_task(br#"{"output":{"task_status":"FAILED","code":"DataInspectionFailed","message":"bad"}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.code.as_str(), task.reason.as_str()), ("FAILED", "DataInspectionFailed", "bad"));

        let task = decode_dashscope_task(br#"{"code":"InvalidApiKey","message":"no","output":{"task_status":"RUNNING","video_url":"u"}}"#)
            .unwrap();
        assert_eq!(
            (task.status.as_str(), task.code.as_str(), task.reason.as_str(), task.address.as_str()),
            ("failed", "InvalidApiKey", "no", "")
        );

        assert!(decode_dashscope_task(b"nope").is_err());
    }

    #[tokio::test]
    async fn image_request_and_result() {
        let image = serve(|_| Reply::bytes(200, b"PNG".to_vec())).await;
        let address = format!("{}/a.png", image.base);
        let mock2 = serve(move |_| {
            Reply::json(200, json!({"output": {"choices": [{"message": {"content": [{"text": "x"}, {"image": address}]}}]}}))
        })
        .await;

        let request = ImageRequest {
            prompt: "a cat".into(),
            width: 1024,
            height: 768,
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
            ..Default::default()
        };
        let result = channel(&mock2.base, "qwen-image").dashscope_image(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"PNG");

        let sent = mock2.requests();
        assert_eq!(sent[0].headers["authorization"], "Bearer sk-test");
        assert_eq!(
            sent[0].json(),
            json!({
                "model": "qwen-image",
                "input": {"messages": [{"role": "user", "content": [{"image": "data:image/png;base64,iVBORw0KGgo="}, {"text": "a cat"}]}]},
                "parameters": {"size": "1024*768", "n": 1, "watermark": false, "prompt_extend": false},
            })
        );
    }

    #[tokio::test]
    async fn image_failures() {
        let mock = serve(|_| Reply::json(200, json!({"code": "DataInspectionFailed", "message": "blocked"}))).await;
        let error = channel(&mock.base, "m").dashscope_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();
        assert_eq!((failure.status_code, failure.reason.as_str()), (400, "blocked"));

        let mock = serve(|_| Reply::json(200, json!({"output": {"choices": []}}))).await;
        let error = channel(&mock.base, "m").dashscope_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!(error.to_string(), NO_IMAGE);
    }

    #[tokio::test]
    async fn video_flow_switches_model_and_parameters() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"MP4".to_vec())).await;
        let address = format!("{}/v.mp4", files.base);
        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/services/aigc/video-generation/video-synthesis") => Reply::json(200, json!({"output": {"task_id": "t1"}})),
            ("GET", "/tasks/t1") => Reply::json(200, json!({"output": {"task_status": "SUCCEEDED", "video_url": address}})),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let mut image = ImageRequest { prompt: "run".into(), ratio: "16:9".into(), resolution: "720p".into(), ..Default::default() };
        let request = VideoRequest { image: image.clone(), duration: 5, ..Default::default() };
        let result = channel(&mock.base, "wan2.2-i2v-plus").dashscope_video(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"MP4");

        let sent = mock.requests();
        assert_eq!(sent[0].headers["x-dashscope-async"], "enable");
        assert_eq!(
            sent[0].json(),
            json!({
                "model": "wan2.2-t2v-plus",
                "input": {"prompt": "run"},
                "parameters": {"resolution": "720P", "ratio": "16:9", "duration": 5, "watermark": false, "prompt_extend": false},
            })
        );

        image.references = vec![b"\x89PNG\r\n\x1a\n".to_vec()];
        let request = VideoRequest { image, duration: 5, ..Default::default() };

        channel(&mock.base, "wan2.7-t2v").dashscope_video(&Ctx::default(), &request).await.unwrap();
        assert_eq!(
            mock.requests().iter().filter(|item| item.method == "POST").nth(1).unwrap().json(),
            json!({
                "model": "wan2.7-i2v",
                "input": {"prompt": "run", "media": [{"type": "first_frame", "url": "data:image/png;base64,iVBORw0KGgo="}]},
                "parameters": {"resolution": "720P", "duration": 5, "watermark": false, "prompt_extend": false},
            })
        );
    }
}
