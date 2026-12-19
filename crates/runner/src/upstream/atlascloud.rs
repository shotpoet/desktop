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
    atlas_schema::{AtlasMedia, ATLAS_VIDEO_FIELDS},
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

        billing.category == "video_token_postpaid" || billing.category == "composite" && billing.params.iter().any(|name| ATLAS_VIDEO_FIELDS.contains(&name.as_str()))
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
            "dialogue" => self.kind == "Text" && (self.protocols.is_empty() || self.protocols.iter().any(|item| item == "openai.chat.completions")),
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
        if let Some((models, expires)) = CATALOG_CACHE.lock().unwrap().get(&self.base_url) && Instant::now() < *expires {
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

        let mut spec = ModelSpec { model: item.model.clone(), name: item.name.clone(), kind: channel.kind.clone(), price: item.price.clone(), ..Default::default() };

        if channel.kind == "dialogue" {
            return Ok(spec);
        }

        let address = Url::parse(&item.schema).ok().filter(|address| address.scheme() == "https" && address.host_str() == Some("static.atlascloud.ai") && address.username().is_empty() && address.password().is_none());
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
pub fn new_model_spec(model: &str, name: &str, kind: &str, price: Option<Value>, input: InputSchema, billing: Option<AtlasBilling>) -> Result<ModelSpec> {
    let mut spec = ModelSpec { model: model.to_owned(), name: name.to_owned(), kind: kind.to_owned(), price, input, billing, ..Default::default() };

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
