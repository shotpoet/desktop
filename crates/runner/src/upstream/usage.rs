//! 上游返回的 token 用量与模型请求的记录

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use serde::Serialize;
use serde_json::{Map, Value};

use super::{Channel, Ctx, Error};

/// 上游返回的 token 用量，缓存属于输入，推理属于输出；没有用量时为 `None`
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct Usage {
    pub input: i64,
    pub output: i64,
    pub total: i64,
    pub cached: i64,
    pub reasoning: i64,
    pub details: Option<Map<String, Value>>,
}

/// 一次实际发出的模型请求，不含读取模型列表或下载生成文件
#[derive(Debug)]
pub struct Call {
    pub channel: String,
    pub provider: String,
    pub model: String,
    pub purpose: String,
    pub usage: Option<Usage>,
    pub error: Option<String>,
    pub started_at: Instant,
    pub duration: Duration,
}

/// 模型请求的记录回调
pub type Observer = Arc<dyn Fn(Call) + Send + Sync>;

impl Channel {
    /// 保留成功、失败及超时请求的用量，响应未给出有效计数时用量为空
    pub(crate) fn observe(&self, ctx: &Ctx, body: &[u8], started: Instant, error: Option<&Error>) {
        let Some(observer) = &ctx.observer else { return };

        let mut call = Call {
            channel: self.base_url.clone(),
            provider: self.provider.clone(),
            model: self.model.clone(),
            purpose: ctx.purpose.clone(),
            usage: None,
            error: error.map(ToString::to_string),
            started_at: started,
            duration: started.elapsed(),
        };

        if let Ok(Value::Object(response)) = serde_json::from_slice::<Value>(body) {
            call.usage = response.get("usage").and_then(parse_usage);

            if call.usage.is_none() {
                call.usage = response.get("usageMetadata").and_then(parse_usage);
            }

            if call.usage.is_none() {
                call.usage = response.get("task").and_then(|task| task.get("usage")).and_then(parse_usage);
            }
        }

        observer(call);
    }
}

fn count(raw: &Map<String, Value>, name: &str) -> Option<i64> {
    raw.get(name).and_then(Value::as_i64)
}

fn nested(raw: &Map<String, Value>, group: &str, name: &str) -> i64 {
    raw.get(group).and_then(|value| value.get(name)).and_then(Value::as_i64).unwrap_or(0)
}

/// 兼容图片与 Responses 的输入输出字段，以及对话接口的提示词与回复字段
pub(crate) fn parse_usage(raw: &Value) -> Option<Usage> {
    let Value::Object(raw) = raw else { return None };

    let google_reasoning = count(raw, "thoughtsTokenCount").unwrap_or(0);
    let google_cached = count(raw, "cachedContentTokenCount").unwrap_or(0);

    let mut input = count(raw, "input_tokens");
    let mut output = count(raw, "output_tokens");
    let mut total = count(raw, "total_tokens");

    if input.is_none() {
        input = count(raw, "prompt_tokens");
    }

    if input.is_none() {
        input = count(raw, "promptTokenCount");
    }

    if output.is_none()
        && let Some(candidates) = count(raw, "candidatesTokenCount")
    {
        output = Some(candidates + google_reasoning.max(0));
    }

    if total.is_none() {
        total = count(raw, "totalTokenCount");
    }

    if output.is_none() {
        output = count(raw, "completion_tokens");
    }

    if input.is_none() && output.is_none() && total.is_none() {
        return None;
    }

    if [input, output, total].into_iter().flatten().any(|value| value < 0) {
        return None;
    }

    let mut usage = Usage { input: input.unwrap_or(0), output: output.unwrap_or(0), ..Default::default() };

    usage.total = total.unwrap_or(usage.input + usage.output);
    usage.cached =
        [0, nested(raw, "input_tokens_details", "cached_tokens"), nested(raw, "prompt_tokens_details", "cached_tokens"), google_cached]
            .into_iter()
            .max()
            .unwrap();
    usage.reasoning = [
        0,
        nested(raw, "output_tokens_details", "reasoning_tokens"),
        nested(raw, "completion_tokens_details", "reasoning_tokens"),
        google_reasoning,
    ]
    .into_iter()
    .max()
    .unwrap();
    usage.details = Some(raw.clone());

    Some(usage)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn parses_images_api_usage() {
        let usage = parse_usage(&json!({"input_tokens": 10, "output_tokens": 5, "input_tokens_details": {"cached_tokens": 3}})).unwrap();

        assert_eq!((usage.input, usage.output, usage.total, usage.cached), (10, 5, 15, 3));
    }

    #[test]
    fn parses_chat_and_google_usage() {
        let chat = parse_usage(
            &json!({"prompt_tokens": 4, "completion_tokens": 6, "total_tokens": 11, "completion_tokens_details": {"reasoning_tokens": 2}}),
        )
        .unwrap();
        assert_eq!((chat.input, chat.output, chat.total, chat.reasoning), (4, 6, 11, 2));

        let google =
            parse_usage(&json!({"promptTokenCount": 7, "candidatesTokenCount": 3, "thoughtsTokenCount": 2, "cachedContentTokenCount": 1}))
                .unwrap();
        assert_eq!((google.input, google.output, google.total, google.cached, google.reasoning), (7, 5, 12, 1, 2));
    }

    #[test]
    fn rejects_missing_or_negative_counts() {
        assert!(parse_usage(&json!({})).is_none());
        assert!(parse_usage(&json!({"input_tokens": -1})).is_none());
        assert!(parse_usage(&json!("x")).is_none());
    }

    #[test]
    fn observer_reads_task_usage() {
        let seen = Arc::new(std::sync::Mutex::new(None));
        let sink = seen.clone();
        let ctx = Ctx::default().observe(move |call| *sink.lock().unwrap() = call.usage);

        Channel::default().observe(&ctx, br#"{"task":{"usage":{"total_tokens":9}}}"#, Instant::now(), None);

        assert_eq!(seen.lock().unwrap().as_ref().unwrap().total, 9);
    }
}
