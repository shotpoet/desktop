//! 上游 HTTP 请求的公共部分：发送请求、读取限长的响应、错误响应转换、下载上游文件与识别文件类型

use std::{sync::LazyLock, time::Duration};

use reqwest::{
    Method, RequestBuilder,
    header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER},
};
use serde_json::Value;
use time::{OffsetDateTime, format_description::FormatItem, macros::format_description};
use url::Url;

use super::{ApiError, Channel, Error, Result, error_code, image::MAX_IMAGE_RESPONSE, mask_secret, reason};

/// 全进程共用的 HTTP 客户端：不设整体时限，时限由执行器在外层控制
static CLIENT: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().connect_timeout(Duration::from_secs(30)).build().expect("failed to build the HTTP client"));

/// Runway 接口要求的版本头
pub(crate) const RUNWAY_VERSION: &str = "2024-11-06";

/// 下载上游文件的最多尝试次数与第一次重试前的等待时间，之后的等待逐次加倍
const DOWNLOAD_ATTEMPTS: u32 = 3;
const DOWNLOAD_DELAY: Duration = Duration::from_secs(2);

/// 测试时缩短下载重试的等待
#[cfg(test)]
pub(crate) static DOWNLOAD_DELAY_OVERRIDE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn download_delay() -> Duration {
    #[cfg(test)]
    {
        let millis = DOWNLOAD_DELAY_OVERRIDE.load(std::sync::atomic::Ordering::Relaxed);
        if millis > 0 {
            return Duration::from_millis(millis);
        }
    }

    DOWNLOAD_DELAY
}

/// 共用的 HTTP 客户端
pub(crate) fn client() -> &'static reqwest::Client {
    &CLIENT
}

/// 把网络错误转为可重试的错误
pub(crate) fn network(error: reqwest::Error) -> Error {
    Error::Network(error.without_url().to_string())
}

impl Channel {
    /// 拼接接口地址与路径
    pub(crate) fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    /// 以通道的接口地址为前缀的请求
    pub(crate) fn request(&self, method: Method, path: &str) -> RequestBuilder {
        CLIENT.request(method, self.endpoint(path))
    }

    /// 发出请求并读取不超过 `limit` 字节的响应正文，非 2xx 响应转为 `Error::Api`；
    /// 通道有 API Key 且请求没有 `Authorization` 头时按供应商补上
    pub(crate) async fn send(&self, builder: RequestBuilder, limit: u64) -> Result<Vec<u8>> {
        let mut request = builder.build().map_err(|error| Error::msg(error.without_url().to_string()))?;

        if !self.api_key.is_empty() && !request.headers().contains_key(AUTHORIZATION) {
            let value = self.authorization()?;
            request.headers_mut().insert(AUTHORIZATION, HeaderValue::from_str(&value).map_err(|error| Error::msg(error.to_string()))?);
        }

        if self.provider == "runway" {
            request.headers_mut().insert("X-Runway-Version", HeaderValue::from_static(RUNWAY_VERSION));
        }

        let response = CLIENT.execute(request).await.map_err(network)?;
        let status = response.status().as_u16();
        let retry = retry_after(response.headers());
        let body = read_limited(response, limit).await?;

        if status / 100 != 2 {
            let code = error_code(&body);
            let text = reason(&body);

            return Err(Error::Api(ApiError {
                status_code: status,
                reason: mask_secret(&text, &self.api_key),
                code: self.failure_code(&code, &text),
                retry_after: retry,
                unauthorized: self.rejects_credential(status, &code),
                body,
            }));
        }

        Ok(body)
    }

    /// 发送厂商文档定义的 JSON 请求，提交任务不自动重试
    pub(crate) async fn json_request(
        &self,
        method: Method,
        path: &str,
        payload: Option<&Value>,
        headers: Option<&HeaderMap>,
    ) -> Result<Vec<u8>> {
        let mut builder = self.request(method, path);

        if let Some(headers) = headers {
            builder = builder.headers(headers.clone());
        }

        if let Some(payload) = payload {
            builder = builder.body(serde_json::to_vec(payload)?);
        }

        self.send(builder.header(CONTENT_TYPE, "application/json"), MAX_IMAGE_RESPONSE).await
    }

    /// 带请求头的 JSON 请求的便捷写法
    pub(crate) async fn json_get(&self, path: &str) -> Result<Vec<u8>> {
        self.json_request(Method::GET, path, None, None).await
    }

    pub(crate) async fn json_post(&self, path: &str, payload: &Value) -> Result<Vec<u8>> {
        self.json_request(Method::POST, path, Some(payload), None).await
    }
}

/// 读取响应正文，超出上限时拒绝，不把截断的文件作为成功结果
pub(crate) async fn read_limited(mut response: reqwest::Response, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();

    while let Some(chunk) = response.chunk().await.map_err(network)? {
        data.extend_from_slice(&chunk);

        if data.len() as u64 > limit {
            return Err(Error::Message(format!("上游文件超过 {} MB", limit >> 20)));
        }
    }

    Ok(data)
}

fn retry_after(headers: &HeaderMap) -> Duration {
    let Some(value) = headers.get(RETRY_AFTER).and_then(|value| value.to_str().ok()) else { return Duration::ZERO };

    if let Ok(seconds) = value.trim().parse::<i64>()
        && seconds > 0
    {
        return Duration::from_secs(seconds.min(86400) as u64);
    }

    const HTTP_DATE: &[FormatItem<'_>] =
        format_description!("[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT");

    match time::PrimitiveDateTime::parse(value.trim(), HTTP_DATE) {
        Ok(date) => {
            let seconds = (date.assume_utc() - OffsetDateTime::now_utc()).whole_seconds();
            Duration::from_secs(seconds.clamp(0, 86400) as u64)
        }
        Err(_) => Duration::ZERO,
    }
}

/// 下载上游文件：任务已在上游完成并计费，网络错误与上游的 408、429、5xx 响应稍后重试
pub(crate) async fn download(address: &str, limit: u64) -> Result<Vec<u8>> {
    match Url::parse(address) {
        Ok(parsed)
            if parsed.host_str().is_some_and(|host| !host.is_empty())
                && parsed.username().is_empty()
                && parsed.password().is_none()
                && matches!(parsed.scheme(), "https" | "http") => {}
        _ => return Err(Error::msg("上游返回了无效的文件地址")),
    }

    let mut delay = download_delay();

    for attempt in 1.. {
        let result = Channel::default().send(CLIENT.get(address), limit).await;

        match result {
            Err(ref error) if attempt < DOWNLOAD_ATTEMPTS && retryable_download(error) => {}
            other => return other,
        }

        tokio::time::sleep(delay).await;
        delay *= 2;
    }

    unreachable!()
}

/// 下载上游文件与查询上游结果的错误可以重试：网络错误、读取中断与上游的 408、429、5xx 响应，文件过大不重试
pub(crate) fn retryable_download(error: &Error) -> bool {
    match error {
        Error::Api(failure) => matches!(failure.status_code, 408 | 429) || failure.status_code >= 500,
        Error::Network(_) => true,
        Error::Message(_) => false,
    }
}

/// 参考图、参考视频与参考音频的类型对应的扩展名
fn media_extension(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => ".png",
        "image/jpeg" => ".jpg",
        "image/webp" => ".webp",
        "video/mp4" => ".mp4",
        "video/webm" => ".webm",
        "video/quicktime" => ".mov",
        "audio/mpeg" => ".mp3",
        "audio/wave" => ".wav",
        _ => "",
    }
}

/// 判断数据是否以 MPEG Layer III 帧头开头，用于认出没有 ID3 标签的 MP3
pub fn mp3_frame(data: &[u8]) -> bool {
    if data.len() < 4 || data[0] != 0xFF || data[1] & 0xE0 != 0xE0 {
        return false;
    }

    let (version, layer) = ((data[1] >> 3) & 0x03, (data[1] >> 1) & 0x03);
    let (bitrate, sample_rate) = (data[2] >> 4, (data[2] >> 2) & 0x03);

    version != 0x01 && layer == 0x01 && bitrate != 0x0F && sample_rate != 0x03
}

/// 识别参考图、参考视频与参考音频的类型与扩展名，QuickTime 按 `ftyp` 的 `qt` 品牌识别，没有 ID3 标签的 MP3 按帧头识别；不是可上传的类型时扩展名为空
pub fn media_type(data: &[u8]) -> (String, &'static str) {
    let mut content_type = detect_content_type(data).to_owned();

    if content_type == "application/octet-stream" {
        if data.len() >= 12 && &data[4..8] == b"ftyp" && &data[8..12] == b"qt  " {
            content_type = "video/quicktime".to_owned();
        } else if mp3_frame(data) {
            content_type = "audio/mpeg".to_owned();
        }
    }

    let extension = media_extension(&content_type);

    (content_type, extension)
}

/// 图片的内容类型，用于拼 data URL
pub(crate) fn image_content_type(data: &[u8]) -> &'static str {
    detect_content_type(data)
}

/// 把文件拼成 data URL
pub(crate) fn data_url(data: &[u8]) -> String {
    use base64::Engine as _;

    format!("data:{};base64,{}", image_content_type(data), base64::engine::general_purpose::STANDARD.encode(data))
}

/// 按 Go 的 `fmt.Sprint` 写出 JSON 值：字符串原样，整数值的数字不带小数点，布尔与 null 按 Go 的写法
pub(crate) fn go_sprint(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "<nil>".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => match number.as_f64() {
            Some(float) if number.is_f64() && float.fract() == 0.0 && float.abs() < 1e21 => format!("{}", float as i64),
            _ => number.to_string(),
        },
        other => other.to_string(),
    }
}

/// 与 Go 的 `http.DetectContentType` 一致的内容类型嗅探
pub(crate) fn detect_content_type(data: &[u8]) -> &'static str {
    let data = &data[..data.len().min(512)];

    // 跳过开头的空白
    let first = data.iter().position(|byte| !matches!(byte, b'\t' | b'\n' | 0x0C | b'\r' | b' ')).unwrap_or(data.len());
    let trimmed = &data[first..];

    for (prefix, content_type) in HTML_SIGNATURES {
        if trimmed.len() > prefix.len()
            && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix)
            && matches!(trimmed[prefix.len()], b' ' | b'>')
        {
            return content_type;
        }
    }

    if trimmed.starts_with(b"<?xml") {
        return "text/xml; charset=utf-8";
    }

    for (prefix, content_type) in EXACT_SIGNATURES {
        if data.starts_with(prefix) {
            return content_type;
        }
    }

    // 带掩码的签名
    if data.len() >= 12 && &data[..4] == b"RIFF" {
        match &data[8..] {
            tail if tail.starts_with(b"WEBPVP") => return "image/webp",
            tail if tail.starts_with(b"WAVE") => return "audio/wave",
            tail if tail.starts_with(b"AVI ") => return "video/avi",
            _ => {}
        }
    }

    if data.len() >= 12 && &data[..4] == b"FORM" && &data[8..12] == b"AIFF" {
        return "audio/aiff";
    }

    if data.len() >= 8 && &data[4..8] == b"ftyp" {
        let size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;

        if data.len() >= size && size.is_multiple_of(4) {
            let mut start = 8;

            while start + 3 <= size.min(data.len()) {
                if start != 12 && data[start..].starts_with(b"mp4") {
                    return "video/mp4";
                }

                start += 4;
            }
        }
    }

    if data.starts_with(&[0x00, 0x00, 0x01, 0x00]) {
        return "image/vnd.microsoft.icon";
    }

    if data.starts_with(&[0x00, 0x00, 0x02, 0x00]) {
        return "image/x-icon";
    }

    if data.len() >= 4 && data.starts_with(b"OggS\x00") {
        return "application/ogg";
    }

    if data.len() >= 4 && data.starts_with(b"\x1A\x45\xDF\xA3") {
        return "video/webm";
    }

    if data.len() >= 3 && data.starts_with(b"ID3") {
        return "audio/mpeg";
    }

    if data.len() >= 8 && data.starts_with(b"MThd\x00\x00\x00\x06") {
        return "audio/midi";
    }

    // 没有二进制字节的按文本处理
    let binary = data.iter().any(|&byte| matches!(byte, 0x00..=0x08 | 0x0B | 0x0E..=0x1A | 0x1C..=0x1F));

    if !binary { "text/plain; charset=utf-8" } else { "application/octet-stream" }
}

const HTML_SIGNATURES: &[(&[u8], &str)] = &[
    (b"<!DOCTYPE HTML", "text/html; charset=utf-8"),
    (b"<HTML", "text/html; charset=utf-8"),
    (b"<HEAD", "text/html; charset=utf-8"),
    (b"<SCRIPT", "text/html; charset=utf-8"),
    (b"<IFRAME", "text/html; charset=utf-8"),
    (b"<H1", "text/html; charset=utf-8"),
    (b"<DIV", "text/html; charset=utf-8"),
    (b"<FONT", "text/html; charset=utf-8"),
    (b"<TABLE", "text/html; charset=utf-8"),
    (b"<A", "text/html; charset=utf-8"),
    (b"<STYLE", "text/html; charset=utf-8"),
    (b"<TITLE", "text/html; charset=utf-8"),
    (b"<B", "text/html; charset=utf-8"),
    (b"<BODY", "text/html; charset=utf-8"),
    (b"<BR", "text/html; charset=utf-8"),
    (b"<P", "text/html; charset=utf-8"),
    (b"<!--", "text/html; charset=utf-8"),
];

const EXACT_SIGNATURES: &[(&[u8], &str)] = &[
    (b"%PDF-", "application/pdf"),
    (b"%!PS-Adobe-", "application/postscript"),
    (b"\xFE\xFF", "text/plain; charset=utf-16be"),
    (b"\xFF\xFE", "text/plain; charset=utf-16le"),
    (b"\xEF\xBB\xBF", "text/plain; charset=utf-8"),
    (b"GIF87a", "image/gif"),
    (b"GIF89a", "image/gif"),
    (b"\x89PNG\x0D\x0A\x1A\x0A", "image/png"),
    (b"\xFF\xD8\xFF", "image/jpeg"),
    (b"BM", "image/bmp"),
    (b"wOFF\x00\x01\x00\x00", "font/woff"),
    (b"wOF2\x00\x01\x00\x00", "font/woff2"),
    (b"\x1F\x8B\x08", "application/x-gzip"),
    (b"PK\x03\x04", "application/zip"),
    (b"Rar!\x1A\x07\x00", "application/x-rar-compressed"),
    (b"Rar!\x1A\x07\x01\x00", "application/x-rar-compressed"),
    (b"\x00asm", "application/wasm"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_media() {
        let png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
        assert_eq!(media_type(png), ("image/png".to_owned(), ".png"));
        assert_eq!(media_type(b"\xff\xd8\xff\xe0abc").1, ".jpg");
        assert_eq!(media_type(b"RIFF\0\0\0\0WEBPVP8 ").1, ".webp");
        assert_eq!(media_type(b"RIFF\0\0\0\0WAVEfmt ").0, "audio/wave");
        assert_eq!(media_type(b"ID3\x04\0\0\0\0\0\0").1, ".mp3");
        assert_eq!(media_type(&[0xFF, 0xFB, 0x90, 0x00, 0, 0]).1, ".mp3");
        assert_eq!(media_type(b"\0\0\0\x14ftypqt  \0\0\0\0qt  ").1, ".mov");
        assert_eq!(media_type(b"\0\0\0\x18ftypmp42\0\0\0\0mp42isom").1, ".mp4");
        assert_eq!(media_type(b"\x1a\x45\xdf\xa3\0\0").1, ".webm");
        assert_eq!(media_type(b"hello").1, "");
    }

    #[test]
    fn data_url_uses_sniffed_type() {
        assert_eq!(data_url(b"\x89PNG\r\n\x1a\n"), "data:image/png;base64,iVBORw0KGgo=");
    }

    #[test]
    fn go_sprint_matches_go() {
        assert_eq!(go_sprint(&serde_json::json!(5)), "5");
        assert_eq!(go_sprint(&serde_json::json!(5.0)), "5");
        assert_eq!(go_sprint(&serde_json::json!(0.5)), "0.5");
        assert_eq!(go_sprint(&serde_json::json!(true)), "true");
        assert_eq!(go_sprint(&serde_json::json!("a")), "a");
    }

    #[test]
    fn retry_after_parses_seconds() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));
        assert_eq!(retry_after(&headers), Duration::from_secs(7));
        headers.insert(RETRY_AFTER, HeaderValue::from_static("999999"));
        assert_eq!(retry_after(&headers), Duration::from_secs(86400));
        headers.insert(RETRY_AFTER, HeaderValue::from_static("junk"));
        assert_eq!(retry_after(&headers), Duration::ZERO);
    }
}
