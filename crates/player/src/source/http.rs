//! 在线音视频按需读取字节区间。原地址鉴权后得到的存储地址在短时间内复用，存储地址使用独立请求

use std::{
    collections::HashMap,
    io::{self, Read, Seek, SeekFrom},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

use reqwest::{
    StatusCode, Url,
    blocking::{Client, Response},
    header::{CONTENT_RANGE, HeaderMap, HeaderName, HeaderValue, LOCATION, RANGE},
    redirect::Policy,
};

use super::stream::{Input, Stream};
use crate::error::{Error, Result};

static HTTP: LazyLock<reqwest::Result<Client>> = LazyLock::new(|| {
    Client::builder()
        .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
});

/// 存储地址的复用时长，短于地址本身 15 分钟的有效期
const REUSE: Duration = Duration::from_secs(300);

/// 原地址与请求头
type Origin = (String, Vec<(String, String)>);

/// 按原地址与请求头保存的存储地址。探测、音频与画面各打开一次流，只有第一次需要鉴权
static TARGETS: LazyLock<Mutex<HashMap<Origin, (Url, Instant)>>> = LazyLock::new(Default::default);

struct Resource {
    url: Url,
    headers: HeaderMap,
    source: Origin,
}

fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn address(url: &str) -> io::Result<Url> {
    let url = Url::parse(url).map_err(|_| invalid())?;
    if !matches!(url.scheme(), "https" | "http") || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    Ok(url)
}

impl Resource {
    fn new(url: &str, pairs: &[(String, String)]) -> io::Result<Self> {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            let value = HeaderValue::from_str(value).map_err(|_| invalid())?;
            headers.insert(name, value);
        }
        Ok(Self { url: address(url)?, headers, source: (url.to_owned(), pairs.to_vec()) })
    }

    fn known(&self) -> Option<Url> {
        let mut targets = TARGETS.lock().unwrap();
        targets.retain(|_, (_, at)| at.elapsed() < REUSE);
        targets.get(&self.source).map(|(url, _)| url.clone())
    }

    fn request(&self, offset: u64) -> io::Result<Response> {
        let http = HTTP.as_ref().map_err(|_| invalid())?;
        let range = format!("bytes={offset}-");
        if let Some(target) = self.known() {
            // 存储地址失效或读取失败时重新鉴权
            if let Ok(response) = http.get(target).header(RANGE, &range).send()
                && response.status().is_success()
            {
                return Ok(response);
            }
            TARGETS.lock().unwrap().remove(&self.source);
        }
        let response = http
            .get(self.url.clone())
            .headers(self.headers.clone())
            .header(RANGE, &range)
            .send()
            .map_err(|err| io::Error::other(err.without_url()))?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let target = address(response.headers().get(LOCATION).and_then(|v| v.to_str().ok()).ok_or_else(invalid)?)?;
        if target.scheme() != "https" {
            return Err(invalid());
        }
        let response = http.get(target.clone()).header(RANGE, range).send().map_err(|err| io::Error::other(err.without_url()))?;
        if response.status().is_success() {
            TARGETS.lock().unwrap().insert(self.source.clone(), (target, Instant::now()));
        }
        Ok(response)
    }

    fn stream(self) -> io::Result<Stream> {
        let response = self.request(0)?;
        let stream = match response.status() {
            StatusCode::PARTIAL_CONTENT => {
                let total = length(&response, 0)?;
                Stream::from_read_seek(Reader { source: self, response, total, position: 0, received: 0 })
            }
            StatusCode::OK => Stream::from_read(response),
            _ => return Err(invalid()),
        };
        stream.map_err(io::Error::other)
    }
}

fn length(response: &Response, offset: u64) -> io::Result<u64> {
    let header = response.headers().get(CONTENT_RANGE).and_then(|v| v.to_str().ok()).ok_or_else(invalid)?;
    let (segment, size) = header.strip_prefix("bytes ").and_then(|s| s.split_once('/')).ok_or_else(invalid)?;
    let (start, end) = segment.split_once('-').ok_or_else(invalid)?;
    let number = |s: &str| s.parse::<u64>().map_err(|_| invalid());
    let (start, end, total) = (number(start)?, number(end)?, number(size)?);
    if start != offset || end < start || end >= total || response.content_length().is_some_and(|n| n != end - start + 1) {
        return Err(invalid());
    }
    Ok(total)
}

struct Reader {
    source: Resource,
    response: Response,
    total: u64,
    position: u64,
    received: u64,
}

impl Seek for Reader {
    // FFmpeg 读取长度时先跳到末尾再还原位置，等实际读取时再换流
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.position = match from {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(n) => self.position.checked_add_signed(n),
            SeekFrom::End(n) => self.total.checked_add_signed(n),
        }
        .ok_or_else(invalid)?;
        Ok(self.position)
    }
}

impl Reader {
    fn reopen(&mut self) -> io::Result<()> {
        let response = self.source.request(self.position)?;
        if response.status() != StatusCode::PARTIAL_CONTENT || length(&response, self.position)? != self.total {
            return Err(invalid());
        }
        self.response = response;
        self.received = self.position;
        Ok(())
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.position >= self.total {
            return Ok(0);
        }
        if self.received != self.position {
            self.reopen()?;
        }
        let count = match self.response.read(buf) {
            Ok(0) | Err(_) => {
                self.reopen()?;
                self.response.read(buf)?
            }
            Ok(n) => n,
        };
        if count == 0 || count as u64 > self.total - self.position {
            return Err(invalid());
        }
        self.position += count as u64;
        self.received = self.position;
        Ok(count)
    }
}

pub(super) fn open(url: &str, headers: &[(String, String)]) -> Result<Input> {
    let source = Resource::new(url, headers).map_err(|_| Error::Invalid("素材地址无效".into()))?;
    let name = source.url.path_segments().and_then(|mut s| s.next_back()).map(str::to_owned);
    let stream = source.stream().map_err(|_| Error::Invalid("无法读取在线素材".into()))?;
    Ok(stream.open(name.as_deref())?)
}
