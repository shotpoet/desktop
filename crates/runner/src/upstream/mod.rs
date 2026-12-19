//! 按各供应商的官方 SDK 或 API 调用图片与视频生成服务，对应旧执行器的 `internal/upstream`
//!
//! 与 Go 版的差异：取消靠丢弃异步任务实现（执行器在外层用 `select!` 处理取消与时限），不再逐层传递 `context`；
//! 上游返回非 2xx 响应时，响应正文随 `ApiError::body` 一并返回，供按任务失败解析与记录用量

mod ark;
mod atlas_schema;
mod atlascloud;
mod balance;
mod comfyui;
mod dashscope;
mod failure;
mod fal;
mod gemini;
mod http;
mod image;
mod kling;
mod luma;
mod minimax;
mod openai_image;
mod openai_video;
mod pika;
mod provider;
mod ratio;
mod recraft;
mod replicate;
mod runway;
mod schema_input;
mod task;
mod tencent;
mod usage;
mod video;
mod vidu;
mod xai;

#[cfg(test)]
pub(crate) mod testing;

use std::{fmt, sync::LazyLock, time::Duration};

use regex::Regex;

pub use atlascloud::{AtlasBilling, InputField, InputSchema, ModelSpec, new_model_spec};
pub use balance::{Balance, Money};
pub use failure::*;
pub use http::{media_type, mp3_frame};
pub use image::{ImageRequest, ImageResult};
pub use provider::{Capabilities, MAX_DURATION, PROVIDERS, Provider};
pub use ratio::*;
pub use task::{Task, relative_path};
pub use usage::{Call, Usage};
pub use video::{DRAFT_EXPIRY, DRAFT_RESOLUTION, FINAL_RESOLUTION, MAX_VIDEO_SIZE, VideoRequest, VideoResult};

pub(crate) use task::TaskResult;

use usage::Observer;

/// 一个上游通道
#[derive(Clone, Debug, Default)]
pub struct Channel {
    pub provider: String,
    pub kind: String,
    pub model_spec: Option<ModelSpec>,
    /// 接口地址，如 `https://api.openai.com/v1`
    pub base_url: String,
    /// 为空时请求不带鉴权头
    pub api_key: String,
    /// 上游平台的模型 ID
    pub model: String,
    /// ComfyUI 的 API 格式工作流，只用于 `comfyui`
    pub workflow: String,
    /// 目录中选用的路由记录 ID，不经目录构造的通道为 0
    pub route: i64,
}

/// 一次生成请求的上下文：任务受理回调、用量记录回调与调用用途
#[derive(Clone, Default)]
pub struct Ctx {
    pub(crate) submission: Option<std::sync::Arc<task::Submission>>,
    pub(crate) observer: Option<Observer>,
    pub(crate) purpose: String,
}

impl Ctx {
    /// 设置任务受理回调：供应商在上游受理任务后、开始等待结果之前同步调用它，回调返回是否已记下任务
    pub fn on_submitted(mut self, notify: impl Fn(Task) -> bool + Send + Sync + 'static) -> Self {
        self.submission = Some(std::sync::Arc::new(task::Submission { notify: Box::new(notify), recorded: false.into() }));
        self
    }

    /// 设置模型请求的同步记录回调
    pub fn observe(mut self, observer: impl Fn(Call) + Send + Sync + 'static) -> Self {
        self.observer = Some(std::sync::Arc::new(observer));
        self
    }

    /// 标明一次模型调用的用途
    pub fn with_purpose(mut self, purpose: impl Into<String>) -> Self {
        self.purpose = purpose.into();
        self
    }
}

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// 上游返回的非 2xx 响应或失败的任务，`reason` 取自响应中的错误信息，其中出现的 API Key 已替换为掩码；
/// `code` 是 `failure_code` 归入的分类，识别不出时为响应中的错误码，没有时为空字符串；`unauthorized` 表示上游拒绝了渠道的凭证
#[derive(Clone, Debug, Default)]
pub struct ApiError {
    pub status_code: u16,
    pub reason: String,
    pub code: String,
    pub retry_after: Duration,
    pub unauthorized: bool,
    /// 上游的响应正文，不参与错误信息
    pub body: Vec<u8>,
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.reason.is_empty() {
            write!(formatter, "上游返回 {}", self.status_code)
        } else {
            write!(formatter, "上游返回 {}：{}", self.status_code, self.reason)
        }
    }
}

static SAFETY_VIOLATIONS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"safety_violations=\[([^\]]*)\]").unwrap());

impl ApiError {
    /// 上游的安全审核拦截时给出的违规类别，如 `sexual`，原因中没有时为空
    pub fn violations(&self) -> Vec<String> {
        let Some(captures) = SAFETY_VIOLATIONS.captures(&self.reason) else { return Vec::new() };

        captures[1].split(',').map(str::trim).filter(|item| !item.is_empty()).map(str::to_owned).collect()
    }
}

/// 上游调用的错误：上游的错误响应、网络错误（可以重试）与其余错误
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Api(ApiError),
    /// 网络错误与读取中断，查询结果与下载文件时可以重试
    #[error("{0}")]
    Network(String),
    #[error("{0}")]
    Message(String),
}

impl Error {
    pub fn msg(message: impl Into<String>) -> Self {
        Self::Message(message.into())
    }

    /// 上游的错误响应
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for Error {
    fn from(error: serde_json::Error) -> Self {
        Self::Message(error.to_string())
    }
}

impl From<base64::DecodeError> for Error {
    fn from(error: base64::DecodeError) -> Self {
        Self::Message(error.to_string())
    }
}

impl From<std::io::Error> for Error {
    fn from(error: std::io::Error) -> Self {
        Self::Message(error.to_string())
    }
}

/// 判断错误是上游拒绝了渠道的凭证
pub fn credential_rejected(error: &Error) -> bool {
    error.api().is_some_and(|failure| failure.unauthorized)
}

/// 保留 API Key 的前 3 个与后 4 个字符，中间用 `****` 代替；较短的 Key 只显示 `****`
pub fn mask_key(api_key: &str) -> String {
    if api_key.len() < 12 {
        return "****".to_owned();
    }

    // 按字节截取，与旧执行器一致；密钥为 ASCII，遇到多字节字符时退回按字符截取
    match (api_key.get(..3), api_key.get(api_key.len() - 4..)) {
        (Some(head), Some(tail)) => format!("{head}****{tail}"),
        _ => "****".to_owned(),
    }
}

/// 把 `text` 中出现的 `secret` 替换为掩码，`secret` 为空时原样返回
pub fn mask_secret(text: &str, secret: &str) -> String {
    if secret.is_empty() {
        return text.to_owned();
    }

    let mut text = text.replace(secret, &mask_key(secret));

    for part in secret.split(':') {
        if part.len() >= 8 {
            text = text.replace(part, &mask_key(part));
        }
    }

    text
}

/// 从上游的 JSON 错误响应中依次取 `error.message`、`error`、`message`、`msg` 与 `detail` 作为原因，都没有时返回空字符串；
/// `detail` 可以是文字，也可以是字段校验错误的列表（取各项的 `msg`）
pub fn reason(body: &[u8]) -> String {
    use serde_json::Value;

    let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(body) else { return String::new() };

    match payload.get("error") {
        Some(Value::Object(detail)) => {
            if let Some(Value::String(message)) = detail.get("message")
                && !message.is_empty()
            {
                return message.clone();
            }
        }
        Some(Value::String(text)) if !text.is_empty() => return text.clone(),
        _ => {}
    }

    for field in ["message", "msg"] {
        if let Some(Value::String(text)) = payload.get(field)
            && !text.is_empty()
        {
            return text.clone();
        }
    }

    detail_reason(payload.get("detail"))
}

/// 读出 `detail` 字段的原因：文字原样返回，校验错误的列表按字段与 `msg` 逐项拼接
fn detail_reason(raw: Option<&serde_json::Value>) -> String {
    use serde_json::Value;

    match raw {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => {
            let mut reasons = Vec::with_capacity(items.len());

            for item in items {
                let Value::Object(item) = item else { return String::new() };
                let message = item.get("msg").and_then(Value::as_str).unwrap_or_default();

                match item.get("loc") {
                    Some(Value::Array(location)) if !location.is_empty() => {
                        reasons.push(format!("{}: {message}", http::go_sprint(&location[location.len() - 1])));
                    }
                    _ => reasons.push(message.to_owned()),
                }
            }

            reasons.join("; ")
        }
        _ => String::new(),
    }
}

/// 取上游 JSON 错误响应中的 `error.code`，没有时取顶层的 `code`（字符串或数字），都没有时返回空字符串
pub fn error_code(body: &[u8]) -> String {
    use serde_json::Value;

    let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(body) else { return String::new() };

    if let Some(Value::Object(detail)) = payload.get("error")
        && let Some(Value::String(code)) = detail.get("code")
        && !code.is_empty()
    {
        return code.clone();
    }

    match payload.get("code") {
        Some(Value::String(code)) => code.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reason_prefers_error_message() {
        assert_eq!(reason(br#"{"error":{"message":"bad key"},"message":"other"}"#), "bad key");
        assert_eq!(reason(br#"{"error":"plain"}"#), "plain");
        assert_eq!(reason(br#"{"message":"m"}"#), "m");
        assert_eq!(reason(br#"{"msg":"x"}"#), "x");
        assert_eq!(reason(br#"{"detail":"d"}"#), "d");
        assert_eq!(reason(br#"{"detail":[{"loc":["body","prompt"],"msg":"required"},{"msg":"bad"}]}"#), "prompt: required; bad");
        assert_eq!(reason(b"not json"), "");
    }

    #[test]
    fn error_code_reads_nested_and_top_level() {
        assert_eq!(error_code(br#"{"error":{"code":"invalid_api_key"}}"#), "invalid_api_key");
        assert_eq!(error_code(br#"{"code":1004}"#), "1004");
        assert_eq!(error_code(br#"{"code":"X"}"#), "X");
        assert_eq!(error_code(b"[]"), "");
    }

    #[test]
    fn masks_secrets() {
        assert_eq!(mask_key("short"), "****");
        assert_eq!(mask_key("sk-abcdefghijkl1234"), "sk-****1234");
        assert_eq!(mask_secret("bad key sk-abcdefghijkl1234 here", "sk-abcdefghijkl1234"), "bad key sk-****1234 here");
        assert_eq!(mask_secret("x", ""), "x");
    }

    #[test]
    fn violations_are_parsed() {
        let error = ApiError { reason: "blocked safety_violations=[sexual, violence]".into(), ..Default::default() };

        assert_eq!(error.violations(), vec!["sexual", "violence"]);
        assert!(ApiError::default().violations().is_empty());
    }

    #[test]
    fn api_error_display() {
        assert_eq!(ApiError { status_code: 500, ..Default::default() }.to_string(), "上游返回 500");
        assert_eq!(ApiError { status_code: 400, reason: "no".into(), ..Default::default() }.to_string(), "上游返回 400：no");
    }
}
