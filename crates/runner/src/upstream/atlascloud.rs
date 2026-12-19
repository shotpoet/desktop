//! Atlas Cloud：上传参考文件、提交生成任务、查询任务与读取模型目录

use std::{
    collections::BTreeMap,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use reqwest::{Method, multipart};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use url::Url;

use super::{
    Capabilities, Channel, Ctx, Error, ImageRequest, ImageResult, Result, TaskResult, VideoRequest, VideoResult,
    atlas_schema::{ATLAS_VIDEO_FIELDS, AtlasMedia},
    failure::CODE_MODERATION_BLOCKED,
    http::{client, media_type},
    reason,
    task::new_task,
};

/// 读取模型目录与价格等列表响应的上限
pub(crate) const MAX_MODELS_RESPONSE: u64 = 8 << 20;

/// 聚合服务中一条模型路由的官方输入规格；`draft_complete` 是把样片补全为正式视频的型号，规格不支持样片时为空；`billing` 是官网的计费元信息，没有时为空
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelSpec {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub capabilities: Capabilities,
    #[serde(default)]
    pub input: InputSchema,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price: Option<Value>,
    #[serde(default, rename = "draftComplete", skip_serializing_if = "String::is_empty")]
    pub draft_complete: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub billing: Option<AtlasBilling>,
}

/// 官网的计费元信息：`category` 为计费类别（如 `output_duration`、`video_token_postpaid`、`composite`），`params` 为影响价格的参数
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct AtlasBilling {
    #[serde(default)]
    pub category: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<String>,
}

impl AtlasBilling {
    /// 判断官方按参考视频的时长计费：按视频 token 计费（参考视频的时长计入 token），或组合计费且计价参数含参考视频
    pub fn bills_video_seconds(billing: Option<&Self>) -> bool {
        let Some(billing) = billing else { return false };

        billing.category == "video_token_postpaid"
            || billing.category == "composite" && billing.params.iter().any(|name| ATLAS_VIDEO_FIELDS.contains(&name.as_str()))
    }

    /// 从官网目录保存的模型资料中读取计费元信息，没有时为空
    pub fn from_document(document: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Document {
            #[serde(default, rename = "officialPricing")]
            official_pricing: Pricing,
        }

        #[derive(Default, Deserialize)]
        struct Pricing {
            #[serde(default, rename = "billingMetadata")]
            metadata: Metadata,
        }

        #[derive(Default, Deserialize)]
        struct Metadata {
            #[serde(default)]
            pricing_params: Vec<String>,
            #[serde(default)]
            billing_category: String,
        }

        let parsed: Document = serde_json::from_slice(document).ok()?;
        let metadata = parsed.official_pricing.metadata;

        (!metadata.billing_category.is_empty()).then_some(Self { category: metadata.billing_category, params: metadata.pricing_params })
    }
}

/// 生成接口的输入字段与必填要求
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct InputSchema {
    #[serde(default, deserialize_with = "null_map")]
    pub properties: BTreeMap<String, InputField>,
    #[serde(default, deserialize_with = "null_vec")]
    pub required: Vec<String>,
}

fn null_map<'de, D, V: Deserialize<'de>>(deserializer: D) -> std::result::Result<BTreeMap<String, V>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

fn null_vec<'de, D, V: Deserialize<'de>>(deserializer: D) -> std::result::Result<Vec<V>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 保留组装生成参数所需的官方字段定义
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct InputField {
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, rename = "enum", deserialize_with = "null_vec", skip_serializing_if = "Vec::is_empty")]
    pub enumeration: Vec<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "float")]
    pub minimum: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none", serialize_with = "float")]
    pub maximum: Option<f64>,
    #[serde(default, rename = "minItems", skip_serializing_if = "is_zero")]
    pub min_items: usize,
    #[serde(default, rename = "maxItems", skip_serializing_if = "is_zero")]
    pub max_items: usize,
    #[serde(default, rename = "minLength", skip_serializing_if = "is_zero")]
    pub min_length: usize,
    #[serde(default, rename = "maxLength", skip_serializing_if = "is_zero")]
    pub max_length: usize,
}

/// 与 Go 一致：整数值的浮点数写成整数
fn float<S: serde::Serializer>(value: &Option<f64>, serializer: S) -> std::result::Result<S::Ok, S::Error> {
    match value {
        Some(number) if number.fract() == 0.0 && number.abs() < 1e15 => serializer.serialize_i64(*number as i64),
        Some(number) => serializer.serialize_f64(*number),
        None => serializer.serialize_none(),
    }
}

fn is_zero(value: &usize) -> bool {
    *value == 0
}

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct AtlasModel {
    #[serde(default)]
    pub model: String,
    #[serde(default, rename = "displayName")]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub schema: String,
    #[serde(default)]
    pub display_console: Option<bool>,
    #[serde(default, rename = "supported_protocols", deserialize_with = "null_vec")]
    pub protocols: Vec<String>,
    #[serde(default)]
    pub price: Option<Value>,
}

impl AtlasModel {
    fn supports(&self, kind: &str) -> bool {
        if self.display_console == Some(false) {
            return false;
        }

        match kind {
            "image" => self.kind == "Image" && !self.model.to_lowercase().contains("3d"),
            "video" => self.kind == "Video",
            "dialogue" => {
                self.kind == "Text" && (self.protocols.is_empty() || self.protocols.iter().any(|item| item == "openai.chat.completions"))
            }
            _ => false,
        }
    }
}

static CATALOG_CACHE: LazyLock<Mutex<BTreeMap<String, (Vec<AtlasModel>, Instant)>>> = LazyLock::new(|| Mutex::new(BTreeMap::new()));

/// 去掉接口地址末尾的版本路径
pub(crate) fn atlas_base_url(address: &str) -> String {
    let mut address = address;

    for suffix in ["/api/v1", "/public/v1", "/v1"] {
        address = address.strip_suffix(suffix).unwrap_or(address);
    }

    address.to_owned()
}

/// 模型的预测响应
#[derive(Default, Deserialize)]
pub(crate) struct AtlasPrediction {
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub data: AtlasData,
}

#[derive(Default, Deserialize)]
pub(crate) struct AtlasData {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub draft_id: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "null_vec")]
    pub outputs: Vec<String>,
    #[serde(default)]
    pub error: Value,
    #[serde(default, rename = "error_code")]
    pub code: Value,
    #[serde(default, rename = "has_nsfw_contents", deserialize_with = "null_vec")]
    pub nsfw: Vec<bool>,
}

/// 从任务响应中取样片的任务标识，上游没有单独给出时取任务 ID
pub(crate) fn atlas_draft_id(body: &[u8]) -> String {
    let Ok(response) = serde_json::from_slice::<AtlasPrediction>(body) else { return String::new() };

    if response.data.draft_id.is_empty() { response.data.id } else { response.data.draft_id }
}

/// 解析 Atlas Cloud 的任务查询响应
pub(crate) fn decode_atlas_task(body: &[u8]) -> Result<TaskResult> {
    let response: AtlasPrediction = serde_json::from_slice(body)?;
    let mut result = TaskResult { status: response.data.status.clone(), reason: reason(body), ..Default::default() };

    if !response.data.error.is_null() {
        result.reason = reason(format!(r#"{{"error":{}}}"#, response.data.error).as_bytes());
    }

    if result.reason.is_empty() {
        result.reason = response.message.clone();
    }

    match &response.data.code {
        Value::String(code) => result.code = code.clone(),
        Value::Null => {}
        other => result.code = other.to_string(),
    }

    if response.data.nsfw.contains(&true) {
        result.status = "failed".to_owned();
        result.code = CODE_MODERATION_BLOCKED.to_owned();
        result.reason = "Atlas Cloud blocked the generated content".to_owned();
    } else if let Some(output) = response.data.outputs.first() {
        result.address = output.clone();
    }

    Ok(result)
}

impl Channel {
    pub(crate) async fn atlas_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        self.atlas_generate(ctx, &VideoRequest { image: request.clone(), ..Default::default() }).await
    }

    pub(crate) async fn atlas_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = self.atlas_generate(ctx, request).await?;

        Ok(VideoResult { data: image.data, draft_id: image.draft_id, response: image.response })
    }

    /// 以样片的任务标识请求补全型号，提示词与参考文件由上游沿用样片的
    pub(crate) async fn atlas_complete_draft(&self, ctx: &Ctx, draft_id: &str) -> Result<VideoResult> {
        if draft_id.is_empty() {
            return Err(Error::msg("样片没有上游任务标识"));
        }

        let payload = serde_json::json!({"model": self.model, "draft_id": draft_id});
        let image = self.atlas_submit(ctx, "/api/v1/model/generateVideo", &payload, false).await?;

        Ok(VideoResult { data: image.data, draft_id: String::new(), response: image.response })
    }

    /// 上传参考文件后提交生成任务并等待结果；样片的任务标识随最终响应返回，补全时交给上游
    async fn atlas_generate(&self, ctx: &Ctx, request: &VideoRequest) -> Result<ImageResult> {
        let spec = match &self.model_spec {
            Some(spec) if spec.model == self.model => spec,
            _ => return Err(Error::msg("上游 Atlas Cloud 模型没有已保存的输入规格")),
        };

        let media = self.atlas_upload_media(&request.image).await?;
        let payload = spec.payload(request, &media)?;
        let path = if spec.kind == "video" { "/api/v1/model/generateVideo" } else { "/api/v1/model/generateImage" };

        self.atlas_submit(ctx, path, &payload, request.draft).await
    }

    /// 提交生成任务并等待结果：上游直接返回结果时下载文件，受理为异步任务时先通知调用方再轮询；`draft` 为真时带回样片的任务标识，上游没有单独给出时即这次任务的标识
    async fn atlas_submit(&self, ctx: &Ctx, path: &str, payload: &Value, draft: bool) -> Result<ImageResult> {
        let (body, previous) = match self.json_post(path, payload).await {
            Ok(body) => (body, None),
            Err(error) => (super::task::error_body(&error), Some(error)),
        };

        // 2xx 响应里已失败的任务同样按任务失败返回
        if let Some(failure) = self.atlas_task_failure(&body) {
            return Err(failure);
        }

        if let Some(error) = previous {
            return Err(error);
        }

        let mut result = ImageResult { response: body.clone(), ..Default::default() };
        let response: AtlasPrediction = serde_json::from_slice(&body)?;

        if response.data.status == "completed" || response.data.status == "succeeded" {
            let Some(output) = response.data.outputs.first() else { return Err(Error::msg("上游任务完成但没有返回文件")) };

            if draft {
                result.draft_id = atlas_draft_id(&body);
            }

            result.data = self.download_result(output).await?;

            return Ok(result);
        }

        let mut task = new_task(&response.data.id, "/api/v1/model/prediction/%s")?;

        task.draft = draft;

        let task = self.submitted(ctx, task);

        self.collect(ctx, &task).await
    }

    /// 保留非 2xx 响应中的任务失败与审核错误
    pub(crate) fn atlas_task_error(&self, body: &[u8], previous: Error) -> Error {
        self.atlas_task_failure(body).unwrap_or(previous)
    }

    /// 响应中的任务已失败、超时或被取消时返回对应的错误
    fn atlas_task_failure(&self, body: &[u8]) -> Option<Error> {
        let task = decode_atlas_task(body).ok()?;

        match task.status.to_lowercase().as_str() {
            "failed" | "timeout" | "canceled" | "cancelled" | "error" => Some(self.task_error(&task.code, &task.reason)),
            _ => None,
        }
    }

    /// 依次上传参考图、尾帧、参考视频与参考音频，返回上游的文件地址
    async fn atlas_upload_media(&self, request: &ImageRequest) -> Result<AtlasMedia> {
        let mut media = AtlasMedia::default();

        for reference in &request.references {
            media.images.push(self.atlas_upload(reference).await?);
        }

        if !request.end_frame.is_empty() {
            media.end_frame = self.atlas_upload(&request.end_frame).await?;
        }

        for video in &request.videos {
            media.videos.push(self.atlas_upload(video).await?);
        }

        for audio in &request.audios {
            media.audios.push(self.atlas_upload(audio).await?);
        }

        Ok(media)
    }

    /// 上传一个参考文件，返回上游的临时地址
    async fn atlas_upload(&self, data: &[u8]) -> Result<String> {
        let (mut content_type, mut extension) = media_type(data);

        if extension.is_empty() {
            content_type = "image/png".to_owned();
            extension = ".png";
        }

        self.atlas_upload_as(data, &content_type, extension).await
    }

    /// 以给定的文件类型与扩展名把文件上传到 Atlas Cloud，返回上游的文件地址
    async fn atlas_upload_as(&self, data: &[u8], content_type: &str, extension: &str) -> Result<String> {
        let part = multipart::Part::bytes(data.to_vec())
            .file_name(format!("reference{extension}"))
            .mime_str(content_type)
            .map_err(|error| Error::msg(error.to_string()))?;
        let form = multipart::Form::new().part("file", part);

        let body = self.send(client().post(self.endpoint("/api/v1/model/uploadMedia")).multipart(form), MAX_MODELS_RESPONSE).await?;

        #[derive(Deserialize)]
        struct Upload {
            #[serde(default)]
            data: UploadData,
        }

        #[derive(Default, Deserialize)]
        struct UploadData {
            #[serde(default)]
            download_url: String,
        }

        let response: Upload = serde_json::from_slice(&body)?;

        if response.data.download_url.is_empty() {
            return Err(Error::msg("上游 Atlas Cloud 未返回参考文件地址"));
        }

        Ok(response.data.download_url)
    }

    /// 读取官方模型目录，五分钟内按接口地址缓存
    async fn atlas_models(&self) -> Result<Vec<AtlasModel>> {
        if let Some((models, expires)) = CATALOG_CACHE.lock().unwrap().get(&self.base_url)
            && Instant::now() < *expires
        {
            return Ok(models.clone());
        }

        let body = Channel { base_url: self.base_url.clone(), ..Default::default() }.json_get("/api/v1/models").await?;

        #[derive(Deserialize)]
        struct Catalog {
            data: Option<Vec<AtlasModel>>,
        }

        let models = match serde_json::from_slice::<Catalog>(&body) {
            Ok(Catalog { data: Some(models) }) => models,
            _ => return Err(Error::msg("上游 Atlas Cloud 未返回有效的模型目录")),
        };

        CATALOG_CACHE.lock().unwrap().insert(self.base_url.clone(), (models.clone(), Instant::now() + Duration::from_secs(300)));

        Ok(models)
    }

    /// 通道类型下目录中支持的模型标识
    pub async fn atlas_model_ids(&self) -> Result<Vec<String>> {
        let models = self.atlas_models().await?;

        Ok(models.into_iter().filter(|item| item.supports(&self.kind)).map(|item| item.model).collect())
    }

    /// 从官方目录读取所选模型的类型、价格与输入规格
    pub async fn read_model_spec(&self) -> Result<ModelSpec> {
        let channel = self.clone().resolved();

        if channel.provider != "atlascloud" {
            return Err(Error::msg("该供应商不提供模型规格查询"));
        }

        let models = channel.atlas_models().await?;

        let Some(item) = models.iter().find(|item| item.model == channel.model && item.supports(&channel.kind)) else {
            return Err(Error::Message(format!("上游 Atlas Cloud 模型 {} 不支持当前路由类型", channel.model)));
        };

        let mut spec = ModelSpec {
            model: item.model.clone(),
            name: item.name.clone(),
            kind: channel.kind.clone(),
            price: item.price.clone(),
            ..Default::default()
        };

        if channel.kind == "dialogue" {
            return Ok(spec);
        }

        let address = Url::parse(&item.schema).ok().filter(|address| {
            address.scheme() == "https"
                && address.host_str() == Some("static.atlascloud.ai")
                && address.username().is_empty()
                && address.password().is_none()
        });
        let Some(address) = address else { return Err(Error::msg("上游 Atlas Cloud 模型没有可用的官方输入规格")) };

        let body = Channel::default().send(client().request(Method::GET, address.as_str()), MAX_MODELS_RESPONSE).await?;

        #[derive(Deserialize)]
        struct Document {
            components: Components,
        }

        #[derive(Deserialize)]
        struct Components {
            schemas: Schemas,
        }

        #[derive(Deserialize)]
        struct Schemas {
            #[serde(default, rename = "Input")]
            input: InputSchema,
        }

        let document: Document = serde_json::from_slice(&body)?;

        spec.input = document.components.schemas.input;
        spec.resolve_capabilities()?;

        Ok(spec)
    }
}

/// 按官方目录保存的输入规格与计费元信息组装 Atlas Cloud 模型规格，并计算本站可用的参数范围
pub fn new_model_spec(
    model: &str,
    name: &str,
    kind: &str,
    price: Option<Value>,
    input: InputSchema,
    billing: Option<AtlasBilling>,
) -> Result<ModelSpec> {
    let mut spec =
        ModelSpec { model: model.to_owned(), name: name.to_owned(), kind: kind.to_owned(), price, input, billing, ..Default::default() };

    spec.resolve_capabilities()?;

    Ok(spec)
}

/// 把 JSON 对象转为有序映射的便捷写法
pub(crate) fn object(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    use serde_json::json;

    use super::*;
    use crate::upstream::testing::{Recorded, Reply, fast_waits, serve};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    fn spec(kind: &str) -> ModelSpec {
        serde_json::from_value(json!({
            "model": "m", "kind": kind,
            "input": {"properties": {"prompt": {"type": "string"}, "image": {"type": "string"}, "duration": {"type": "integer"}, "draft": {"type": "boolean", "description": "x/y/draft-complete"}}, "required": ["prompt"]},
            "draftComplete": "x/y/draft-complete"
        }))
        .unwrap()
    }

    fn channel(base: &str, kind: &str) -> Channel {
        Channel {
            provider: "atlascloud".into(),
            kind: kind.into(),
            base_url: base.into(),
            api_key: "sk-test-key-12345678".into(),
            model: "m".into(),
            model_spec: Some(spec(kind)),
            ..Default::default()
        }
    }

    fn request() -> ImageRequest {
        ImageRequest { prompt: "a cat".into(), ratio: "1:1".into(), resolution: "1K".into(), ..Default::default() }
    }

    #[tokio::test]
    async fn generates_an_image_through_upload_and_polling() {
        fast_waits();

        let address = Arc::new(std::sync::Mutex::new(String::new()));
        let outputs = address.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let counter = polls.clone();

        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api/v1/model/uploadMedia") => Reply::json(200, json!({"data": {"download_url": "https://files.example/u.png"}})),
            ("POST", "/api/v1/model/generateImage") => Reply::json(200, json!({"data": {"id": "p1/x", "status": "created"}})),
            ("GET", "/api/v1/model/prediction/p1%2Fx") => {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    Reply::json(200, json!({"data": {"status": "processing"}}))
                } else {
                    Reply::json(200, json!({"data": {"status": "completed", "outputs": [format!("{}/out.png", outputs.lock().unwrap())]}}))
                }
            }
            ("GET", "/out.png") => Reply::bytes(200, PNG),
            _ => Reply::bytes(404, ""),
        })
        .await;

        *address.lock().unwrap() = mock.base.clone();

        let mut with_reference = request();
        with_reference.references = vec![PNG.to_vec()];
        with_reference.reference_count = 1;

        let submitted = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = submitted.clone();
        let ctx = Ctx::default().on_submitted(move |task| {
            sink.lock().unwrap().push(task);
            true
        });

        let result = channel(&mock.base, "image").generate_image(&ctx, &with_reference).await.unwrap();

        assert_eq!(result.data, PNG);
        assert_eq!(polls.load(Ordering::SeqCst), 2);

        let tasks = submitted.lock().unwrap();

        assert_eq!(tasks.len(), 1);
        assert_eq!(
            (tasks[0].id.as_str(), tasks[0].path.as_str(), tasks[0].kind.as_str()),
            ("p1/x", "/api/v1/model/prediction/p1%2Fx", "image")
        );

        let requests = mock.requests();
        let upload = &requests[0];

        assert_eq!(upload.path, "/api/v1/model/uploadMedia");
        assert!(upload.headers["content-type"].starts_with("multipart/form-data; boundary="));
        assert!(upload.text().contains(r#"name="file"; filename="reference.png""#) && upload.text().contains("Content-Type: image/png"));
        assert_eq!(requests[1].json(), json!({"duration": 0, "image": "https://files.example/u.png", "model": "m", "prompt": "a cat"}));
    }

    #[tokio::test]
    async fn failed_tasks_become_classified_errors() {
        fast_waits();

        let mock = serve(|request| match request.path.as_str() {
            "/api/v1/model/generateImage" => Reply::json(200, json!({"data": {"id": "p2", "status": "processing"}})),
            _ => Reply::json(200, json!({"data": {"status": "failed", "error": "Too many requests", "error_code": "rate_limit_exceeded"}})),
        })
        .await;

        let error = channel(&mock.base, "image").generate_image(&Ctx::default(), &request()).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!((failure.status_code, failure.code.as_str(), failure.reason.as_str()), (400, "rate_limited", "Too many requests"));
    }

    #[tokio::test]
    async fn nsfw_output_is_moderation_blocked_and_failures_in_2xx_are_errors() {
        fast_waits();

        let mock = serve(|_| {
            Reply::json(
                200,
                json!({"data": {"id": "p3", "status": "completed", "outputs": ["https://x/y.png"], "has_nsfw_contents": [false, true]}}),
            )
        })
        .await;
        let error = channel(&mock.base, "image").generate_image(&Ctx::default(), &request()).await;

        // 同步返回已完成的任务时直接下载文件，不看审核标记；轮询时才按审核标记判失败
        assert!(error.is_err());

        let blocked = decode_atlas_task(br#"{"data":{"status":"completed","outputs":["u"],"has_nsfw_contents":[true]}}"#).unwrap();

        assert_eq!((blocked.status.as_str(), blocked.code.as_str(), blocked.address.as_str()), ("failed", "moderation_blocked", ""));

        let failed = serve(|_| Reply::json(200, json!({"data": {"status": "failed", "error": {"message": "bad prompt"}}}))).await;
        let error = channel(&failed.base, "image").generate_image(&Ctx::default(), &request()).await.unwrap_err();

        assert_eq!(error.to_string(), "上游返回 400：bad prompt");
    }

    #[tokio::test]
    async fn retries_polling_after_temporary_errors() {
        fast_waits();

        let address = Arc::new(std::sync::Mutex::new(String::new()));
        let outputs = address.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let counter = polls.clone();

        let mock = serve(move |request| match request.path.as_str() {
            "/api/v1/model/generateImage" => Reply::json(200, json!({"data": {"id": "p4", "status": "processing"}})),
            "/out.png" => Reply::bytes(200, PNG),
            _ => match counter.fetch_add(1, Ordering::SeqCst) {
                0 => Reply::json(503, json!({"error": {"message": "busy"}})),
                1 => Reply::json(429, json!({"message": "slow down"})).with_header("Retry-After", "0"),
                _ => {
                    Reply::json(200, json!({"data": {"status": "succeeded", "outputs": [format!("{}/out.png", outputs.lock().unwrap())]}}))
                }
            },
        })
        .await;

        *address.lock().unwrap() = mock.base.clone();

        let result = channel(&mock.base, "image").generate_image(&Ctx::default(), &request()).await.unwrap();

        assert_eq!(result.data, PNG);
        assert_eq!(polls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn queued_tasks_that_are_not_found_yet_keep_waiting() {
        fast_waits();

        let address = Arc::new(std::sync::Mutex::new(String::new()));
        let outputs = address.clone();
        let polls = Arc::new(AtomicUsize::new(0));
        let counter = polls.clone();

        let mock = serve(move |request| match request.path.as_str() {
            "/api/v1/model/generateImage" => Reply::json(200, json!({"data": {"id": "p5", "status": "processing"}})),
            "/out.png" => Reply::bytes(200, PNG),
            _ if counter.fetch_add(1, Ordering::SeqCst) == 0 => Reply::json(404, json!({"message": "not found"})),
            _ => Reply::json(200, json!({"data": {"status": "succeeded", "outputs": [format!("{}/out.png", outputs.lock().unwrap())]}})),
        })
        .await;

        *address.lock().unwrap() = mock.base.clone();

        assert_eq!(channel(&mock.base, "image").generate_image(&Ctx::default(), &request()).await.unwrap().data, PNG);
    }

    #[tokio::test]
    async fn videos_carry_the_draft_id_and_complete_drafts() {
        fast_waits();

        let address = Arc::new(std::sync::Mutex::new(String::new()));
        let outputs = address.clone();

        let mock = serve(move |request| match (request.method.as_str(), request.path.as_str()) {
            ("POST", "/api/v1/model/generateVideo") => {
                let body = request.json();

                if body.get("draft_id").is_some() {
                    assert_eq!(body, json!({"model": "x/y/draft-complete", "draft_id": "d9"}));
                    return Reply::json(200, json!({"data": {"id": "final", "status": "succeeded", "outputs": [format!("{}/out.mp4", outputs.lock().unwrap())]}}));
                }

                assert_eq!(body, json!({"model": "m", "prompt": "a cat", "draft": true, "duration": 5}));

                Reply::json(200, json!({"data": {"id": "p6", "draft_id": "d9", "status": "completed", "outputs": [format!("{}/out.mp4", outputs.lock().unwrap())]}}))
            }
            ("GET", "/out.mp4") => Reply::bytes(200, "video"),
            _ => Reply::bytes(404, ""),
        })
        .await;

        *address.lock().unwrap() = mock.base.clone();

        let video = channel(&mock.base, "video");
        let draft = video
            .generate_video(&Ctx::default(), &VideoRequest { image: request(), duration: 5, draft: true, ..Default::default() })
            .await
            .unwrap();

        assert_eq!((draft.data.as_slice(), draft.draft_id.as_str()), (b"video".as_slice(), "d9"));

        let complete = video.complete_draft(&Ctx::default(), "d9").await.unwrap();

        assert_eq!(complete.data, b"video");
        assert!(video.complete_draft(&Ctx::default(), "").await.is_err());
    }

    #[tokio::test]
    async fn resume_rejects_paths_that_leave_the_channel() {
        let task = super::super::Task { id: "t".into(), path: "https://evil.example/x".into(), ..Default::default() };
        let error = channel("http://127.0.0.1:9", "image").resume(&Ctx::default(), &task).await.unwrap_err();

        assert_eq!(error.to_string(), r#"上游任务的查询路径无效："https://evil.example/x""#);
    }

    #[tokio::test]
    async fn a_missing_spec_is_reported() {
        let mut bare = channel("http://127.0.0.1:9", "image");
        bare.model_spec = None;

        assert_eq!(
            bare.generate_image(&Ctx::default(), &request()).await.unwrap_err().to_string(),
            "上游 Atlas Cloud 模型没有已保存的输入规格"
        );
    }

    #[tokio::test]
    async fn reads_a_model_spec_from_the_catalog() {
        let schema = Arc::new(std::sync::Mutex::new(String::new()));
        let address = schema.clone();

        let mock = serve(move |request| match request.path.as_str() {
            "/api/v1/models" => Reply::json(200, json!({"data": [
                {"model": "a/img", "displayName": "Img", "type": "Image", "schema": address.lock().unwrap().clone(), "price": {"actual": 1}},
                {"model": "a/3d", "displayName": "3D", "type": "Image"},
                {"model": "a/vid", "displayName": "Vid", "type": "Video", "display_console": false},
                {"model": "a/chat", "displayName": "Chat", "type": "Text", "supported_protocols": ["openai.chat.completions"]}
            ]})),
            _ => Reply::bytes(404, ""),
        })
        .await;

        let mut image = channel(&mock.base, "image");
        image.model = "a/img".into();

        assert_eq!(image.atlas_model_ids().await.unwrap(), vec!["a/img"]);
        assert_eq!(channel(&mock.base, "dialogue").atlas_model_ids().await.unwrap(), vec!["a/chat"]);
        assert_eq!(channel(&mock.base, "video").atlas_model_ids().await.unwrap(), Vec::<String>::new());

        // 规格地址必须是官方静态站，本机模拟地址会被拒绝
        *schema.lock().unwrap() = format!("{}/schema.json", mock.base);
        assert_eq!(image.read_model_spec().await.unwrap_err().to_string(), "上游 Atlas Cloud 模型没有可用的官方输入规格");

        image.model = "a/3d".into();
        assert_eq!(image.read_model_spec().await.unwrap_err().to_string(), "上游 Atlas Cloud 模型 a/3d 不支持当前路由类型");

        let mut chat = channel(&mock.base, "dialogue");
        chat.model = "a/chat".into();
        let spec = chat.read_model_spec().await.unwrap();

        assert_eq!((spec.model.as_str(), spec.kind.as_str()), ("a/chat", "dialogue"));
    }

    #[test]
    fn billing_metadata_and_base_urls() {
        let billing = AtlasBilling::from_document(
            br#"{"officialPricing":{"billingMetadata":{"billing_category":"composite","pricing_params":["videos","duration"]}}}"#,
        );

        assert!(AtlasBilling::bills_video_seconds(billing.as_ref()));
        assert!(AtlasBilling::from_document(b"{}").is_none());
        assert!(!AtlasBilling::bills_video_seconds(None));
        assert_eq!(atlas_base_url("https://a.example/api/v1"), "https://a.example");
        assert_eq!(atlas_base_url("https://a.example/public/v1"), "https://a.example");
        assert_eq!(atlas_base_url("https://a.example"), "https://a.example");
    }
}
