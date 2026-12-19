//! 先受理再查询结果的异步任务：受理后的记录、按查询路径轮询、退避重试与继续等待其他实例受理的任务

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

use super::{
    Channel, Ctx, Error, ImageResult, Result, VideoResult,
    http::{download, retryable_download},
    image::MAX_IMAGE_RESPONSE,
    video::MAX_VIDEO_SIZE,
};

/// 解析任务查询响应的函数
type TaskDecoder = fn(&[u8]) -> Result<TaskResult>;

/// 先受理再查询结果的供应商受理后的异步任务，受理后记在产物上，处理实例停止后其他实例可按它继续等待结果
/// `id` 是上游的任务标识；`path` 是查询结果的接口路径，经官方 SDK 查询的供应商为空；`kind` 是生成类型；`model` 是受理时的上游模型；`draft` 表示样片；`submitted_at` 是受理时间
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Task {
    #[serde(default)]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub model: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub draft: bool,
    #[serde(default = "zero_time", rename = "submittedAt", with = "time::serde::rfc3339")]
    pub submitted_at: OffsetDateTime,
}

/// Go 的零值时间 `0001-01-01T00:00:00Z`
fn zero_time() -> OffsetDateTime {
    time::macros::datetime!(0001-01-01 00:00:00 UTC)
}

impl Default for Task {
    fn default() -> Self {
        Self { id: String::new(), path: String::new(), kind: String::new(), model: String::new(), draft: false, submitted_at: zero_time() }
    }
}

/// 一次生成请求的受理回调，`recorded` 表示调用方已记下受理的任务
pub(crate) struct Submission {
    pub(crate) notify: Box<dyn Fn(Task) -> bool + Send + Sync>,
    pub(crate) recorded: AtomicBool,
}

/// 厂商任务查询响应中的状态、文件和错误；用量仍保留在原始响应中，查询不作为新的模型调用记录
#[derive(Clone, Debug, Default)]
pub(crate) struct TaskResult {
    pub status: String,
    pub address: String,
    pub code: String,
    pub reason: String,
}

/// 上游受理任务后查询返回 404 仍按排队处理的时长：刚受理的任务可能还查不到，超过这段时间仍返回 404 才判失败
const NOT_FOUND_GRACE: Duration = Duration::from_secs(60);

/// 查询上游结果遇到临时错误后第一次重试前的等待与逐次加倍的上限
const POLL_RETRY_DELAY: Duration = Duration::from_secs(5);
const MAX_POLL_RETRY_DELAY: Duration = Duration::from_secs(60);

/// 查询间隔
const POLL_INTERVAL: Duration = Duration::from_secs(5);

/// 测试时把等待缩短为毫秒级
#[cfg(test)]
pub(crate) static FAST_WAIT: AtomicBool = AtomicBool::new(false);

fn scaled(duration: Duration) -> Duration {
    #[cfg(test)]
    if FAST_WAIT.load(Ordering::Relaxed) {
        return Duration::from_millis(duration.as_millis().min(20) as u64 / 5 + 1);
    }

    duration
}

/// 响应取消与超时，每次只等待一个查询间隔
pub(crate) async fn wait_poll() {
    tokio::time::sleep(scaled(POLL_INTERVAL)).await;
}

/// 任务标识中需要转义的字符：与 Go 的 `url.PathEscape` 一致，保留 `$&+=:@` 与非保留字符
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

/// 上游受理了任务却没有返回任务标识
pub(crate) fn no_task_id() -> Error {
    Error::msg("上游未返回任务 ID")
}

/// 校验上游任务标识并转义，避免标识改变接口路径
pub(crate) fn task_path(id: &str) -> Result<String> {
    if id.is_empty() {
        return Err(no_task_id());
    }

    Ok(utf8_percent_encode(id, PATH_SEGMENT).to_string())
}

/// 校验上游返回的任务标识并按 `pattern` 拼出查询路径，`pattern` 中的 `%s` 换成转义后的标识
pub(crate) fn new_task(id: &str, pattern: &str) -> Result<Task> {
    let escaped = task_path(id)?;

    Ok(Task { id: id.to_owned(), path: pattern.replacen("%s", &escaped, 1), ..Default::default() })
}

/// 判断任务的查询路径能否拼在渠道地址之后：为空（经官方 SDK 查询）或以 `/` 开头，拼接后不会换到其他主机
pub fn relative_path(path: &str) -> bool {
    path.is_empty() || path.starts_with('/')
}

/// 要求提交响应中存在任务标识
pub(crate) fn decode_task_id(body: &[u8], field: &str) -> Result<String> {
    let response: serde_json::Map<String, Value> = serde_json::from_slice(body)?;

    match response.get(field) {
        Some(Value::String(id)) if id.is_empty() => Err(no_task_id()),
        Some(Value::String(id)) => Ok(id.clone()),
        Some(_) => Err(Error::msg("json: cannot unmarshal into Go value of type string")),
        None => Err(Error::msg("unexpected end of JSON input")),
    }
}

impl Channel {
    /// 补全上游受理的任务的类型、模型与受理时间并通知调用方
    pub(crate) fn submitted(&self, ctx: &Ctx, mut task: Task) -> Task {
        task.kind = self.kind.clone();
        task.model = self.model.clone();
        task.submitted_at = OffsetDateTime::now_utc();

        if let Some(submission) = &ctx.submission {
            submission.recorded.store((submission.notify)(task.clone()), Ordering::Relaxed);
        }

        task
    }

    /// 按其他实例受理的任务继续等待结果并下载文件，只有先受理再查询结果的供应商支持；用量记录的开始时间取调用时刻；
    /// 查询路径不以 `/` 开头时报错
    pub async fn resume(&self, ctx: &Ctx, task: &Task) -> Result<ImageResult> {
        if !relative_path(&task.path) {
            return Err(Error::Message(format!("上游任务的查询路径无效：{:?}", task.path)));
        }

        let mut channel = self.clone().resolved();
        channel.kind = task.kind.clone();

        if !task.model.is_empty() {
            channel.model = task.model.clone();
        }

        let started = Instant::now();
        let result = channel.collect(ctx, task).await;

        channel.observe(ctx, &super::image::response_body(&result), started, result.as_ref().err());

        result
    }

    /// 等待任务结束并下载结果文件，受理后的正常流程与接手都经过这里：查询或下载遇到网络错误、上游的 408、429 与 5xx 时按退避间隔重新查询，
    /// 上游给出 `Retry-After` 时至少等待这么久
    pub(crate) async fn collect(&self, ctx: &Ctx, task: &Task) -> Result<ImageResult> {
        let _ = ctx;

        for attempt in 0u32.. {
            let error = match self.await_result(task).await {
                Ok(result) => return Ok(result),
                Err(error) if !retryable_download(&error) => return Err(error),
                Err(error) => error,
            };

            let mut wait = (scaled(POLL_RETRY_DELAY) * (1u32 << attempt.min(4))).min(scaled(MAX_POLL_RETRY_DELAY));

            if let Some(failure) = error.api()
                && failure.retry_after > wait
            {
                wait = failure.retry_after;
            }

            tokio::time::sleep(wait).await;
        }

        unreachable!()
    }

    /// 等待视频任务结束并下载视频
    pub(crate) async fn collect_video(&self, ctx: &Ctx, task: &Task) -> Result<VideoResult> {
        let image = self.collect(ctx, task).await?;

        Ok(VideoResult { data: image.data, draft_id: image.draft_id, response: image.response })
    }

    /// 查询一次任务直到结束并下载结果文件：按 HTTP 轮询的供应商按查询路径轮询，经官方 SDK 查询的供应商各自实现；样片另带回上游的任务标识
    async fn await_result(&self, task: &Task) -> Result<ImageResult> {
        let mut result = ImageResult::default();

        let address = match self.provider.as_str() {
            "gemini" => return self.gemini_collect(&task.id).await,
            "ark" => {
                let (body, address) = self.ark_await(&task.id).await?;
                result.response = body;
                address
            }
            "tencent-vod" => {
                let (body, address) = self.tencent_await(task).await?;
                result.response = body;
                address
            }
            "minimax" => {
                let (body, address) = self.minimax_await(task).await?;
                result.response = body;
                address
            }
            "fal" => {
                let (body, address) = self.fal_await(task).await?;
                result.response = body;
                address
            }
            "comfyui" => {
                let (body, address) = self.comfy_await(task).await?;
                result.response = body;
                address
            }
            "pika" => {
                let (body, mut address) = self.poll_task(task, super::pika::decode_pika_task).await?;
                result.response = body;

                // 结果文件在 API 主机上，带凭证读取
                if let Some(rest) = address.strip_prefix(&self.base_url)
                    && rest.starts_with('/')
                {
                    address = rest.to_owned();
                }

                address
            }
            _ => {
                let decode = self.task_decoder()?;
                let (body, address) = self.poll_task(task, decode).await?;
                result.response = body;
                address
            }
        };

        if task.draft {
            result.draft_id = super::atlascloud::atlas_draft_id(&result.response);
        }

        result.data = self.download_result(&address).await?;

        Ok(result)
    }

    /// 按 HTTP 轮询的供应商解析任务查询响应的函数
    fn task_decoder(&self) -> Result<TaskDecoder> {
        Ok(match self.provider.as_str() {
            "atlascloud" => super::atlascloud::decode_atlas_task,
            "dashscope" => super::dashscope::decode_dashscope_task,
            "kling" => super::kling::decode_kling_task,
            "vidu" => super::vidu::decode_vidu_task,
            "xai" => super::xai::decode_xai_task,
            "openai" => super::openai_video::decode_openai_video,
            "runway" => super::runway::decode_runway_task,
            "luma" => super::luma::decode_luma_task,
            "replicate" => super::replicate::decode_replicate_task,
            other => return Err(Error::Message(format!("{other} 不支持按任务标识继续等待结果"))),
        })
    }

    /// 按生成类型的大小上限下载结果文件；以 `/` 开头的地址是渠道的接口路径，带上凭证读取
    pub(crate) async fn download_result(&self, address: &str) -> Result<Vec<u8>> {
        let limit = if self.kind == "video" { MAX_VIDEO_SIZE } else { MAX_IMAGE_RESPONSE };

        if address.starts_with('/') {
            return self.send(self.request(Method::GET, address), limit).await;
        }

        download(address, limit).await
    }

    /// 按任务的查询路径轮询到任务结束，返回成功时的响应与文件地址
    pub(crate) async fn poll_task(&self, task: &Task, decode: fn(&[u8]) -> Result<TaskResult>) -> Result<(Vec<u8>, String)> {
        loop {
            let body = match self.json_get(&task.path).await {
                Err(Error::Api(failure)) if failure.status_code == 404 && since(task.submitted_at) < NOT_FOUND_GRACE => {
                    wait_poll().await;
                    continue;
                }
                Err(error) => {
                    return Err(if self.provider == "atlascloud" { self.atlas_task_error(&error_body(&error), error) } else { error });
                }
                Ok(body) => body,
            };

            let result = decode(&body)?;

            match result.status.to_lowercase().as_str() {
                "succeeded" | "succeed" | "success" | "completed" | "done" => {
                    if result.address.is_empty() {
                        return Err(Error::msg("上游任务完成但没有返回文件"));
                    }

                    return Ok((body, result.address));
                }
                "failed" | "fail" | "expired" | "cancelled" | "canceled" | "aborted" | "timeout" | "error" => {
                    return Err(self.task_error(&result.code, &result.reason));
                }
                "queued" | "queueing" | "pending" | "preparing" | "submitted" | "processing" | "running" | "in_progress" | "created"
                | "starting" | "throttled" => {}
                _ => return Err(Error::Message(format!("上游返回了未知的任务状态 {}", result.status))),
            }

            wait_poll().await;
        }
    }
}

/// 错误响应的正文，不是上游的错误响应时为空
pub(crate) fn error_body(error: &Error) -> Vec<u8> {
    error.api().map(|failure| failure.body.clone()).unwrap_or_default()
}

/// 距受理时间已过去的时长，受理时间在未来或无法计算时为 0
fn since(time: OffsetDateTime) -> Duration {
    let elapsed = OffsetDateTime::now_utc() - time;

    Duration::try_from(elapsed).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_json_matches_go() {
        let task: Task = serde_json::from_str(
            r#"{"id":"t1","path":"/v1/x/t1","kind":"video","model":"m","submittedAt":"2026-05-01T08:30:00.123456789Z"}"#,
        )
        .unwrap();

        assert_eq!(task.id, "t1");
        assert_eq!(task.submitted_at.nanosecond(), 123_456_789);
        assert_eq!(
            serde_json::to_string(&task).unwrap(),
            r#"{"id":"t1","path":"/v1/x/t1","kind":"video","model":"m","submittedAt":"2026-05-01T08:30:00.123456789Z"}"#
        );

        let bare: Task = serde_json::from_str(r#"{"id":"t","kind":"image","model":""}"#).unwrap();
        assert_eq!(bare.submitted_at, zero_time());
    }

    #[test]
    fn task_path_escapes_like_go() {
        assert_eq!(task_path("a/b c?d").unwrap(), "a%2Fb%20c%3Fd");
        assert_eq!(task_path("abc-1_2.3~4:@&=+$").unwrap(), "abc-1_2.3~4:@&=+$");
        assert_eq!(task_path("").unwrap_err().to_string(), "上游未返回任务 ID");
        assert_eq!(new_task("x/y", "/api/v1/model/prediction/%s").unwrap().path, "/api/v1/model/prediction/x%2Fy");
    }

    #[test]
    fn relative_paths() {
        assert!(relative_path(""));
        assert!(relative_path("/a"));
        assert!(!relative_path("https://evil.example/a"));
        assert!(!relative_path("a"));
    }

    #[test]
    fn decodes_task_ids() {
        assert_eq!(decode_task_id(br#"{"id":"x"}"#, "id").unwrap(), "x");
        assert_eq!(decode_task_id(br#"{"id":""}"#, "id").unwrap_err().to_string(), "上游未返回任务 ID");
        assert!(decode_task_id(br#"{"other":1}"#, "id").is_err());
        assert!(decode_task_id(b"nope", "id").is_err());
    }
}
