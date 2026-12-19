//! 云端接口与本机凭证的抽象：生产环境用 `shotpoet_core::api::Client` 与 `credentials::Store`，测试换成本机模拟服务与内存凭证

use std::{collections::BTreeMap, future::Future};

use serde::Deserialize;
use serde_json::Value;
use shotpoet_core::{
    api::{self, Client},
    credentials::{self, Entry, Saved, Store},
    vault,
};

/// 云端接口的错误：`Status` 为非 2xx 响应，`Network` 为没有拿到响应（连接失败、超时、读取失败等）
#[derive(Clone, Debug, PartialEq, thiserror::Error)]
pub enum CloudError {
    #[error("{message}")]
    Status { status: u16, message: String },
    #[error("network error: {0}")]
    Network(String),
}

impl CloudError {
    /// 云端返回的状态码，没有拿到响应时为 `None`
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Status { status, .. } => Some(*status),
            Self::Network(_) => None,
        }
    }

    /// 重试能解决的错误：没有拿到响应或云端 5xx
    pub fn retryable(&self) -> bool {
        self.status().is_none_or(|status| status >= 500)
    }
}

impl From<api::Error> for CloudError {
    fn from(error: api::Error) -> Self {
        match error {
            api::Error::Status { status, message } => Self::Status { status, message },
            api::Error::Unauthorized => Self::Status { status: 401, message: error.to_string() },
            other => Self::Network(other.to_string()),
        }
    }
}

/// 回报结果的表单：`result` 为 JSON，`preview` 与 `frames` 为 JPEG
#[derive(Clone, Debug, Default)]
pub struct FormParts {
    pub result: String,
    pub preview: Option<Vec<u8>>,
    pub frames: Vec<Vec<u8>>,
}

impl FormParts {
    /// 组装成 multipart 表单：字段名与文件名同旧客户端
    pub fn to_form(&self) -> reqwest::multipart::Form {
        use reqwest::multipart::{Form, Part};

        let jpeg = |data: &[u8], name: String| Part::bytes(data.to_vec()).file_name(name).mime_str("image/jpeg").expect("valid mime type");
        let mut form = Form::new().text("result", self.result.clone());

        if let Some(preview) = &self.preview {
            form = form.part("preview", jpeg(preview, "preview.jpg".to_owned()));
        }

        for (index, frame) in self.frames.iter().enumerate() {
            form = form.part("frames", jpeg(frame, format!("frame-{index}.jpg")));
        }

        form
    }
}

/// 平台站点的接口，路径相对站点，带登录会话；非 2xx 返回 `CloudError::Status`
pub trait Cloud: Send + Sync + 'static {
    /// `GET path`，响应按 JSON 解析（204 为 `null`）
    fn get(&self, path: &str) -> impl Future<Output = Result<Value, CloudError>> + Send;

    /// `POST path`，请求体与响应都是 JSON（204 为 `null`）
    fn post(&self, path: &str, body: &Value) -> impl Future<Output = Result<Value, CloudError>> + Send;

    /// `POST path`，请求体为 multipart 表单
    fn post_form(&self, path: &str, form: &FormParts) -> impl Future<Output = Result<Value, CloudError>> + Send;

    /// `GET path`，返回未读取正文的响应，用于下载文件；非 2xx 返回 `CloudError::Status`
    fn download(&self, path: &str) -> impl Future<Output = Result<reqwest::Response, CloudError>> + Send;
}

impl Cloud for Client {
    async fn get(&self, path: &str) -> Result<Value, CloudError> {
        Ok(Client::get(self, path).await?)
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, CloudError> {
        Ok(Client::post(self, path, body).await?)
    }

    async fn post_form(&self, path: &str, form: &FormParts) -> Result<Value, CloudError> {
        let request = self.request(reqwest::Method::POST, path)?.multipart(form.to_form());

        Ok(self.json(request).await?)
    }

    async fn download(&self, path: &str) -> Result<reqwest::Response, CloudError> {
        let response = self.request(reqwest::Method::GET, path)?.send().await.map_err(|error| CloudError::Network(error.to_string()))?;

        check_status(response).await
    }
}

/// 非 2xx 的响应转为 `CloudError::Status`，原因取响应里的 `message` 或 `error`，没有时取状态码的说明
pub async fn check_status(response: reqwest::Response) -> Result<reqwest::Response, CloudError> {
    let status = response.status();

    if status.is_success() {
        return Ok(response);
    }

    #[derive(Deserialize)]
    struct Body {
        message: Option<String>,
        error: Option<String>,
    }

    let body = response.json::<Body>().await.ok();
    let message = body.and_then(|body| body.message.or(body.error)).unwrap_or_else(|| status.canonical_reason().unwrap_or_default().to_owned());

    Err(CloudError::Status { status: status.as_u16(), message })
}

/// 解析 JSON 响应，204 为 `null`；供不经 `Client` 的实现复用
pub async fn parse_json(response: reqwest::Response) -> Result<Value, CloudError> {
    let status = response.status();
    let response = check_status(response).await?;

    if status == reqwest::StatusCode::NO_CONTENT {
        return Ok(Value::Null);
    }

    response.json().await.map_err(|error| CloudError::Network(error.to_string()))
}

/// 本机保存的渠道凭证：方法同 `credentials::Store`
pub trait Credentials: Send + Sync + 'static {
    /// 凭证能否保存与读取（钥匙串可用）
    fn available(&self) -> bool;

    fn list(&self) -> Result<BTreeMap<String, Entry>, credentials::Error>;

    fn read(&self, channel: &str) -> Result<Option<Saved>, credentials::Error>;

    fn reject(&self, channel: &str, api_key: &str) -> Result<(), credentials::Error>;
}

/// 钥匙串探测用的条目：写入、读回再删除，任何一步失败都视为不可用
const PROBE: &str = "availability-probe";

impl Credentials for Store {
    fn available(&self) -> bool {
        let written = vault::set(PROBE, "probe").is_ok() && matches!(vault::get(PROBE), Ok(Some(value)) if value == "probe");
        let _ = vault::remove(PROBE);

        written
    }

    fn list(&self) -> Result<BTreeMap<String, Entry>, credentials::Error> {
        Store::list(self)
    }

    fn read(&self, channel: &str) -> Result<Option<Saved>, credentials::Error> {
        Store::read(self, channel)
    }

    fn reject(&self, channel: &str, api_key: &str) -> Result<(), credentials::Error> {
        Store::reject(self, channel, api_key)
    }
}
