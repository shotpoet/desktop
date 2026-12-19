//! fal.ai：队列接口提交视频任务，输入按端点公开的 OpenAPI 文档填写，参考图以 data URL 提交

use std::collections::BTreeMap;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use super::{
    Channel, Ctx, Error, Result, Task, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, data_url},
    schema_input::{ModelInputSchema, SchemaField, nullable, schema_input},
    task::{task_path, wait_poll},
    video::NO_VIDEO,
};

/// fal.ai 公开的端点 OpenAPI 文档，不需要凭证
const SCHEMA_URL: &str = "https://fal.ai/api/openapi/queue/openapi.json?endpoint_id=";

/// 与 Go 的 `url.QueryEscape` 一致：只保留字母、数字与 `-_.~`，空格写成 `+`
const QUERY: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// 测试时改为本机模拟上游的文档地址
#[cfg(test)]
pub(crate) static SCHEMA_URL_OVERRIDE: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

fn schema_url() -> String {
    #[cfg(test)]
    if let Some(address) = SCHEMA_URL_OVERRIDE.lock().unwrap().clone() {
        return address;
    }

    SCHEMA_URL.to_owned()
}

impl Channel {
    /// 按 fal.ai 的队列接口生成视频：`POST /<端点>` 提交输入，按提交响应给出的 `/<owner>/<app>/requests/<任务>/status` 查询，完成后从 `/<owner>/<app>/requests/<任务>` 读取结果；
    /// 输入按端点的 OpenAPI 文档填写，参考图以 data URL 提交。文生与图生通常是同一模型的不同端点，上游模型 ID 填写要用的端点
    pub(crate) async fn fal_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let endpoint = self.model.trim_matches('/');
        let segments: Vec<&str> = endpoint.split('/').collect();

        if segments.len() < 2 || segments[0].is_empty() || segments[1].is_empty() {
            return Err(Error::msg("fal.ai 的模型 ID 应为端点 ID，如 fal-ai/kling-video/v2.1/master/image-to-video"));
        }

        let schema = fal_schema(endpoint).await;
        let input = schema_input(&schema, request, "image_url", async |data| Ok(data_url(data))).await?;

        let body = self.json_post(&format!("/{endpoint}"), &Value::Object(input)).await?;
        let task = fal_task(&body, &segments)?;
        let task = self.submitted(ctx, task);

        self.collect_video(ctx, &task).await
    }

    /// 轮询任务状态到完成，再读取结果：结果中的 `video.url` 为视频地址；失败的任务在读取结果时返回错误
    pub(crate) async fn fal_await(&self, task: &Task) -> Result<(Vec<u8>, String)> {
        let escaped = utf8_percent_encode(&task.id, PATH_SEGMENT).to_string();

        if !task.path.ends_with(&format!("/requests/{escaped}")) {
            return Err(Error::Message(format!("上游任务的查询路径无效：{:?}", task.path)));
        }

        loop {
            let body = self.json_get(&format!("{}/status", task.path)).await?;

            #[derive(Deserialize)]
            struct Status {
                #[serde(default, deserialize_with = "nullable")]
                status: String,
                #[serde(default, deserialize_with = "nullable")]
                error: String,
            }

            let status: Status = serde_json::from_slice(&body)?;

            match status.status.as_str() {
                "COMPLETED" => {
                    if !status.error.is_empty() {
                        return Err(self.task_error("", &status.error));
                    }

                    let body = self.json_get(&task.path).await?;

                    #[derive(Deserialize)]
                    struct Output {
                        #[serde(default, deserialize_with = "nullable")]
                        video: Video,
                    }

                    #[derive(Default, Deserialize)]
                    struct Video {
                        #[serde(default, deserialize_with = "nullable")]
                        url: String,
                    }

                    let output: Output = serde_json::from_slice(&body)?;

                    if output.video.url.is_empty() {
                        return Err(Error::msg(NO_VIDEO));
                    }

                    return Ok((body, output.video.url));
                }
                "IN_QUEUE" | "IN_PROGRESS" => {}
                other => return Err(Error::Message(format!("上游返回了未知的任务状态 {other}"))),
            }

            wait_poll().await;
        }
    }
}

/// 与 Go 的 `url.PathEscape` 一致
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~')
    .remove(b'$')
    .remove(b'&')
    .remove(b'+')
    .remove(b'=')
    .remove(b':')
    .remove(b'@');

/// 读出受理的任务：查询路径取提交响应中 `response_url` 的路径（只含 owner/app，带完整端点的路径不能查询），没有时按端点的前两段拼出
fn fal_task(body: &[u8], segments: &[&str]) -> Result<Task> {
    #[derive(Deserialize)]
    struct Submitted {
        #[serde(default, deserialize_with = "nullable")]
        request_id: String,
        #[serde(default, deserialize_with = "nullable")]
        response_url: String,
    }

    let submitted: Submitted = serde_json::from_slice(body)?;
    let escaped = task_path(&submitted.request_id)?;

    let mut task =
        Task { id: submitted.request_id, path: format!("/{}/{}/requests/{escaped}", segments[0], segments[1]), ..Default::default() };

    let path = address_path(&submitted.response_url);

    if path.starts_with('/') && path.ends_with(&format!("/requests/{escaped}")) {
        task.path = path;
    }

    Ok(task)
}

/// 地址的路径，解析不了时为空
fn address_path(address: &str) -> String {
    let parsed = match Url::parse(address) {
        Ok(parsed) => parsed,
        Err(_) if address.starts_with('/') => match Url::parse("http://placeholder.invalid").and_then(|base| base.join(address)) {
            Ok(parsed) => parsed,
            Err(_) => return String::new(),
        },
        Err(_) => return String::new(),
    };

    percent_decode_str(parsed.path()).decode_utf8_lossy().into_owned()
}

/// 读取端点的输入 Schema：OpenAPI 文档中提交接口的请求体引用的定义；读不到时返回空的 Schema
async fn fal_schema(endpoint: &str) -> ModelInputSchema {
    let address = format!("{}{}", schema_url(), utf8_percent_encode(endpoint, QUERY).to_string().replace("%20", "+"));

    let Ok(body) = Channel::default().send(client().get(address), MAX_MODELS_RESPONSE).await else { return ModelInputSchema::default() };

    parse_fal_schema(&body, endpoint)
}

fn parse_fal_schema(body: &[u8], endpoint: &str) -> ModelInputSchema {
    #[derive(Deserialize)]
    struct Document {
        #[serde(default, deserialize_with = "nullable")]
        paths: BTreeMap<String, BTreeMap<String, Operation>>,
        #[serde(default, deserialize_with = "nullable")]
        components: Components,
    }

    #[derive(Default, Deserialize)]
    struct Operation {
        #[serde(default, rename = "requestBody", deserialize_with = "nullable")]
        request_body: RequestBody,
    }

    #[derive(Default, Deserialize)]
    struct RequestBody {
        #[serde(default, deserialize_with = "nullable")]
        content: BTreeMap<String, Media>,
    }

    #[derive(Default, Deserialize)]
    struct Media {
        #[serde(default, deserialize_with = "nullable")]
        schema: SchemaField,
    }

    #[derive(Default, Deserialize)]
    struct Components {
        #[serde(default, deserialize_with = "nullable")]
        schemas: BTreeMap<String, Value>,
    }

    let Ok(document) = serde_json::from_slice::<Document>(body) else { return ModelInputSchema::default() };

    let Some(operation) = document.paths.get(&format!("/{endpoint}")).and_then(|methods| methods.get("post")) else {
        return ModelInputSchema::default();
    };

    let reference = operation.request_body.content.get("application/json").map(|media| media.schema.reference()).unwrap_or_default();

    ModelInputSchema::from_openapi(&document.components.schemas, reference.rsplit('/').next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::testing::{Reply, serve};
    use super::*;

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "fal".into(),
            kind: "video".into(),
            base_url: base.into(),
            model: "fal-ai/kling-video/v2.1/master/image-to-video".into(),
            ..Default::default()
        }
    }

    #[test]
    fn task_path_follows_the_response_url() {
        let segments = ["fal-ai", "kling-video", "v2.1"];

        let task =
            fal_task(br#"{"request_id":"r1","response_url":"https://queue.fal.run/fal-ai/kling-video/requests/r1"}"#, &segments).unwrap();
        assert_eq!((task.id.as_str(), task.path.as_str()), ("r1", "/fal-ai/kling-video/requests/r1"));

        // 路径不以任务结尾时按端点前两段拼出
        let task = fal_task(br#"{"request_id":"r1","response_url":"https://queue.fal.run/other/requests/r2"}"#, &segments).unwrap();
        assert_eq!(task.path, "/fal-ai/kling-video/requests/r1");

        let task = fal_task(br#"{"request_id":"a b","response_url":"/x/y/requests/a%20b"}"#, &segments).unwrap();
        assert_eq!(task.path, "/fal-ai/kling-video/requests/a%20b");

        assert_eq!(fal_task(br#"{"response_url":"x"}"#, &segments).unwrap_err().to_string(), "上游未返回任务 ID");
    }

    #[test]
    fn address_paths() {
        assert_eq!(address_path("https://h/a/b?x=1"), "/a/b");
        assert_eq!(address_path("/a/b"), "/a/b");
        assert_eq!(address_path("a/b"), "");
        assert_eq!(address_path(""), "");
    }

    #[test]
    fn schema_comes_from_the_post_request_body() {
        let document = json!({
            "paths": {"/fal-ai/x/image-to-video": {"post": {"requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/XInput"}}}}}}},
            "components": {"schemas": {"XInput": {"properties": {"image_url": {"type": "string"}, "duration": {"enum": ["5", "10"]}}}}}
        });

        let schema = parse_fal_schema(document.to_string().as_bytes(), "fal-ai/x/image-to-video");
        assert_eq!(schema.enum_len("duration"), Some(2));

        assert_eq!(parse_fal_schema(document.to_string().as_bytes(), "fal-ai/other").enum_len("duration"), None);
        assert_eq!(parse_fal_schema(b"not json", "fal-ai/x/image-to-video").enum_len("duration"), None);
    }

    #[tokio::test]
    async fn rejects_model_ids_without_an_app() {
        let mut channel = channel("http://127.0.0.1:1");
        channel.model = "/fal-ai/".into();

        let error = channel.fal_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "fal.ai 的模型 ID 应为端点 ID，如 fal-ai/kling-video/v2.1/master/image-to-video");
    }

    #[tokio::test]
    async fn queues_polls_and_downloads() {
        super::super::testing::fast_waits();

        let mock = serve(|request| {
            let host = request.headers["host"].clone();

            match (request.method.as_str(), request.path.as_str()) {
                ("GET", path) if path.starts_with("/openapi?endpoint_id=fal-ai%2Fkling-video%2Fv2.1%2Fmaster%2Fimage-to-video") => Reply::json(200, json!({
                    "paths": {"/fal-ai/kling-video/v2.1/master/image-to-video": {"post": {"requestBody": {"content": {"application/json": {"schema": {"$ref": "#/components/schemas/Input"}}}}}}},
                    "components": {"schemas": {"Input": {"properties": {"prompt": {"type": "string"}, "image_url": {"type": "string"}, "duration": {"enum": ["5", "10"]}, "aspect_ratio": {"enum": ["16:9", "9:16"]}}}}}
                })),
                ("POST", "/fal-ai/kling-video/v2.1/master/image-to-video") => Reply::json(200, json!({"request_id": "r1", "response_url": format!("http://{host}/fal-ai/kling-video/requests/r1")})),
                ("GET", "/fal-ai/kling-video/requests/r1/status") => Reply::json(200, json!({"status": "COMPLETED"})),
                ("GET", "/fal-ai/kling-video/requests/r1") => Reply::json(200, json!({"video": {"url": format!("http://{host}/file/v.mp4")}})),
                ("GET", "/file/v.mp4") => Reply::bytes(200, "VIDEO"),
                _ => Reply::bytes(404, "{}"),
            }
        })
        .await;

        *SCHEMA_URL_OVERRIDE.lock().unwrap() = Some(format!("{}/openapi?endpoint_id=", mock.base));

        let mut request = VideoRequest { duration: 10, ..Default::default() };
        request.image.prompt = "wave".into();
        request.image.ratio = "9:16".into();
        request.image.references = vec![b"\x89PNG\r\n\x1a\n".to_vec()];

        let result = channel(&mock.base).fal_video(&Ctx::default(), &request).await.unwrap();

        *SCHEMA_URL_OVERRIDE.lock().unwrap() = None;

        assert_eq!(result.data, b"VIDEO");

        let submit = mock.requests().into_iter().find(|item| item.method == "POST").unwrap();
        assert_eq!(
            submit.json(),
            json!({"prompt": "wave", "image_url": "data:image/png;base64,iVBORw0KGgo=", "duration": "10", "aspect_ratio": "9:16"})
        );
    }

    #[tokio::test]
    async fn await_reports_failures_and_unknown_states() {
        super::super::testing::fast_waits();

        let mock = serve(|request| match request.path.as_str() {
            "/a/b/requests/bad/status" => Reply::json(200, json!({"status": "COMPLETED", "error": "boom"})),
            "/a/b/requests/odd/status" => Reply::json(200, json!({"status": "WEIRD"})),
            "/a/b/requests/none/status" => Reply::json(200, json!({"status": "COMPLETED"})),
            "/a/b/requests/none" => Reply::json(200, json!({"video": {}})),
            _ => Reply::bytes(404, "{}"),
        })
        .await;

        let channel = channel(&mock.base);
        let task = |id: &str| Task { id: id.into(), path: format!("/a/b/requests/{id}"), ..Default::default() };

        assert!(channel.fal_await(&task("bad")).await.unwrap_err().to_string().contains("boom"));
        assert_eq!(channel.fal_await(&task("odd")).await.unwrap_err().to_string(), "上游返回了未知的任务状态 WEIRD");
        assert_eq!(channel.fal_await(&task("none")).await.unwrap_err().to_string(), NO_VIDEO);

        let wrong = Task { id: "x".into(), path: "/a/b/requests/y".into(), ..Default::default() };
        assert_eq!(channel.fal_await(&wrong).await.unwrap_err().to_string(), "上游任务的查询路径无效：\"/a/b/requests/y\"");
    }
}
