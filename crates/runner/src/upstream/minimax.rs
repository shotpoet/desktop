//! MiniMax：图片同步返回，视频先提交任务再查询状态；H3 型号走 v2 接口

use std::fmt::Write as _;

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::{
    Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult,
    http::{data_url, download},
    image::{MAX_IMAGE_RESPONSE, NO_IMAGE, image_data},
    task::{decode_task_id, new_task, no_task_id, wait_poll},
    video::NO_VIDEO,
};

/// 把 `null` 与缺失的字段按 Go 的零值处理
fn null_default<'de, D, T>(deserializer: D) -> std::result::Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

#[derive(Default, Deserialize)]
struct MinimaxResponse {
    #[serde(default, rename = "base_resp", deserialize_with = "null_default")]
    base: Base,
    #[serde(default, deserialize_with = "null_default")]
    task_id: String,
    #[serde(default, deserialize_with = "null_default")]
    status: String,
    #[serde(default, deserialize_with = "null_default")]
    file_id: String,
    #[serde(default, deserialize_with = "null_default")]
    data: Data,
    #[serde(default, deserialize_with = "null_default")]
    file: File,
}

#[derive(Default, Deserialize)]
struct Base {
    #[serde(default, rename = "status_code", deserialize_with = "null_default")]
    code: i64,
    #[serde(default, rename = "status_msg", deserialize_with = "null_default")]
    message: String,
}

#[derive(Default, Deserialize)]
struct Data {
    #[serde(default, rename = "image_base64", deserialize_with = "null_default")]
    images: Vec<String>,
    #[serde(default, rename = "image_urls", deserialize_with = "null_default")]
    urls: Vec<String>,
}

#[derive(Default, Deserialize)]
struct File {
    #[serde(default, rename = "download_url", deserialize_with = "null_default")]
    url: String,
}

/// 把响应正文附在错误上，用于按失败的响应记录用量
fn with_body(error: Error, body: &[u8]) -> Error {
    match error {
        Error::Api(mut failure) => {
            failure.body = body.to_vec();
            Error::Api(failure)
        }
        other => other,
    }
}

/// 与 Go 的 `url.QueryEscape` 一致：空格为 `+`，`-_.~` 与字母数字之外的字符转义
fn query_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());

    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => escaped.push(byte as char),
            b' ' => escaped.push('+'),
            _ => {
                let _ = write!(escaped, "%{byte:02X}");
            }
        }
    }

    escaped
}

/// 判断型号为 H3，H3 使用 v2 接口
fn minimax_h3(model: &str) -> bool {
    model.to_lowercase().contains("h3")
}

impl Channel {
    /// 业务状态码不为 0 时按任务失败返回
    fn minimax_payload(&self, body: &[u8]) -> Result<MinimaxResponse> {
        let response: MinimaxResponse = serde_json::from_slice(body)?;

        if response.base.code != 0 {
            return Err(with_body(self.task_error(&response.base.code.to_string(), &response.base.message), body));
        }

        Ok(response)
    }

    pub(crate) async fn minimax_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut payload = json!({"model": self.model, "prompt": request.prompt, "n": 1, "response_format": "base64", "width": request.width, "height": request.height});

        if let Some(reference) = request.references.first() {
            payload["subject_reference"] = json!([{"type": "character", "image_file": data_url(reference)}]);
        }

        let body = self.json_post("/image_generation", &payload).await?;
        let response = self.minimax_payload(&body)?;
        let mut result = ImageResult { response: body, ..Default::default() };

        if let Some(image) = response.data.images.first() {
            result.data = image_data(image, "").await?;
        } else if let Some(address) = response.data.urls.first() {
            result.data = download(address, MAX_IMAGE_RESPONSE).await?;
        } else {
            return Err(Error::msg(NO_IMAGE));
        }

        Ok(result)
    }

    pub(crate) async fn minimax_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        if minimax_h3(&self.model) {
            return self.minimax_video_h3(ctx, request).await;
        }

        let image = &request.image;
        let mut payload = json!({
            "model": self.model,
            "prompt": image.prompt,
            "duration": request.duration,
            "resolution": image.resolution.to_uppercase(),
            "prompt_optimizer": false,
        });

        if let Some(reference) = image.references.first() {
            payload["first_frame_image"] = data_url(reference).into();
        }

        let body = self.json_post("/video_generation", &payload).await?;
        let response = self.minimax_payload(&body)?;

        if response.task_id.is_empty() {
            return Err(with_body(no_task_id(), &body));
        }

        let task = Task {
            id: response.task_id.clone(),
            path: format!("/query/video_generation?task_id={}", query_escape(&response.task_id)),
            ..Default::default()
        };

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }

    /// 等待视频任务结束并返回视频地址：H3 按查询路径轮询 v2 接口，其余型号查询任务状态，成功后按文件标识读取下载地址
    pub(crate) async fn minimax_await(&self, task: &Task) -> Result<(Vec<u8>, String)> {
        if minimax_h3(&self.model) {
            return self.minimax_v2().poll_task(task, decode_minimax_h3).await;
        }

        loop {
            let body = self.json_get(&task.path).await?;
            let response = self.minimax_payload(&body)?;

            match response.status.to_lowercase().as_str() {
                "success" => {
                    let address = self.minimax_file(&response.file_id).await?;
                    return Ok((body, address));
                }
                "fail" | "failed" => return Err(with_body(self.task_error("", &response.base.message), &body)),
                "preparing" | "queueing" | "processing" => {}
                _ => return Err(Error::Message(format!("上游返回了未知的任务状态 {}", response.status))),
            }

            wait_poll().await;
        }
    }

    /// 按文件标识读取生成视频的下载地址
    async fn minimax_file(&self, id: &str) -> Result<String> {
        if id.is_empty() {
            return Err(Error::msg(NO_VIDEO));
        }

        let body = self.json_get(&format!("/files/retrieve?file_id={}", query_escape(id))).await?;

        Ok(self.minimax_payload(&body)?.file.url)
    }

    /// 把接口地址换成 v2
    fn minimax_v2(&self) -> Self {
        let mut channel = self.clone();

        if !channel.base_url.ends_with("/v2") {
            channel.base_url = format!("{}/v2", channel.base_url.strip_suffix("/v1").unwrap_or(&channel.base_url));
        }

        channel
    }

    async fn minimax_video_h3(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let channel = self.minimax_v2();
        let image = &request.image;

        let role = if image.references.len() > 1 { "reference_image" } else { "first_frame" };
        let mut content = vec![json!({"type": "text", "text": image.prompt})];

        for reference in &image.references {
            content.push(json!({"type": "image_url", "image_url": {"url": data_url(reference)}, "role": role}));
        }

        let payload = json!({
            "model": channel.model,
            "content": Value::Array(content),
            "resolution": image.resolution.to_uppercase(),
            "duration": request.duration,
            "ratio": image.ratio,
        });

        let body = channel.json_post("/video_generation", &payload).await?;
        let id = decode_task_id(&body, "task_id")?;
        let task = new_task(&id, "/query/video_generation/%s")?;

        channel.collect_video(ctx, &channel.submitted(ctx, task)).await
    }
}

fn decode_minimax_h3(body: &[u8]) -> Result<TaskResult> {
    #[derive(Deserialize)]
    struct Response {
        #[serde(default, deserialize_with = "null_default")]
        task: Inner,
    }

    #[derive(Default, Deserialize)]
    struct Inner {
        #[serde(default, deserialize_with = "null_default")]
        status: String,
        #[serde(default, deserialize_with = "null_default")]
        content: Content,
        #[serde(default, deserialize_with = "null_default")]
        error: Failure,
    }

    #[derive(Default, Deserialize)]
    struct Content {
        #[serde(default, deserialize_with = "null_default")]
        url: String,
    }

    #[derive(Default, Deserialize)]
    struct Failure {
        #[serde(default, deserialize_with = "null_default")]
        code: String,
        #[serde(default, deserialize_with = "null_default")]
        message: String,
    }

    let response: Response = serde_json::from_slice(body)?;
    let task = response.task;

    Ok(TaskResult { status: task.status, address: task.content.url, code: task.error.code, reason: task.error.message })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str, model: &str) -> Channel {
        Channel {
            provider: "minimax".into(),
            kind: "video".into(),
            base_url: base.into(),
            api_key: "key".into(),
            model: model.into(),
            ..Default::default()
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

    #[test]
    fn escapes_like_go() {
        assert_eq!(query_escape("a b/c?d=e&f*g~h-i_j.k"), "a+b%2Fc%3Fd%3De%26f%2Ag~h-i_j.k");
        assert_eq!(query_escape("中"), "%E4%B8%AD");
    }

    #[test]
    fn switches_to_the_v2_endpoint() {
        let v2 = |base: &str| channel(base, "m").minimax_v2().base_url;

        assert_eq!(v2("https://api.minimaxi.com/v1"), "https://api.minimaxi.com/v2");
        assert_eq!(v2("https://api.minimaxi.com/v2"), "https://api.minimaxi.com/v2");
        assert_eq!(v2("https://proxy.example/minimax"), "https://proxy.example/minimax/v2");
        assert!(minimax_h3("MiniMax-Hailuo-H3-Pro"));
        assert!(!minimax_h3("MiniMax-Hailuo-2.3"));
    }

    #[tokio::test]
    async fn image_from_base64_with_a_subject_reference() {
        let mock = serve(|_| Reply::json(200, json!({"base_resp": {"status_code": 0}, "data": {"image_base64": ["aGVsbG8="]}}))).await;
        let request = ImageRequest {
            prompt: "p".into(),
            width: 1024,
            height: 768,
            references: vec![PNG.to_vec(), b"x".to_vec()],
            ..Default::default()
        };

        let result = channel(&mock.base, "image-01").minimax_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!(result.data, b"hello");
        assert_eq!(recorded.path, "/image_generation");
        assert_eq!(
            recorded.json(),
            json!({
                "model": "image-01", "prompt": "p", "n": 1, "response_format": "base64", "width": 1024, "height": 768,
                "subject_reference": [{"type": "character", "image_file": "data:image/png;base64,iVBORw0KGgo="}],
            })
        );
    }

    #[tokio::test]
    async fn image_from_a_url_and_failures() {
        let mock = serve(|request| match request.path.as_str() {
            "/image_generation" => Reply::json(200, json!({"data": {"image_urls": ["PLACEHOLDER"]}})),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let error = channel(&mock.base, "image-01").minimax_image(&Ctx::default(), &ImageRequest::default()).await;
        assert!(error.is_err());

        let mock = serve(|_| Reply::json(200, json!({"base_resp": {"status_code": 1026, "status_msg": "sensitive"}}))).await;
        let error = channel(&mock.base, "image-01").minimax_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!((failure.status_code, failure.code.as_str(), failure.reason.as_str()), (400, "moderation_blocked", "sensitive"));
        assert!(!failure.body.is_empty());

        let mock = serve(|_| Reply::json(200, json!({"data": {}}))).await;
        let error = channel(&mock.base, "image-01").minimax_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!(error.to_string(), NO_IMAGE);
    }

    #[tokio::test]
    async fn video_v1_flow() {
        fast_waits();

        let polls = AtomicUsize::new(0);
        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/video_generation") => Reply::json(200, json!({"base_resp": {"status_code": 0}, "task_id": "t 1"})),
            ("GET", "/query/video_generation?task_id=t+1") => {
                if polls.fetch_add(1, Ordering::Relaxed) == 0 {
                    Reply::json(200, json!({"status": "Processing", "base_resp": {"status_code": 0}}))
                } else {
                    Reply::json(200, json!({"status": "Success", "file_id": "f/1", "base_resp": {"status_code": 0}}))
                }
            }
            ("GET", "/files/retrieve?file_id=f%2F1") => {
                Reply::json(200, json!({"file": {"download_url": "/dl"}, "base_resp": {"status_code": 0}}))
            }
            ("GET", "/dl") => Reply::bytes(200, b"video".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let request = VideoRequest {
            image: ImageRequest { prompt: "p".into(), resolution: "768p".into(), references: vec![PNG.to_vec()], ..Default::default() },
            duration: 6,
            ..Default::default()
        };

        let result = channel(&mock.base, "MiniMax-Hailuo-2.3").minimax_video(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"video");
        assert_eq!(
            mock.requests()[0].json(),
            json!({"model": "MiniMax-Hailuo-2.3", "prompt": "p", "duration": 6, "resolution": "768P", "prompt_optimizer": false, "first_frame_image": "data:image/png;base64,iVBORw0KGgo="})
        );
    }

    #[tokio::test]
    async fn video_v1_failure_and_unknown_status() {
        fast_waits();

        let mock = serve(|request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"task_id": "t"})),
            _ => Reply::json(200, json!({"status": "Fail", "base_resp": {"status_code": 0, "status_msg": "boom"}})),
        })
        .await;

        let error = channel(&mock.base, "m").minimax_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!((failure.status_code, failure.reason.as_str()), (400, "boom"));

        let mock = serve(|request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"task_id": "t"})),
            _ => Reply::json(200, json!({"status": "weird"})),
        })
        .await;

        let error = channel(&mock.base, "m").minimax_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();
        assert_eq!(error.to_string(), "上游返回了未知的任务状态 weird");

        let mock = serve(|_| Reply::json(200, json!({"base_resp": {"status_code": 0}}))).await;
        let error = channel(&mock.base, "m").minimax_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();
        assert_eq!(error.to_string(), "上游未返回任务 ID");
    }

    #[tokio::test]
    async fn video_h3_uses_the_v2_endpoint() {
        fast_waits();

        let mock = serve(|request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/v2/video_generation") => Reply::json(200, json!({"task_id": "h3/1"})),
            ("GET", "/v2/query/video_generation/h3%2F1") => {
                Reply::json(200, json!({"task": {"status": "succeeded", "content": {"url": "/dl"}}}))
            }
            ("GET", "/v2/dl") => Reply::bytes(200, b"video".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let request = VideoRequest {
            image: ImageRequest {
                prompt: "p".into(),
                resolution: "1080p".into(),
                ratio: "16:9".into(),
                references: vec![PNG.to_vec(), PNG.to_vec()],
                ..Default::default()
            },
            duration: 5,
            ..Default::default()
        };

        let result = channel(&format!("{}/v1", mock.base), "MiniMax-H3").minimax_video(&Ctx::default(), &request).await.unwrap();
        let image = json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}, "role": "reference_image"});

        assert_eq!(result.data, b"video");
        assert_eq!(
            mock.requests()[0].json(),
            json!({"model": "MiniMax-H3", "content": [{"type": "text", "text": "p"}, image, image], "resolution": "1080P", "duration": 5, "ratio": "16:9"})
        );
    }

    #[test]
    fn decodes_h3_task_states() {
        let task = decode_minimax_h3(br#"{"task":{"status":"failed","error":{"code":"1026","message":"no"}}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.code.as_str(), task.reason.as_str()), ("failed", "1026", "no"));

        let task = decode_minimax_h3(br#"{"task":{"status":"succeeded","content":{"url":"https://x/v.mp4"}}}"#).unwrap();
        assert_eq!(task.address, "https://x/v.mp4");
        assert_eq!(decode_minimax_h3(b"{}").unwrap().status, "");
    }
}
