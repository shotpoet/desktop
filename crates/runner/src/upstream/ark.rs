//! 火山方舟：Seedream 图片与 Seedance 视频，按官方 SDK `ark-runtime-go` v0.9.0 实际发出的请求复刻，SDK 的重试已关闭

use std::time::Duration;

use reqwest::{
    Method,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, USER_AGENT},
};
use serde::Deserialize;
use serde_json::{Value, json};
use time::{OffsetDateTime, macros::format_description};

use super::{
    ApiError, Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, VideoRequest, VideoResult,
    http::{client, data_url, read_limited},
    image::{MAX_IMAGE_RESPONSE, decode_image},
    mask_secret,
    task::wait_poll,
    video::NO_VIDEO,
};

/// SDK 的版本与单次请求的默认时限
const SDK_VERSION: &str = "0.9.0";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(600);

/// SDK 的 `X-Client-Request-Id`：时间加 20 位十六进制随机数
fn request_id() -> String {
    let now = OffsetDateTime::now_utc().format(format_description!("[year][month][day][hour][minute][second]")).unwrap_or_default();

    format!("{now}{:020X}", rand::random::<u64>())
}

/// SDK 的 `RequestError` 文案
fn request_error(status: u16, cause: impl std::fmt::Display, id: &str) -> String {
    format!("RequestError code: {status}, err: {cause}, request_id: {id}")
}

/// SDK 的 `APIError`：错误响应中的错误对象
#[derive(Default, Deserialize)]
struct ArkApiError {
    code: Option<String>,
    message: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    #[allow(dead_code)]
    param: Option<String>,
    #[allow(dead_code)]
    request_id: Option<String>,
}

impl Channel {
    /// 发出 SDK 的请求，返回 2xx 响应的正文；非 2xx 响应按 SDK 的方式解析错误，不重试
    async fn ark_call(&self, method: Method, path: &str, payload: Option<&Value>) -> Result<Vec<u8>> {
        let id = request_id();

        if self.api_key.is_empty() {
            return Err(Error::Message(request_error(500, "failed to get resource sts token. err=the channel has no API key", &id)));
        }

        let url = format!("{}{path}", self.base_url.strip_suffix('/').unwrap_or(&self.base_url));
        let mut builder = client()
            .request(method, url)
            .timeout(REQUEST_TIMEOUT)
            .header(USER_AGENT, format!("ark-runtime-go/{SDK_VERSION}"))
            .header("X-Client-Request-Id", &id)
            .header(AUTHORIZATION, format!("Bearer {}", self.api_key))
            .header("X-Stainless-Retry-Count", "0")
            .header(ACCEPT, "application/json")
            .header(CONTENT_TYPE, "application/json");

        if let Some(payload) = payload {
            builder = builder.body(serde_json::to_vec(payload)?);
        }

        let response = builder.send().await.map_err(|error| Error::Network(request_error(500, error.without_url(), &id)))?;
        let status = response.status().as_u16();
        let server_id = response
            .headers()
            .get("X-Request-Id")
            .and_then(|value| value.to_str().ok())
            .filter(|value| !value.is_empty())
            .map(str::to_owned);
        let body = read_limited(response, MAX_IMAGE_RESPONSE).await.map_err(|error| match error {
            Error::Network(cause) => Error::Network(request_error(status, cause, &id)),
            other => other,
        })?;

        if !(200..400).contains(&status) {
            return Err(self.ark_error(status, &body, server_id.as_deref().unwrap_or(&id)));
        }

        Ok(body)
    }

    /// SDK 对非 2xx 响应的解析：`{"error": {...}}` 与直接给出错误对象的响应转为上游错误，其余为只带状态码的请求错误
    fn ark_error(&self, status: u16, body: &[u8], id: &str) -> Error {
        #[derive(Deserialize)]
        struct Wrapper {
            error: Option<ArkApiError>,
        }

        let failure = match serde_json::from_slice::<Wrapper>(body) {
            Ok(Wrapper { error: Some(error) }) => Some(error),
            _ => serde_json::from_slice::<ArkApiError>(body).ok().filter(|error| {
                error.message.as_deref().is_some_and(|text| !text.is_empty())
                    || error.code.as_deref().is_some_and(|text| !text.is_empty())
                    || error.kind.as_deref().is_some_and(|text| !text.is_empty())
            }),
        };

        if let Some(failure) = failure {
            let code = failure.code.unwrap_or_default();
            let message = failure.message.unwrap_or_default();

            return Error::Api(ApiError {
                status_code: status,
                code: self.failure_code(&code, &message),
                reason: mask_secret(&message, &self.api_key),
                unauthorized: self.rejects_credential(status, &code),
                ..Default::default()
            });
        }

        let text = String::from_utf8_lossy(body);
        let text = text.trim();
        let cause = if text.is_empty() {
            "unexpected error response: empty body".to_owned()
        } else {
            format!("unexpected error response body: {text}")
        };

        Error::Message(request_error(status, cause, id))
    }

    /// 通过官方 SDK 调用 Seedream，参考图以 data URL 提交
    pub(crate) async fn ark_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut payload = json!({
            "model": self.model,
            "prompt": request.prompt,
            "size": request.size(),
            "response_format": "b64_json",
            "watermark": false,
            "sequential_image_generation": "disabled",
            "stream": false,
        });

        if !request.references.is_empty() {
            payload["image"] = request.references.iter().map(|reference| data_url(reference)).collect::<Vec<_>>().into();
        }

        let body = self.ark_call(Method::POST, "/images/generations", Some(&payload)).await?;

        require_fields(&body, "ImageGenerationResponse", &[("model", Kind::Text), ("created", Kind::Integer)])?;

        decode_image(&body).await
    }

    pub(crate) async fn ark_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let role = if image.references.len() > 1 { "reference_image" } else { "first_frame" };
        let mut content = vec![json!({"type": "text", "text": image.prompt})];

        for reference in &image.references {
            content.push(json!({"type": "image_url", "image_url": {"url": data_url(reference)}, "role": role}));
        }

        let payload = json!({
            "model": self.model,
            "content": Value::Array(content),
            "resolution": image.resolution,
            "ratio": image.ratio,
            "duration": request.duration,
            "generate_audio": request.sound,
            "watermark": false,
        });

        let body = self.ark_call(Method::POST, "/contents/generations/tasks", Some(&payload)).await?;

        require_fields(&body, "CreateContentGenerationTaskResponse", &[("id", Kind::Text)])?;

        #[derive(Deserialize)]
        struct Created {
            id: String,
        }

        let created: Created = serde_json::from_slice(&body)?;

        if created.id.is_empty() {
            return Err(Error::msg(NO_VIDEO));
        }

        let task = Task { id: created.id, ..Default::default() };

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }

    /// 等待视频任务结束并返回视频地址
    pub(crate) async fn ark_await(&self, id: &str) -> Result<(Vec<u8>, String)> {
        if id.is_empty() {
            return Err(Error::msg("missing required task_id parameter"));
        }

        #[derive(Deserialize)]
        struct State {
            #[allow(dead_code)]
            id: String,
            #[allow(dead_code)]
            model: String,
            status: String,
            content: Option<Content>,
            error: Option<Failure>,
        }

        #[derive(Deserialize)]
        struct Content {
            video_url: Option<String>,
        }

        #[derive(Deserialize)]
        struct Failure {
            code: String,
            message: String,
        }

        loop {
            let body = self.ark_call(Method::GET, &format!("/contents/generations/tasks/{id}"), None).await?;
            let state: State = serde_json::from_slice(&body)?;

            match state.status.as_str() {
                "succeeded" => {
                    let address = state.content.and_then(|content| content.video_url).unwrap_or_default();

                    if address.is_empty() {
                        return Err(Error::msg(NO_VIDEO));
                    }

                    return Ok((body, address));
                }
                "failed" | "cancelled" | "expired" => {
                    let (code, message) = state.error.map(|error| (error.code, error.message)).unwrap_or_default();

                    return Err(match self.task_error(&code, &message) {
                        Error::Api(mut failure) => {
                            failure.body = body;
                            Error::Api(failure)
                        }
                        other => other,
                    });
                }
                "queued" | "running" => {}
                other => return Err(Error::Message(format!("上游返回了未知的任务状态 {other}"))),
            }

            wait_poll().await;
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Text,
    Integer,
}

/// SDK 解码响应时要求的字段：缺少或类型不符时与 SDK 一样按解码失败处理
fn require_fields(body: &[u8], name: &str, fields: &[(&str, Kind)]) -> Result<()> {
    let value: Value = serde_json::from_slice(body)?;
    let object = value.as_object();

    for (field, kind) in fields {
        let valid = match (object.and_then(|object| object.get(*field)), kind) {
            (Some(Value::String(_)), Kind::Text) => true,
            (Some(Value::Number(number)), Kind::Integer) => number.is_i64() || number.is_u64(),
            _ => false,
        };

        if !valid {
            return Err(Error::Message(format!("decode {name}: field \"{field}\" is required")));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";
    const KEY: &str = "ark-secret-0123456789";

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "ark".into(),
            kind: "image".into(),
            base_url: format!("{base}/api/v3/"),
            api_key: KEY.into(),
            model: "doubao-seedream".into(),
            ..Default::default()
        }
    }

    #[test]
    fn request_ids_have_the_sdk_shape() {
        let id = request_id();

        assert_eq!(id.len(), 34);
        assert!(id.bytes().all(|byte| byte.is_ascii_digit() || (b'A'..=b'F').contains(&byte)));
    }

    #[tokio::test]
    async fn image_request_matches_the_sdk() {
        let mock = serve(|_| Reply::json(200, json!({"model": "m", "created": 1, "data": [{"b64_json": "aGVsbG8=", "size": "2048x2048"}], "usage": {"generated_images": 1}}))).await;
        let request = ImageRequest { prompt: "p".into(), width: 2048, height: 2048, references: vec![PNG.to_vec()], ..Default::default() };

        let result = channel(&mock.base).ark_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!(result.data, b"hello");
        assert!(String::from_utf8_lossy(&result.response).contains("generated_images"));
        assert_eq!(recorded.method, "POST");
        assert_eq!(recorded.path, "/api/v3/images/generations");
        assert_eq!(recorded.headers["authorization"], format!("Bearer {KEY}"));
        assert_eq!(recorded.headers["user-agent"], "ark-runtime-go/0.9.0");
        assert_eq!(recorded.headers["accept"], "application/json");
        assert_eq!(recorded.headers["content-type"], "application/json");
        assert_eq!(recorded.headers["x-stainless-retry-count"], "0");
        assert_eq!(recorded.headers["x-client-request-id"].len(), 34);
        assert_eq!(
            recorded.json(),
            json!({
                "model": "doubao-seedream", "prompt": "p", "size": "2048x2048", "response_format": "b64_json", "watermark": false,
                "sequential_image_generation": "disabled", "stream": false, "image": ["data:image/png;base64,iVBORw0KGgo="],
            })
        );
    }

    #[tokio::test]
    async fn image_without_size_and_references() {
        let mock = serve(|_| Reply::json(200, json!({"model": "m", "created": 1, "data": [{"b64_json": "aGVsbG8="}]}))).await;

        channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap();
        let body = mock.requests()[0].json();

        assert_eq!(body["size"], "");
        assert!(body.get("image").is_none());
    }

    #[tokio::test]
    async fn rejects_responses_missing_required_fields() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let error = channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "decode ImageGenerationResponse: field \"model\" is required");
    }

    #[tokio::test]
    async fn api_errors_are_classified_and_masked() {
        let reply = json!({"error": {"code": "AuthenticationError", "message": format!("bad key {KEY}"), "type": "Unauthorized", "request_id": "r"}});
        let mock = serve(move |_| Reply::json(401, reply.clone())).await;
        let error = channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!(failure.status_code, 401);
        assert_eq!(failure.code, "service_unavailable");
        assert_eq!(failure.reason, "bad key ark****6789");
        assert!(failure.unauthorized);
        assert!(failure.body.is_empty());

        let mock = serve(|_| Reply::json(400, json!({"code": "InputTextSensitiveContentDetected", "message": "sensitive"}))).await;
        let error = channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!(
            (failure.status_code, failure.code.as_str(), failure.reason.as_str(), failure.unauthorized),
            (400, "moderation_blocked", "sensitive", false)
        );
    }

    #[tokio::test]
    async fn unstructured_errors_are_plain_request_errors() {
        let mock = serve(|_| Reply::bytes(502, " bad gateway ")).await;
        let error = channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();

        assert!(error.api().is_none());
        assert!(!crate::upstream::http::retryable_download(&error));
        assert!(error.to_string().starts_with("RequestError code: 502, err: unexpected error response body: bad gateway, request_id: "));

        let mock = serve(|_| Reply::bytes(500, "")).await;
        let error = channel(&mock.base).ark_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();

        assert!(error.to_string().contains("unexpected error response: empty body"));
    }

    #[tokio::test]
    async fn video_request_and_polling() {
        fast_waits();

        let polls = AtomicUsize::new(0);
        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api/v3/contents/generations/tasks") => Reply::json(200, json!({"id": "cgt-1"})),
            ("GET", "/api/v3/contents/generations/tasks/cgt-1") => {
                if polls.fetch_add(1, Ordering::Relaxed) == 0 {
                    Reply::json(200, json!({"id": "cgt-1", "model": "m", "status": "running"}))
                } else {
                    Reply::json(200, json!({"id": "cgt-1", "model": "m", "status": "succeeded", "content": {"video_url": "/file.mp4"}, "usage": {"completion_tokens": 9}}))
                }
            }
            ("GET", "/api/v3/file.mp4") => Reply::bytes(200, b"video".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let mut channel = channel(&mock.base);
        channel.kind = "video".into();

        let request = VideoRequest {
            image: ImageRequest {
                prompt: "p".into(),
                ratio: "16:9".into(),
                resolution: "720p".into(),
                references: vec![PNG.to_vec(), PNG.to_vec()],
                ..Default::default()
            },
            duration: 5,
            sound: true,
            ..Default::default()
        };

        let result = channel.ark_video(&Ctx::default(), &request).await.unwrap();
        let recorded = mock.requests();
        let image = json!({"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0KGgo="}, "role": "reference_image"});

        assert_eq!(
            recorded[0].json(),
            json!({"model": "doubao-seedream", "content": [{"type": "text", "text": "p"}, image, image], "resolution": "720p", "ratio": "16:9", "duration": 5, "generate_audio": true, "watermark": false})
        );
        assert_eq!(recorded[1].headers["content-type"], "application/json");
        assert_eq!(result.data, b"video");
        assert_eq!(recorded[1].path, "/api/v3/contents/generations/tasks/cgt-1");
    }
}
