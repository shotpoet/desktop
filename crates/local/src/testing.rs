//! 测试用的本机模拟云端：`127.0.0.1` 上手写的最小 HTTP 服务，记录收到的请求，按处理函数返回的内容应答；不访问线上站点

use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use serde_json::Value;
use shotpoet_core::credentials::{self, Entry, Saved};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use crate::{
    cloud::{Cloud, CloudError, Credentials, FormParts, check_status, parse_json},
    fsutil::random_hex,
};

#[derive(Clone, Debug)]
pub struct Request {
    pub method: String,
    /// 含查询串
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap()
    }

    /// multipart 表单里字段 `name` 的文本内容
    pub fn field(&self, name: &str) -> Option<String> {
        let text = String::from_utf8_lossy(&self.body).into_owned();
        let marker = format!("name=\"{name}\"");
        let start = text.find(&marker)?;
        let content = &text[start..];
        let content = &content[content.find("\r\n\r\n")? + 4..];

        Some(content[..content.find("\r\n--")?].to_owned())
    }

    /// multipart 表单里字段 `name` 出现的次数
    pub fn parts(&self, name: &str) -> usize {
        String::from_utf8_lossy(&self.body).matches(&format!("name=\"{name}\"")).count()
    }
}

pub enum Reply {
    /// 状态码与 JSON 正文
    Json(u16, &'static str),
    /// 状态码与任意正文
    Bytes(u16, Vec<u8>),
    /// 不应答直接断开连接
    Drop,
    /// 等一段时间再应答
    Slow(Duration, Box<Reply>),
}

pub struct Mock {
    pub base: String,
    requests: Arc<Mutex<Vec<Request>>>,
    active: Arc<Mutex<Vec<(String, Instant, Option<Instant>)>>>,
}

impl Mock {
    /// 启动服务；`handler` 收到请求与同一路径（不含查询串）此前收到的请求数
    pub async fn start(handler: impl Fn(&Request, usize) -> Reply + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let requests: Arc<Mutex<Vec<Request>>> = Arc::default();
        let active: Arc<Mutex<Vec<(String, Instant, Option<Instant>)>>> = Arc::default();
        let handler = Arc::new(handler);

        tokio::spawn({
            let (requests, active) = (requests.clone(), active.clone());

            async move {
                loop {
                    let Ok((stream, _)) = listener.accept().await else { return };

                    tokio::spawn(serve(stream, handler.clone(), requests.clone(), active.clone()));
                }
            }
        });

        Self { base, requests, active }
    }

    /// 路径（不含查询串）以 `prefix` 开头的请求
    pub fn requests(&self, prefix: &str) -> Vec<Request> {
        self.requests.lock().unwrap().iter().filter(|request| request.path.starts_with(prefix)).cloned().collect()
    }

    /// 路径以 `prefix` 开头的请求同时处理的最大个数
    pub fn max_concurrent(&self, prefix: &str) -> usize {
        let spans: Vec<_> = self.active.lock().unwrap().iter().filter(|(path, ..)| path.starts_with(prefix)).cloned().collect();

        spans
            .iter()
            .map(|(_, start, _)| spans.iter().filter(|(_, other, end)| other <= start && end.is_none_or(|end| end > *start)).count())
            .max()
            .unwrap_or(0)
    }

    /// 等到路径以 `prefix` 开头的请求至少有 `count` 个
    pub async fn wait(&self, prefix: &str, count: usize) -> Vec<Request> {
        wait_until(|| self.requests(prefix).len() >= count).await;

        self.requests(prefix)
    }
}

/// 等到条件成立，最多 15 秒
pub async fn wait_until(condition: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);

    while !condition() {
        assert!(Instant::now() < deadline, "timed out waiting for the condition");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

async fn serve(
    mut stream: tokio::net::TcpStream,
    handler: Arc<impl Fn(&Request, usize) -> Reply + Send + Sync + 'static>,
    requests: Arc<Mutex<Vec<Request>>>,
    active: Arc<Mutex<Vec<(String, Instant, Option<Instant>)>>>,
) {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];

    let header_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }

        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(count) => buffer.extend_from_slice(&chunk[..count]),
        }
    };

    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next().unwrap_or_default().to_owned(), first.next().unwrap_or_default().to_owned());
    let headers: HashMap<String, String> =
        lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.trim().to_lowercase(), value.trim().to_owned())).collect();
    let length: usize = headers.get("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);
    let mut body = buffer[header_end + 4..].to_vec();

    while body.len() < length {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(count) => body.extend_from_slice(&chunk[..count]),
        }
    }

    let request = Request { method, path, headers, body };
    let bare = request.path.split('?').next().unwrap_or_default().to_owned();
    let before = {
        let mut requests = requests.lock().unwrap();
        let before = requests.iter().filter(|earlier| earlier.path.split('?').next() == Some(bare.as_str())).count();

        requests.push(request.clone());

        before
    };

    let span = {
        let mut active = active.lock().unwrap();

        active.push((bare.clone(), Instant::now(), None));
        active.len() - 1
    };

    let mut reply = handler(&request, before);

    while let Reply::Slow(delay, next) = reply {
        tokio::time::sleep(delay).await;
        reply = *next;
    }

    active.lock().unwrap()[span].2 = Some(Instant::now());

    let (status, content_type, payload) = match reply {
        Reply::Json(status, text) => (status, "application/json", text.as_bytes().to_vec()),
        Reply::Bytes(status, bytes) => (status, "application/octet-stream", bytes),
        Reply::Drop | Reply::Slow(..) => return,
    };

    let head =
        format!("HTTP/1.1 {status} X\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", payload.len());

    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(&payload).await;
    let _ = stream.shutdown().await;
}

/// 直连模拟云端的实现：没有登录会话，路径接在模拟服务的地址后面
pub struct HttpCloud {
    http: reqwest::Client,
    base: String,
}

impl HttpCloud {
    pub fn new(mock: &Mock) -> Arc<Self> {
        Arc::new(Self { http: reqwest::Client::new(), base: mock.base.clone() })
    }
}

fn network(error: reqwest::Error) -> CloudError {
    CloudError::Network(error.to_string())
}

impl Cloud for HttpCloud {
    async fn get(&self, path: &str) -> Result<Value, CloudError> {
        parse_json(self.http.get(format!("{}{path}", self.base)).send().await.map_err(network)?).await
    }

    async fn post(&self, path: &str, body: &Value) -> Result<Value, CloudError> {
        parse_json(self.http.post(format!("{}{path}", self.base)).json(body).send().await.map_err(network)?).await
    }

    async fn post_form(&self, path: &str, form: &FormParts) -> Result<Value, CloudError> {
        parse_json(self.http.post(format!("{}{path}", self.base)).multipart(form.to_form()).send().await.map_err(network)?).await
    }

    async fn download(&self, path: &str) -> Result<reqwest::Response, CloudError> {
        check_status(self.http.get(format!("{}{path}", self.base)).send().await.map_err(network)?).await
    }
}

/// 内存里的渠道凭证，不碰系统钥匙串
#[derive(Default)]
pub struct MemoryCredentials {
    pub available: bool,
    pub entries: Mutex<BTreeMap<String, (Entry, Option<Saved>)>>,
    pub rejects: AtomicUsize,
}

impl MemoryCredentials {
    pub fn with(channels: &[(&str, bool)]) -> Arc<Self> {
        let store = Self { available: true, ..Default::default() };

        for (channel, rejected) in channels {
            let entry = Entry {
                provider: "ark".to_owned(),
                base_url: "https://upstream.invalid".to_owned(),
                rejected: *rejected,
                has_workflow: false,
            };
            let saved = Saved {
                api_key: "sk-test".to_owned(),
                workflow: None,
                provider: "ark".to_owned(),
                base_url: "https://upstream.invalid".to_owned(),
            };

            store.entries.lock().unwrap().insert((*channel).to_owned(), (entry, Some(saved)));
        }

        Arc::new(store)
    }
}

impl Credentials for MemoryCredentials {
    fn available(&self) -> bool {
        self.available
    }

    fn list(&self) -> Result<BTreeMap<String, Entry>, credentials::Error> {
        Ok(self.entries.lock().unwrap().iter().map(|(channel, (entry, _))| (channel.clone(), entry.clone())).collect())
    }

    fn read(&self, channel: &str) -> Result<Option<Saved>, credentials::Error> {
        Ok(self.entries.lock().unwrap().get(channel).and_then(|(_, saved)| saved.clone()))
    }

    fn reject(&self, channel: &str, _api_key: &str) -> Result<(), credentials::Error> {
        self.rejects.fetch_add(1, Ordering::SeqCst);

        if let Some((entry, _)) = self.entries.lock().unwrap().get_mut(channel) {
            entry.rejected = true;
        }

        Ok(())
    }
}

pub fn scratch(name: &str) -> PathBuf {
    let directory = std::env::temp_dir().join(format!("shotpoet-local-{name}-{}-{}", std::process::id(), random_hex(4)));
    std::fs::create_dir_all(&directory).unwrap();

    directory
}
