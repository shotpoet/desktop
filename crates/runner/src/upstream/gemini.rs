//! Google Gemini：图片走 `generateContent`，Veo 视频走 `predictLongRunning` 长任务并按任务名轮询；
//! 请求与错误解析复刻官方 SDK（`google.golang.org/genai`）对 Gemini Developer API 的线上行为，鉴权头为 `x-goog-api-key`
//!
//! 与 Go 版的差异：Go 版锁定的 SDK 1.79.1 已不再发出 Gemini Developer API 的视频提交请求，这里按 1.73.0 及之前的线上格式提交；
//! 下载视频时上游返回非 2xx 响应按错误处理；连续生成（`continuationToken`）的响应合并规则按 SDK 简化为拼接各次的内容分片

use std::sync::LazyLock;

use base64::Engine as _;
use reqwest::{
    Method,
    header::{CONTENT_TYPE, HeaderValue},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use super::{
    ApiError, Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, VideoRequest, VideoResult,
    http::{client, image_content_type, network, read_limited},
    image::{MAX_IMAGE_RESPONSE, NO_IMAGE},
    mask_secret,
    task::{no_task_id, wait_poll},
    video::{MAX_VIDEO_SIZE, NO_VIDEO},
};

/// 与官方 SDK 一致的客户端标识
static CLIENT_LABEL: LazyLock<HeaderValue> = LazyLock::new(|| HeaderValue::from_static("google-genai-sdk/1.79.1"));

/// SDK 的错误响应：`{"error": {"code": 400, "message": "...", "status": "INVALID_ARGUMENT"}}`
#[derive(Deserialize, Default)]
struct ErrorResponse {
    #[serde(default)]
    error: Option<ErrorInfo>,
}

#[derive(Deserialize, Default)]
struct ErrorInfo {
    #[serde(default)]
    code: Option<i64>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    details: Option<Vec<Map<String, Value>>>,
}

/// 长任务的状态，字段与 SDK 的 `GenerateVideosOperation` 一致，序列化结果作为用量与失败原因的响应
#[derive(Serialize, Default)]
struct Operation {
    #[serde(skip_serializing_if = "String::is_empty")]
    name: String,
    #[serde(skip_serializing_if = "Map::is_empty")]
    metadata: Map<String, Value>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    done: bool,
    #[serde(skip_serializing_if = "Map::is_empty")]
    error: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    response: Option<VideosResponse>,
}

#[derive(Serialize, Default)]
struct VideosResponse {
    #[serde(rename = "generatedVideos", skip_serializing_if = "Vec::is_empty")]
    generated_videos: Vec<GeneratedVideo>,
    #[serde(rename = "raiMediaFilteredCount", skip_serializing_if = "is_zero")]
    rai_filtered_count: i64,
    #[serde(rename = "raiMediaFilteredReasons", skip_serializing_if = "Vec::is_empty")]
    rai_filtered_reasons: Vec<String>,
}

#[derive(Serialize, Default)]
struct GeneratedVideo {
    #[serde(skip_serializing_if = "Option::is_none")]
    video: Option<Video>,
}

#[derive(Serialize, Default)]
struct Video {
    #[serde(skip_serializing_if = "String::is_empty")]
    uri: String,
    #[serde(rename = "videoBytes", skip_serializing_if = "String::is_empty")]
    video_bytes: String,
    #[serde(rename = "mimeType", skip_serializing_if = "String::is_empty")]
    mime_type: String,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// 把渠道地址拆为 SDK 的基础地址与接口版本，地址不带版本时为 `v1beta`
pub(crate) fn sdk_endpoint(address: &str) -> (String, &'static str) {
    let base = address.trim_end_matches('/');

    for version in ["v1beta", "v1"] {
        if let Some(rest) = base.strip_suffix(&format!("/{version}")) {
            return (rest.to_owned(), version);
        }
    }

    (base.to_owned(), "v1beta")
}

/// 按 SDK 补全模型名：不以 `models/` 或 `tunedModels/` 开头的加上 `models/`
fn model_name(model: &str) -> Result<String> {
    if model.is_empty() {
        return Err(Error::msg("tModel: model is empty"));
    }

    if model.contains(['?', '&']) || model.contains("..") {
        return Err(Error::msg("tModel: invalid model parameter"));
    }

    if model.starts_with("models/") || model.starts_with("tunedModels/") {
        return Ok(model.to_owned());
    }

    Ok(format!("models/{model}"))
}

/// 读出响应的 JSON 对象，空正文按空对象处理
fn json_object(body: &[u8]) -> Result<Map<String, Value>> {
    if body.is_empty() {
        return Ok(Map::new());
    }

    match serde_json::from_slice::<Option<Map<String, Value>>>(body) {
        Ok(object) => Ok(object.unwrap_or_default()),
        Err(error) => Err(Error::Message(format!(
            "deserializeUnaryResponse: error unmarshalling response: {error}\n{}",
            String::from_utf8_lossy(body)
        ))),
    }
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value.get(key).and_then(Value::as_str).unwrap_or_default()
}

impl Channel {
    /// SDK 的请求地址：路径不含 `/<版本>/` 时在前面补上版本，查询串原样保留
    fn gemini_url(&self, path: &str) -> String {
        let (base, version) = sdk_endpoint(&self.base_url);
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let path = if path.contains(&format!("/{version}/")) { path.to_owned() } else { format!("{version}/{path}") };
        let url = format!("{base}/{path}");

        if query.is_empty() { url } else { format!("{url}?{query}") }
    }

    /// 与 SDK 一致的请求：不重试，带 `x-goog-api-key`，非 2xx 响应转为 `geminiError` 的错误
    async fn gemini_request(&self, method: Method, path: &str, body: Option<&Value>, limit: u64) -> Result<Vec<u8>> {
        let mut builder = client()
            .request(method, self.gemini_url(path))
            .header(CONTENT_TYPE, "application/json")
            .header("x-goog-api-client", CLIENT_LABEL.clone())
            .header(reqwest::header::USER_AGENT, CLIENT_LABEL.clone());

        if !self.api_key.is_empty() {
            builder = builder.header("x-goog-api-key", &self.api_key);
        }

        if let Some(body) = body {
            builder = builder.body(serde_json::to_vec(body)?);
        }

        let request = builder.build().map_err(|error| Error::msg(error.without_url().to_string()))?;
        let response = client().execute(request).await.map_err(network)?;
        let status = response.status();
        let status_text = status.to_string();
        let body = read_limited(response, limit).await?;

        if !status.is_success() {
            return Err(self.gemini_error(status.as_u16(), &status_text, &body));
        }

        Ok(body)
    }

    /// SDK 把非 2xx 响应转为 `APIError`：JSON 的 `error` 对象原样取用，否则以 HTTP 状态与响应正文为错误信息
    fn gemini_error(&self, http_status: u16, status_text: &str, body: &[u8]) -> Error {
        let parsed = if body.is_empty() { None } else { serde_json::from_slice::<ErrorResponse>(body).ok() };

        let (code, message, status) = match parsed {
            Some(ErrorResponse { error: Some(info) }) => (
                info.code.and_then(|code| u16::try_from(code).ok()).unwrap_or_default(),
                info.message.unwrap_or_default(),
                info.status.unwrap_or_default(),
            ),
            _ => (http_status, String::from_utf8_lossy(body).into_owned(), status_text.to_owned()),
        };

        Error::Api(ApiError {
            status_code: code,
            code: self.failure_code(&status, &message),
            reason: mask_secret(&message, &self.api_key),
            unauthorized: self.rejects_credential(code, &status),
            ..Default::default()
        })
    }

    pub(crate) async fn gemini_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let path = format!("{}:generateContent", model_name(&self.model)?);
        let mut parts = vec![if request.prompt.is_empty() { json!({}) } else { json!({"text": request.prompt}) }];

        for reference in &request.references {
            let mut blob = Map::new();

            if !reference.is_empty() {
                blob.insert("data".to_owned(), Value::String(base64::engine::general_purpose::STANDARD.encode(reference)));
            }

            blob.insert("mimeType".to_owned(), Value::String(image_content_type(reference).to_owned()));
            parts.push(json!({"inlineData": blob}));
        }

        let mut image_config = Map::new();

        if !request.ratio.is_empty() {
            image_config.insert("aspectRatio".to_owned(), Value::String(request.ratio.clone()));
        }

        if !request.resolution.is_empty() {
            image_config.insert("imageSize".to_owned(), Value::String(request.resolution.clone()));
        }

        let mut body = json!({
            "contents": [{"parts": parts, "role": "user"}],
            "generationConfig": {"imageConfig": image_config, "responseModalities": ["TEXT", "IMAGE"]},
        });

        // 响应在内容生成到一半时带 `continuationToken`，SDK 带着它重发请求直到生成结束
        let mut raw = self.gemini_request(Method::POST, &path, Some(&body), MAX_IMAGE_RESPONSE).await?;
        let mut response = json_object(&raw)?;
        let mut hops = 1;

        while let Some(token) = continuation_token(&response) {
            body["continuationToken"] = Value::String(token);

            raw = self.gemini_request(Method::POST, &path, Some(&body), MAX_IMAGE_RESPONSE).await?;
            response = merge_continuation(response, json_object(&raw)?);
            hops += 1;
        }

        let body = if hops > 1 { serde_json::to_vec(&response)? } else { raw };
        let mut result = ImageResult { response: body, ..Default::default() };

        for candidate in response.get("candidates").and_then(Value::as_array).into_iter().flatten() {
            for part in candidate.get("content").and_then(|content| content.get("parts")).and_then(Value::as_array).into_iter().flatten() {
                let Some(blob) = part.get("inlineData").filter(|blob| !blob.is_null()) else { continue };

                if part.get("thought").and_then(Value::as_bool).unwrap_or(false) {
                    continue;
                }

                result.data = base64::engine::general_purpose::STANDARD.decode(text(blob, "data"))?;

                return Ok(result);
            }

            if matches!(text(candidate, "finishReason"), "SAFETY" | "IMAGE_SAFETY") {
                return Err(self.task_error("SAFETY", text(candidate, "finishMessage")));
            }
        }

        if let Some(feedback) = response.get("promptFeedback").filter(|feedback| !text(feedback, "blockReason").is_empty()) {
            return Err(self.task_error("SAFETY", text(feedback, "blockReasonMessage")));
        }

        Err(Error::msg(NO_IMAGE))
    }

    pub(crate) async fn gemini_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let path = format!("{}:predictLongRunning", model_name(&self.model)?);
        let image = &request.image;
        let mut instance = Map::new();

        if !image.prompt.is_empty() {
            instance.insert("prompt".to_owned(), Value::String(image.prompt.clone()));
        }

        if let Some(first) = image.references.first() {
            let mut blob = Map::new();

            if !first.is_empty() {
                blob.insert("bytesBase64Encoded".to_owned(), Value::String(base64::engine::general_purpose::STANDARD.encode(first)));
            }

            blob.insert("mimeType".to_owned(), Value::String(image_content_type(first).to_owned()));
            instance.insert("image".to_owned(), Value::Object(blob));
        }

        let mut parameters = Map::new();

        parameters.insert("sampleCount".to_owned(), json!(1));
        parameters.insert("durationSeconds".to_owned(), json!(request.duration));

        if !image.ratio.is_empty() {
            parameters.insert("aspectRatio".to_owned(), Value::String(image.ratio.clone()));
        }

        if !image.resolution.is_empty() {
            parameters.insert("resolution".to_owned(), Value::String(image.resolution.clone()));
        }

        let mut body = Map::new();

        if !instance.is_empty() {
            body.insert("instances".to_owned(), json!([instance]));
        }

        body.insert("parameters".to_owned(), Value::Object(parameters));

        let raw = self.gemini_request(Method::POST, &path, Some(&Value::Object(body)), MAX_IMAGE_RESPONSE).await?;
        let name = text(&Value::Object(json_object(&raw)?), "name").to_owned();

        if name.is_empty() {
            return Err(no_task_id());
        }

        let task = self.submitted(ctx, Task { id: name, ..Default::default() });
        let result = self.collect(ctx, &task).await?;

        Ok(VideoResult { data: result.data, draft_id: String::new(), response: result.response })
    }

    /// 按任务名称等待视频任务结束并下载视频
    pub(crate) async fn gemini_collect(&self, id: &str) -> Result<ImageResult> {
        let mut name = id.to_owned();

        let operation = loop {
            if name.is_empty() {
                return Err(Error::msg("Operation name is empty"));
            }

            let raw = self.gemini_request(Method::GET, &name, None, MAX_IMAGE_RESPONSE).await?;
            let operation = operation_from(&json_object(&raw)?);

            if operation.done {
                break operation;
            }

            name = operation.name;

            wait_poll().await;
        };

        let response = serde_json::to_vec(&operation)?;

        if !operation.error.is_empty() {
            return Err(self.task_error("", &String::from_utf8_lossy(&response)));
        }

        let Some(videos) = operation.response else { return Err(Error::msg(NO_VIDEO)) };

        if videos.rai_filtered_count > 0 {
            return Err(self.task_error("SAFETY", &videos.rai_filtered_reasons.join("; ")));
        }

        let Some(video) = videos.generated_videos.first().and_then(|item| item.video.as_ref()) else { return Err(Error::msg(NO_VIDEO)) };
        let path = format!("files/{}:download?alt=media", file_name(&video.uri)?);

        let data = match self.gemini_request(Method::GET, &path, None, MAX_VIDEO_SIZE).await {
            Err(Error::Message(message)) if message.starts_with("上游文件超过") => return Err(Error::msg("上游视频超过 512 MB")),
            other => other?,
        };

        Ok(ImageResult { data, response, ..Default::default() })
    }
}

/// 从视频地址取出文件名：完整地址取 `files/` 之后的小写字母与数字，`files/<名称>` 去掉前缀，其余原样
fn file_name(uri: &str) -> Result<String> {
    if uri.is_empty() {
        return Err(Error::msg("the resource doesn't support download"));
    }

    if uri.starts_with("https://") || uri.starts_with("http://") {
        let Some((_, suffix)) = uri.split_once("files/") else {
            return Err(Error::Message(format!("could not find 'files/' in URI: {uri}")));
        };

        let name: String = suffix.chars().take_while(|char| char.is_ascii_lowercase() || char.is_ascii_digit()).collect();

        if name.is_empty() {
            return Err(Error::Message(format!("could not extract file name from URI: {uri}")));
        }

        return Ok(name);
    }

    Ok(uri.strip_prefix("files/").unwrap_or(uri).to_owned())
}

/// 把 Gemini Developer API 的任务响应转为 SDK 的 `GenerateVideosOperation`
fn operation_from(raw: &Map<String, Value>) -> Operation {
    let object = |key: &str| raw.get(key).and_then(Value::as_object).cloned().unwrap_or_default();
    let mut operation = Operation {
        name: raw.get("name").and_then(Value::as_str).unwrap_or_default().to_owned(),
        metadata: object("metadata"),
        done: raw.get("done").and_then(Value::as_bool).unwrap_or(false),
        error: object("error"),
        response: None,
    };

    let Some(response) =
        raw.get("response").and_then(|response| response.get("generateVideoResponse")).filter(|response| response.is_object())
    else {
        return operation;
    };
    let mut videos = VideosResponse::default();

    for sample in response.get("generatedSamples").and_then(Value::as_array).into_iter().flatten() {
        let video = sample.get("video").filter(|video| video.is_object()).map(|video| Video {
            uri: text(video, "uri").to_owned(),
            video_bytes: text(video, "encodedVideo").to_owned(),
            mime_type: text(video, "encoding").to_owned(),
        });

        videos.generated_videos.push(GeneratedVideo { video });
    }

    videos.rai_filtered_count = response
        .get("raiMediaFilteredCount")
        .and_then(|count| count.as_i64().or_else(|| count.as_f64().map(|count| count as i64)))
        .unwrap_or_default();
    videos.rai_filtered_reasons = response
        .get("raiMediaFilteredReasons")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    operation.response = Some(videos);

    operation
}

/// 第一个候选带续传令牌且停在可续传的状态时，返回令牌
fn continuation_token(response: &Map<String, Value>) -> Option<String> {
    let candidate = response.get("candidates")?.as_array()?.first()?;
    let token = text(candidate, "continuationToken");

    (!token.is_empty() && matches!(text(candidate, "finishReason"), "" | "FINISH_REASON_UNSPECIFIED" | "CONTINUATION"))
        .then(|| token.to_owned())
}

/// 合并续传的响应：候选的内容分片按顺序拼接，用量中的计数相加，结束原因与续传令牌取最后一次的，其余字段以后一次为准
fn merge_continuation(mut previous: Map<String, Value>, next: Map<String, Value>) -> Map<String, Value> {
    for (key, value) in next {
        match key.as_str() {
            "candidates" => {
                let (before, after) = (previous.remove("candidates"), value);
                previous.insert(key, Value::Array(merge_candidates(before.as_ref().and_then(Value::as_array), after.as_array())));
            }
            "usageMetadata" => {
                if let (Some(Value::Object(before)), Value::Object(after)) = (previous.get_mut("usageMetadata"), &value) {
                    for (name, count) in after {
                        match (before.get(name).and_then(Value::as_i64), count.as_i64()) {
                            (Some(old), Some(new)) => before.insert(name.clone(), json!(old + new)),
                            _ => before.insert(name.clone(), count.clone()),
                        };
                    }
                } else {
                    previous.insert(key, value);
                }
            }
            _ => {
                previous.insert(key, value);
            }
        }
    }

    previous
}

fn merge_candidates(before: Option<&Vec<Value>>, after: Option<&Vec<Value>>) -> Vec<Value> {
    let (before, after) = (before.map(Vec::as_slice).unwrap_or_default(), after.map(Vec::as_slice).unwrap_or_default());
    let mut merged = Vec::new();

    for index in 0..before.len().max(after.len()) {
        let mut candidate = before.get(index).and_then(Value::as_object).cloned().unwrap_or_default();

        match after.get(index).and_then(Value::as_object) {
            Some(next) => {
                for field in ["continuationToken", "finishReason", "finishMessage"] {
                    candidate.remove(field);
                }

                for (key, value) in next {
                    if key == "content" {
                        let mut parts = candidate
                            .get("content")
                            .and_then(|content| content.get("parts"))
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();

                        parts.extend(value.get("parts").and_then(Value::as_array).cloned().unwrap_or_default());

                        let mut content = value.as_object().cloned().unwrap_or_default();

                        content.insert("parts".to_owned(), Value::Array(parts));
                        candidate.insert(key.clone(), Value::Object(content));
                    } else {
                        candidate.insert(key.clone(), value.clone());
                    }
                }
            }
            None => {
                candidate.remove("continuationToken");

                if candidate.get("finishReason").and_then(Value::as_str) == Some("CONTINUATION") {
                    candidate.remove("finishReason");
                }
            }
        }

        merged.push(Value::Object(candidate));
    }

    merged
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "gemini".into(),
            base_url: base.into(),
            api_key: "sk-abcdefghijkl1234".into(),
            model: "gemini-2.5-flash-image".into(),
            ..Default::default()
        }
    }

    fn inline(data: &str) -> Value {
        json!({"candidates": [{"content": {"parts": [{"text": "ok"}, {"inlineData": {"data": data, "mimeType": "image/png"}}]}, "finishReason": "STOP"}], "usageMetadata": {"promptTokenCount": 7}})
    }

    #[test]
    fn splits_the_endpoint() {
        assert_eq!(sdk_endpoint("https://h.example"), ("https://h.example".to_owned(), "v1beta"));
        assert_eq!(sdk_endpoint("https://h.example/v1beta/"), ("https://h.example".to_owned(), "v1beta"));
        assert_eq!(sdk_endpoint("https://h.example/proxy/v1"), ("https://h.example/proxy".to_owned(), "v1"));
        assert_eq!(sdk_endpoint("https://h.example/v1x"), ("https://h.example/v1x".to_owned(), "v1beta"));
    }

    #[test]
    fn builds_urls_like_the_sdk() {
        let channel = channel("https://h.example/v1/");

        assert_eq!(channel.gemini_url("models/m:generateContent"), "https://h.example/v1/models/m:generateContent");
        assert_eq!(channel.gemini_url("files/abc:download?alt=media"), "https://h.example/v1/files/abc:download?alt=media");
        assert_eq!(channel.gemini_url("v1/models/m/operations/1"), "https://h.example/v1/v1/models/m/operations/1");
    }

    #[test]
    fn names_models() {
        assert_eq!(model_name("gemini-x").unwrap(), "models/gemini-x");
        assert_eq!(model_name("models/gemini-x").unwrap(), "models/gemini-x");
        assert_eq!(model_name("tunedModels/t").unwrap(), "tunedModels/t");
        assert_eq!(model_name("").unwrap_err().to_string(), "tModel: model is empty");
        assert_eq!(model_name("a/../b").unwrap_err().to_string(), "tModel: invalid model parameter");
    }

    #[test]
    fn extracts_file_names() {
        assert_eq!(file_name("https://generativelanguage.googleapis.com/v1beta/files/abc123:download?alt=media").unwrap(), "abc123");
        assert_eq!(file_name("files/xyz").unwrap(), "xyz");
        assert_eq!(file_name("raw9").unwrap(), "raw9");
        assert_eq!(file_name("").unwrap_err().to_string(), "the resource doesn't support download");
        assert!(file_name("https://h/v1/x").unwrap_err().to_string().starts_with("could not find 'files/' in URI"));
        assert!(file_name("https://h/files/-x").unwrap_err().to_string().starts_with("could not extract file name"));
    }

    #[tokio::test]
    async fn image_request_matches_the_sdk() {
        let mock = serve(|_| Reply::json(200, inline("aGVsbG8="))).await;
        let request = ImageRequest {
            prompt: "a cat".into(),
            ratio: "16:9".into(),
            resolution: "1K".into(),
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
            ..Default::default()
        };
        let result = channel(&format!("{}/v1beta", mock.base)).gemini_image(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"hello");
        assert!(String::from_utf8_lossy(&result.response).contains("promptTokenCount"));

        let sent = &mock.requests()[0];
        assert_eq!((sent.method.as_str(), sent.path.as_str()), ("POST", "/v1beta/models/gemini-2.5-flash-image:generateContent"));
        assert_eq!(sent.headers["x-goog-api-key"], "sk-abcdefghijkl1234");
        assert!(!sent.headers.contains_key("authorization"));
        assert_eq!(
            sent.json(),
            json!({
                "contents": [{"parts": [{"text": "a cat"}, {"inlineData": {"data": "iVBORw0KGgo=", "mimeType": "image/png"}}], "role": "user"}],
                "generationConfig": {"imageConfig": {"aspectRatio": "16:9", "imageSize": "1K"}, "responseModalities": ["TEXT", "IMAGE"]},
            })
        );
    }

    #[tokio::test]
    async fn empty_fields_are_omitted_like_the_sdk() {
        let mock = serve(|_| Reply::json(200, inline("aGVsbG8="))).await;

        channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap();

        let sent = &mock.requests()[0];
        assert_eq!(sent.path, "/v1beta/models/gemini-2.5-flash-image:generateContent");
        assert_eq!(
            sent.json(),
            json!({"contents": [{"parts": [{}], "role": "user"}], "generationConfig": {"imageConfig": {}, "responseModalities": ["TEXT", "IMAGE"]}})
        );
    }

    #[tokio::test]
    async fn thoughts_are_skipped_and_safety_is_reported() {
        let mock = serve(|_| {
            Reply::json(200, json!({"candidates": [{"content": {"parts": [{"thought": true, "inlineData": {"data": "dGhvdWdodA=="}}, {"inlineData": {"data": "aGVsbG8="}}]}}]}))
        })
        .await;

        assert_eq!(channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap().data, b"hello");

        let mock = serve(|_| Reply::json(200, json!({"candidates": [{"finishReason": "IMAGE_SAFETY", "finishMessage": "blocked"}]}))).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!(error.api().unwrap().reason, "blocked");
        assert_eq!(error.api().unwrap().status_code, 400);

        let mock =
            serve(|_| Reply::json(200, json!({"promptFeedback": {"blockReason": "PROHIBITED_CONTENT", "blockReasonMessage": "no"}}))).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!(error.api().unwrap().reason, "no");

        let mock = serve(|_| Reply::json(200, json!({"candidates": [{"content": {"parts": [{"text": "only text"}]}}]}))).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!(error.to_string(), NO_IMAGE);
    }

    #[tokio::test]
    async fn api_errors_follow_the_sdk() {
        let mock = serve(|_| {
            Reply::json(400, json!({"error": {"code": 400, "message": "bad key sk-abcdefghijkl1234", "status": "INVALID_ARGUMENT"}}))
        })
        .await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();
        assert_eq!((failure.status_code, failure.reason.as_str(), failure.code.as_str()), (400, "bad key sk-****1234", "INVALID_ARGUMENT"));

        // 错误对象缺少 `code` 时状态码为 0
        let mock = serve(|_| Reply::json(500, json!({"error": {"message": "x"}}))).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert_eq!((error.api().unwrap().status_code, error.api().unwrap().reason.as_str()), (0, "x"));

        // 非 JSON 响应以状态与正文为错误信息
        let mock = serve(|_| Reply::bytes(500, "oops plain")).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        let failure = error.api().unwrap();
        assert_eq!((failure.status_code, failure.reason.as_str(), failure.code.as_str()), (500, "oops plain", "500 Internal Server Error"));

        let mock =
            serve(|_| Reply::json(401, json!({"error": {"code": 401, "message": "API key not valid", "status": "UNAUTHENTICATED"}}))).await;
        let error = channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();
        assert!(error.api().unwrap().unauthorized);
    }

    #[tokio::test]
    async fn continuation_is_resent_and_merged() {
        let mock = serve(|request| {
            if request.json().get("continuationToken").is_some() {
                Reply::json(200, json!({"candidates": [{"content": {"parts": [{"inlineData": {"data": "aGVsbG8="}}]}, "finishReason": "STOP"}], "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 4}}))
            } else {
                Reply::json(200, json!({"candidates": [{"content": {"parts": [{"text": "think"}]}, "finishReason": "CONTINUATION", "continuationToken": "dG9r"}], "usageMetadata": {"promptTokenCount": 7, "candidatesTokenCount": 1}}))
            }
        })
        .await;

        let result =
            channel(&mock.base).gemini_image(&Ctx::default(), &ImageRequest { prompt: "p".into(), ..Default::default() }).await.unwrap();
        let sent = mock.requests();

        assert_eq!(result.data, b"hello");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1].json()["continuationToken"], "dG9r");

        let merged: Value = serde_json::from_slice(&result.response).unwrap();
        assert_eq!(merged["usageMetadata"], json!({"promptTokenCount": 10, "candidatesTokenCount": 5}));
        assert_eq!(merged["candidates"][0]["content"]["parts"].as_array().unwrap().len(), 2);
        assert_eq!(merged["candidates"][0]["finishReason"], "STOP");
        assert!(merged["candidates"][0].get("continuationToken").is_none());
    }

    #[tokio::test]
    async fn video_flow_submits_polls_and_downloads() {
        fast_waits();

        let polls = std::sync::atomic::AtomicUsize::new(0);
        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/v1beta/models/veo-3.0-generate-001:predictLongRunning") => Reply::json(200, json!({"name": "models/veo-3.0-generate-001/operations/abc"})),
            ("GET", "/v1beta/models/veo-3.0-generate-001/operations/abc") => {
                if polls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 0 {
                    Reply::json(200, json!({"name": "models/veo-3.0-generate-001/operations/abc", "done": false}))
                } else {
                    Reply::json(
                        200,
                        json!({
                            "name": "models/veo-3.0-generate-001/operations/abc",
                            "done": true,
                            "response": {"generateVideoResponse": {"generatedSamples": [{"video": {"uri": "https://generativelanguage.googleapis.com/v1beta/files/vid42:download?alt=media"}}]}},
                        }),
                    )
                }
            }
            ("GET", "/v1beta/files/vid42:download?alt=media") => Reply::bytes(200, b"VIDEO".to_vec()),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let mut channel = channel(&mock.base);
        channel.model = "veo-3.0-generate-001".into();

        let image = ImageRequest {
            prompt: "a cat".into(),
            ratio: "16:9".into(),
            resolution: "720p".into(),
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec()],
            ..Default::default()
        };
        let result = channel.gemini_video(&Ctx::default(), &VideoRequest { image, duration: 8, ..Default::default() }).await.unwrap();

        assert_eq!(result.data, b"VIDEO");
        assert!(String::from_utf8_lossy(&result.response).contains("generatedVideos"));

        let sent = mock.requests();
        assert_eq!(
            sent[0].json(),
            json!({
                "instances": [{"image": {"bytesBase64Encoded": "iVBORw0KGgo=", "mimeType": "image/png"}, "prompt": "a cat"}],
                "parameters": {"aspectRatio": "16:9", "durationSeconds": 8, "resolution": "720p", "sampleCount": 1},
            })
        );
        assert_eq!(sent[0].headers["x-goog-api-key"], "sk-abcdefghijkl1234");
        assert_eq!(sent.len(), 4);
    }

    #[tokio::test]
    async fn video_without_prompt_or_image_has_no_instances() {
        let mock = serve(|_| Reply::json(500, json!({"error": {"message": "x"}}))).await;

        let _ = channel(&mock.base).gemini_video(&Ctx::default(), &VideoRequest::default()).await;

        assert_eq!(mock.requests()[0].json(), json!({"parameters": {"durationSeconds": 0, "sampleCount": 1}}));
    }

    #[tokio::test]
    async fn video_failures() {
        let operation = |body: Value| {
            let mock_body = body;
            move |_: &crate::upstream::testing::Recorded| Reply::json(200, mock_body.clone())
        };

        let mock = serve(operation(json!({"name": "n", "done": true, "error": {"code": 3, "message": "bad prompt"}}))).await;
        let error = channel(&mock.base).gemini_collect("models/m/operations/1").await.unwrap_err();
        assert!(error.api().unwrap().reason.contains("bad prompt"));

        let mock = serve(operation(json!({"name": "n", "done": true, "response": {"generateVideoResponse": {"raiMediaFilteredCount": 1, "raiMediaFilteredReasons": ["a", "b"]}}}))).await;
        let error = channel(&mock.base).gemini_collect("models/m/operations/1").await.unwrap_err();
        assert_eq!(error.api().unwrap().reason, "a; b");

        let mock =
            serve(operation(json!({"name": "n", "done": true, "response": {"generateVideoResponse": {"generatedSamples": []}}}))).await;
        let error = channel(&mock.base).gemini_collect("models/m/operations/1").await.unwrap_err();
        assert_eq!(error.to_string(), NO_VIDEO);

        let mock = serve(operation(json!({"done": true}))).await;
        assert_eq!(channel(&mock.base).gemini_collect("").await.unwrap_err().to_string(), "Operation name is empty");
    }

    #[tokio::test]
    async fn submit_without_a_name_is_rejected() {
        let mock = serve(|_| Reply::json(200, json!({}))).await;
        let error = channel(&mock.base).gemini_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "上游未返回任务 ID");
    }
}
