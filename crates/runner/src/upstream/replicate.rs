//! Replicate：预测接口生成视频，输入按模型版本的输入 Schema 填写，较大的参考图先经 Files API 上传

use std::collections::BTreeMap;

use reqwest::multipart;
use serde::Deserialize;
use serde_json::{Map, Value};

use super::{
    Channel, Ctx, Error, Result, TaskResult, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, data_url, go_sprint, media_type},
    schema_input::{ModelInputSchema, nullable, schema_input},
    task::{decode_task_id, new_task},
};

/// 参考图以 data URL 直接提交的大小上限，更大的先经 Files API 上传
const INLINE_LIMIT: usize = 256 << 10;

impl Channel {
    /// 按 Replicate 的预测接口生成视频：模型 ID 为 `owner/name` 时调用官方模型的最新版本，`owner/name:version` 时调用指定版本；
    /// 输入按模型的输入 Schema 填写，受理后轮询 `GET /predictions/<任务>`
    pub(crate) async fn replicate_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let (name, version) = self.model.split_once(':').unwrap_or((&self.model, ""));

        if name.matches('/').count() != 1 {
            return Err(Error::msg("模型 ID 应为 owner/name 或 owner/name:version"));
        }

        let schema = self.replicate_schema(name, version).await;
        let input = schema_input(&schema, request, "image", async |data| self.replicate_file(data).await).await?;

        let mut payload = Map::new();
        payload.insert("input".to_owned(), Value::Object(input));

        let path = if version.is_empty() {
            format!("/models/{name}/predictions")
        } else {
            payload.insert("version".to_owned(), Value::String(version.to_owned()));
            "/predictions".to_owned()
        };

        let body = self.json_post(&path, &Value::Object(payload)).await?;

        let id = decode_task_id(&body, "id")?;
        let task = new_task(&id, "/predictions/%s")?;
        let task = self.submitted(ctx, task);

        self.collect_video(ctx, &task).await
    }

    /// 读取模型版本的输入 Schema，读不到时返回空的 Schema，按常见的字段名填写
    async fn replicate_schema(&self, name: &str, version: &str) -> ModelInputSchema {
        let path = if version.is_empty() { format!("/models/{name}") } else { format!("/models/{name}/versions/{version}") };

        let Ok(body) = self.json_get(&path).await else { return ModelInputSchema::default() };

        parse_replicate_schema(&body)
    }

    /// 把参考图转为预测的文件输入：不超过 `INLINE_LIMIT` 的用 data URL，更大的经 `POST /files` 上传后用返回的地址
    async fn replicate_file(&self, data: &[u8]) -> Result<String> {
        if data.len() <= INLINE_LIMIT {
            return Ok(data_url(data));
        }

        let (content_type, extension) = media_type(data);
        let part = multipart::Part::bytes(data.to_vec())
            .file_name(format!("reference{extension}"))
            .mime_str(&content_type)
            .map_err(|error| Error::msg(error.to_string()))?;
        let form = multipart::Form::new().part("content", part);

        let body = self.send(client().post(self.endpoint("/files")).multipart(form), MAX_MODELS_RESPONSE).await?;

        #[derive(Deserialize)]
        struct File {
            #[serde(default, deserialize_with = "nullable")]
            urls: Urls,
        }

        #[derive(Default, Deserialize)]
        struct Urls {
            #[serde(default, deserialize_with = "nullable")]
            get: String,
        }

        let file: File = serde_json::from_slice(&body)?;

        if file.urls.get.is_empty() {
            return Err(Error::msg("上游没有返回上传文件的地址"));
        }

        Ok(file.urls.get)
    }
}

/// 从模型或版本的响应中取出输入 Schema：读模型时 Schema 在最新版本上，读指定版本时在版本上
fn parse_replicate_schema(body: &[u8]) -> ModelInputSchema {
    #[derive(Deserialize)]
    struct Response {
        #[serde(default)]
        openapi_schema: Option<OpenApi>,
        #[serde(default)]
        latest_version: Option<Latest>,
    }

    #[derive(Deserialize)]
    struct Latest {
        #[serde(default)]
        openapi_schema: Option<OpenApi>,
    }

    #[derive(Deserialize)]
    struct OpenApi {
        #[serde(default, deserialize_with = "nullable")]
        components: Components,
    }

    #[derive(Default, Deserialize)]
    struct Components {
        #[serde(default, deserialize_with = "nullable")]
        schemas: BTreeMap<String, Value>,
    }

    let Ok(response) = serde_json::from_slice::<Response>(body) else { return ModelInputSchema::default() };

    let document = match response.latest_version {
        Some(latest) => latest.openapi_schema,
        None => response.openapi_schema,
    };

    let Some(document) = document else { return ModelInputSchema::default() };

    ModelInputSchema::from_openapi(&document.components.schemas, "Input")
}

/// 解析预测的状态：视频模型的 `output` 是文件地址或地址数组，取第一个
pub(crate) fn decode_replicate_task(body: &[u8]) -> Result<TaskResult> {
    #[derive(Deserialize)]
    struct Prediction {
        #[serde(default, deserialize_with = "nullable")]
        status: String,
        #[serde(default)]
        output: Value,
        #[serde(default)]
        error: Value,
    }

    let prediction: Prediction = serde_json::from_slice(body)?;
    let mut result = TaskResult { status: prediction.status, ..Default::default() };

    if !prediction.error.is_null() {
        result.reason = go_sprint(&prediction.error);
    }

    match &prediction.output {
        Value::Array(items) => result.address = items.first().and_then(Value::as_str).unwrap_or_default().to_owned(),
        Value::String(single) => result.address = single.clone(),
        _ => {}
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::testing::{Reply, serve};
    use super::*;

    fn channel(base: &str, model: &str) -> Channel {
        Channel { provider: "replicate".into(), kind: "video".into(), base_url: base.into(), model: model.into(), ..Default::default() }
    }

    #[test]
    fn decodes_predictions() {
        let list = decode_replicate_task(br#"{"status":"succeeded","output":["https://x/a.mp4","https://x/b.mp4"]}"#).unwrap();
        assert_eq!((list.status.as_str(), list.address.as_str()), ("succeeded", "https://x/a.mp4"));

        assert_eq!(decode_replicate_task(br#"{"status":"succeeded","output":"https://x/a.mp4"}"#).unwrap().address, "https://x/a.mp4");

        let failed = decode_replicate_task(br#"{"status":"failed","output":null,"error":"NSFW content detected"}"#).unwrap();
        assert_eq!((failed.address.as_str(), failed.reason.as_str()), ("", "NSFW content detected"));

        // 数组里不是字符串的元素按空串处理，与 Go 的解码一致
        assert_eq!(decode_replicate_task(br#"{"status":"succeeded","output":[1,"a"]}"#).unwrap().address, "");
        assert_eq!(decode_replicate_task(br#"{"status":"starting"}"#).unwrap().address, "");
        assert!(decode_replicate_task(b"nope").is_err());
    }

    #[test]
    fn schema_comes_from_the_latest_version_first() {
        let model = json!({"latest_version": {"openapi_schema": {"components": {"schemas": {"Input": {"properties": {"duration": {"enum": [5, 10]}}}}}}}});
        assert_eq!(parse_replicate_schema(model.to_string().as_bytes()).enum_len("duration"), Some(2));

        let version = json!({"openapi_schema": {"components": {"schemas": {"Input": {"properties": {"duration": {"enum": [5]}}}}}}});
        assert_eq!(parse_replicate_schema(version.to_string().as_bytes()).enum_len("duration"), Some(1));

        // 有最新版本但没有 Schema 时不退回外层
        let neither = json!({"openapi_schema": {"components": {"schemas": {"Input": {"properties": {"duration": {"enum": [5]}}}}}}, "latest_version": {}});
        assert_eq!(parse_replicate_schema(neither.to_string().as_bytes()).enum_len("duration"), None);
    }

    #[tokio::test]
    async fn rejects_malformed_model_ids() {
        for model in ["flux", "a/b/c", "a/b/c:v"] {
            let error = channel("http://127.0.0.1:1", model).replicate_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();
            assert_eq!(error.to_string(), "模型 ID 应为 owner/name 或 owner/name:version");
        }
    }

    #[tokio::test]
    async fn official_model_uses_the_model_path() {
        super::super::testing::fast_waits();

        let mock = serve(|request| {
            let host = request.headers["host"].clone();

            match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/models/acme/clip") => Reply::json(200, json!({"latest_version": {"openapi_schema": {"components": {"schemas": {"Input": {"properties": {"prompt": {"type": "string"}, "duration": {"enum": [5, 10]}}}}}}}})),
                ("POST", "/models/acme/clip/predictions") => Reply::json(201, json!({"id": "p1"})),
                ("GET", "/predictions/p1") => Reply::json(200, json!({"status": "succeeded", "output": format!("http://{host}/file/v.mp4")})),
                ("GET", "/file/v.mp4") => Reply::bytes(200, "VIDEO"),
                _ => Reply::bytes(404, "{}"),
            }
        })
        .await;

        let mut request = VideoRequest { duration: 5, sound: true, ..Default::default() };
        request.image.prompt = "wave".into();

        let result = channel(&mock.base, "acme/clip").replicate_video(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"VIDEO");

        let submit = mock.requests().into_iter().find(|item| item.method == "POST").unwrap();
        assert_eq!(submit.json(), json!({"input": {"prompt": "wave", "duration": 5}}));
    }

    #[tokio::test]
    async fn pinned_version_uploads_large_references() {
        super::super::testing::fast_waits();

        let mock = serve(|request| {
            let host = request.headers["host"].clone();

            match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/models/acme/clip/versions/abc") => Reply::json(
                    200,
                    json!({"openapi_schema": {"components": {"schemas": {"Input": {"properties": {"start_image": {"type": "string"}}}}}}}),
                ),
                ("POST", "/files") => Reply::json(201, json!({"urls": {"get": "https://api.example/files/f1"}})),
                ("POST", "/predictions") => Reply::json(201, json!({"id": "p2"})),
                ("GET", "/predictions/p2") => {
                    Reply::json(200, json!({"status": "succeeded", "output": [format!("http://{host}/file/v.mp4")]}))
                }
                ("GET", "/file/v.mp4") => Reply::bytes(200, "VIDEO"),
                _ => Reply::bytes(404, "{}"),
            }
        })
        .await;

        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(INLINE_LIMIT + 1, 0);

        let mut request = VideoRequest::default();
        request.image.prompt = "wave".into();
        request.image.references = vec![big];

        channel(&mock.base, "acme/clip:abc").replicate_video(&Ctx::default(), &request).await.unwrap();

        let requests = mock.requests();

        let files = requests.iter().find(|item| item.path == "/files").unwrap();
        assert!(files.headers["content-type"].starts_with("multipart/form-data; boundary="));
        assert!(files.text().contains(r#"name="content"; filename="reference.png""#));

        let submit = requests.iter().find(|item| item.path == "/predictions").unwrap();
        assert_eq!(submit.json(), json!({"input": {"prompt": "wave", "start_image": "https://api.example/files/f1"}, "version": "abc"}));
    }

    #[tokio::test]
    async fn small_references_are_inlined() {
        let channel = channel("http://127.0.0.1:1", "a/b");

        assert_eq!(channel.replicate_file(b"\x89PNG\r\n\x1a\n").await.unwrap(), "data:image/png;base64,iVBORw0KGgo=");
    }
}
