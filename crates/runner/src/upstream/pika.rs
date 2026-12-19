//! Pika：按 API ID 提交视频任务，输入按目录接口给出的输入 Schema 填写，参考图先经上传接口换成地址

use std::collections::BTreeMap;

use reqwest::{
    Method,
    header::{CONTENT_TYPE, HeaderName, HeaderValue},
};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Channel, Ctx, Error, Result, TaskResult, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, media_type},
    schema_input::{ModelInputSchema, SchemaField, nullable, schema_input},
    task::{decode_task_id, new_task},
};

impl Channel {
    /// 按 Pika API 生成视频：`POST /v1/media/<API ID>` 以顶层 JSON 提交输入，输入按目录接口给出的输入 Schema 填写，
    /// 参考图先经 `POST /v1/media/uploads` 上传后用返回的地址；受理后轮询 `GET /v1/media/jobs/<任务>`。文生与图生是不同的 API ID
    pub(crate) async fn pika_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let api = self.model.trim_matches('/');

        if !api.contains('/') {
            return Err(Error::msg("pika 的模型 ID 应为 API ID，如 pika/pika-2.5/text-to-video"));
        }

        let schema = self.pika_schema(api).await;
        let input = schema_input(&schema, request, "image", async |data| self.pika_upload(data).await).await?;

        let body = self.json_post(&format!("/v1/media/{api}"), &Value::Object(input)).await?;

        let id = decode_task_id(&body, "id")?;
        let task = new_task(&id, "/v1/media/jobs/%s")?;
        let task = self.submitted(ctx, task);

        self.collect_video(ctx, &task).await
    }

    /// 读取 API 的输入 Schema（目录接口不需要凭证），读不到时返回空的 Schema
    async fn pika_schema(&self, api: &str) -> ModelInputSchema {
        let Ok(body) = self.json_get(&format!("/catalog/apis/{api}?expand=inputs")).await else { return ModelInputSchema::default() };

        parse_pika_schema(&body)
    }

    /// 上传参考图：先申请上传地址，再按返回的方法与请求头原样上传，返回文件的地址
    async fn pika_upload(&self, data: &[u8]) -> Result<String> {
        let (content_type, _) = media_type(data);

        let body = self.json_post("/v1/media/uploads", &json!({"content_type": content_type, "size_bytes": data.len()})).await?;

        #[derive(Deserialize)]
        struct Upload {
            #[serde(default, deserialize_with = "nullable")]
            upload_url: String,
            #[serde(default, deserialize_with = "nullable")]
            url: String,
            #[serde(default, deserialize_with = "nullable")]
            method: String,
            #[serde(default, deserialize_with = "nullable")]
            headers: BTreeMap<String, String>,
        }

        let upload: Upload = serde_json::from_slice(&body)?;

        if upload.upload_url.is_empty() || upload.url.is_empty() {
            return Err(Error::msg("上游没有返回上传地址"));
        }

        let method = if upload.method.is_empty() {
            Method::PUT
        } else {
            Method::from_bytes(upload.method.as_bytes()).map_err(|error| Error::msg(error.to_string()))?
        };
        let mut builder = client().request(method, &upload.upload_url).body(data.to_vec());
        let mut has_content_type = false;

        // `Content-Type` 与 `Content-Length` 在签名内，须与申请时一致；长度由请求体决定
        for (name, value) in &upload.headers {
            if name.eq_ignore_ascii_case("Content-Length") {
                continue;
            }

            let header = HeaderName::from_bytes(name.as_bytes()).map_err(|error| Error::msg(error.to_string()))?;
            let value = HeaderValue::from_str(value).map_err(|error| Error::msg(error.to_string()))?;

            has_content_type |= header == CONTENT_TYPE;
            builder = builder.header(header, value);
        }

        if !has_content_type {
            builder = builder.header(CONTENT_TYPE, content_type);
        }

        // 上传地址是预签名的，不带渠道凭证
        Channel::default().send(builder, MAX_MODELS_RESPONSE).await?;

        Ok(upload.url)
    }
}

/// 从目录接口的响应中取出输入 Schema，没有字段或解析失败时为空的 Schema
fn parse_pika_schema(body: &[u8]) -> ModelInputSchema {
    #[derive(Deserialize)]
    struct Catalog {
        #[serde(default, deserialize_with = "nullable")]
        input_schema: Input,
    }

    #[derive(Default, Deserialize)]
    struct Input {
        #[serde(default, deserialize_with = "nullable")]
        properties: BTreeMap<String, SchemaField>,
        #[serde(default, rename = "$defs")]
        defs: Option<BTreeMap<String, SchemaField>>,
        #[serde(default)]
        definitions: Option<BTreeMap<String, SchemaField>>,
    }

    let Ok(catalog) = serde_json::from_slice::<Catalog>(body) else { return ModelInputSchema::default() };
    let input = catalog.input_schema;

    ModelInputSchema::new(input.properties, input.defs.or(input.definitions).unwrap_or_default())
}

/// 解析任务的状态：`completed` 时视频地址在 `output.video.url`，`failed` 时带 `error` 的 `code` 与 `message`
pub(crate) fn decode_pika_task(body: &[u8]) -> Result<TaskResult> {
    #[derive(Deserialize)]
    struct Job {
        #[serde(default, deserialize_with = "nullable")]
        status: String,
        #[serde(default, deserialize_with = "nullable")]
        output: Output,
        #[serde(default, deserialize_with = "nullable")]
        error: Failure,
    }

    #[derive(Default, Deserialize)]
    struct Output {
        #[serde(default, deserialize_with = "nullable")]
        video: Video,
    }

    #[derive(Default, Deserialize)]
    struct Video {
        #[serde(default, deserialize_with = "nullable")]
        url: String,
    }

    #[derive(Default, Deserialize)]
    struct Failure {
        #[serde(default, deserialize_with = "nullable")]
        code: String,
        #[serde(default, deserialize_with = "nullable")]
        message: String,
    }

    let job: Job = serde_json::from_slice(body)?;

    Ok(TaskResult { status: job.status, address: job.output.video.url, code: job.error.code, reason: job.error.message })
}

#[cfg(test)]
mod tests {
    use super::super::testing::{Reply, serve};
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "pika".into(),
            kind: "video".into(),
            base_url: base.into(),
            model: "pika/pika-2.5/image-to-video".into(),
            ..Default::default()
        }
    }

    #[test]
    fn decodes_job_states() {
        let done = decode_pika_task(br#"{"status":"completed","output":{"video":{"url":"https://x/v.mp4"}}}"#).unwrap();
        assert_eq!((done.status.as_str(), done.address.as_str()), ("completed", "https://x/v.mp4"));

        let failed =
            decode_pika_task(br#"{"status":"failed","output":null,"error":{"code":"content_policy","message":"blocked"}}"#).unwrap();
        assert_eq!((failed.code.as_str(), failed.reason.as_str()), ("content_policy", "blocked"));

        assert!(decode_pika_task(b"nope").is_err());
    }

    #[test]
    fn catalog_schema_prefers_defs() {
        let schema = parse_pika_schema(br##"{"input_schema":{"properties":{"duration":{"$ref":"#/$defs/Seconds"}},"$defs":{"Seconds":{"enum":[5,10]}},"definitions":{}}}"##);
        assert_eq!(schema.enum_len("duration"), Some(2));

        assert_eq!(parse_pika_schema(br#"{"input_schema":{"properties":{}}}"#).enum_len("duration"), None);
        assert_eq!(parse_pika_schema(b"[]").enum_len("duration"), None);
    }

    #[tokio::test]
    async fn rejects_model_ids_without_an_api() {
        let mut channel = channel("http://127.0.0.1:1");
        channel.model = "pika".into();

        let error = channel.pika_video(&Ctx::default(), &VideoRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "pika 的模型 ID 应为 API ID，如 pika/pika-2.5/text-to-video");
    }

    #[tokio::test]
    async fn generates_a_video_through_upload_and_polling() {
        super::super::testing::fast_waits();

        let mock = serve(|request| {
            let base = request.headers["host"].clone();

            match (request.method.as_str(), request.path.as_str()) {
                ("GET", "/catalog/apis/pika/pika-2.5/image-to-video?expand=inputs") => Reply::json(200, json!({"input_schema": {"properties": {"image": {"type": "string"}, "duration": {"enum": [5, 10]}, "resolution": {"enum": ["720p", "1080p"]}}}})),
                ("POST", "/v1/media/uploads") => Reply::json(200, json!({"upload_url": format!("http://{base}/put/file"), "url": "https://cdn.example/file.png", "headers": {"Content-Type": "image/png", "Content-Length": "999", "X-Amz": "sig"}})),
                ("PUT", "/put/file") => Reply::bytes(200, ""),
                ("POST", "/v1/media/pika/pika-2.5/image-to-video") => Reply::json(200, json!({"id": "job/1"})),
                ("GET", "/v1/media/jobs/job%2F1") => Reply::json(200, json!({"status": "completed", "output": {"video": {"url": format!("http://{base}/file/v.mp4")}}})),
                ("GET", "/file/v.mp4") => Reply::bytes(200, "VIDEO"),
                _ => Reply::bytes(404, "{}"),
            }
        })
        .await;

        let mut request = VideoRequest { duration: 5, ..Default::default() };
        request.image.prompt = "wave".into();
        request.image.resolution = "1080P".into();
        request.image.references = vec![PNG.to_vec()];

        let submitted = std::sync::Arc::new(std::sync::Mutex::new(None));
        let record = submitted.clone();
        let ctx = Ctx::default().on_submitted(move |task| {
            *record.lock().unwrap() = Some(task);
            true
        });

        let result = channel(&mock.base).pika_video(&ctx, &request).await.unwrap();

        assert_eq!(result.data, b"VIDEO");
        assert_eq!(submitted.lock().unwrap().as_ref().unwrap().path, "/v1/media/jobs/job%2F1");

        let requests = mock.requests();
        let upload = requests.iter().find(|item| item.path == "/v1/media/uploads").unwrap();
        assert_eq!(upload.json(), json!({"content_type": "image/png", "size_bytes": PNG.len()}));

        let put = requests.iter().find(|item| item.method == "PUT").unwrap();
        assert_eq!(put.body, PNG);
        assert_eq!(put.headers["x-amz"], "sig");
        assert_eq!(put.headers["content-type"], "image/png");
        assert_eq!(put.headers["content-length"], PNG.len().to_string());

        let submit = requests.iter().find(|item| item.path == "/v1/media/pika/pika-2.5/image-to-video").unwrap();
        assert_eq!(submit.json(), json!({"prompt": "wave", "image": "https://cdn.example/file.png", "duration": 5, "resolution": "1080p"}));
    }
}
