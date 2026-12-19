//! 测试用的本机模拟站点：在 `127.0.0.1` 的随机端口上手写的 HTTP 服务，记录收到的请求并按回调返回预设的响应

#![allow(dead_code)]

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use serde_json::Value;
use shotpoet_core::api::Client;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// 收到的一次请求：`path` 含查询串，请求头名称为小写
#[derive(Clone, Debug)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(&name.to_ascii_lowercase()).map(String::as_str)
    }

    /// 请求体按 JSON 解析
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// multipart 请求体里是否出现了某个字段名（`name="field"`）
    pub fn has_field(&self, field: &str) -> bool {
        self.text().contains(&format!("name=\"{field}\""))
    }

    /// multipart 请求体里某个文本字段的值，字段不存在时为 `None`
    pub fn field(&self, field: &str) -> Option<String> {
        let text = self.text();
        let head = format!("name=\"{field}\"");
        let start = text.find(&head)?;
        let rest = &text[start + head.len()..];
        let rest = &rest[rest.find("\r\n\r\n")? + 4..];

        Some(rest[..rest.find("\r\n--")?].to_owned())
    }

    /// 查询串里某个参数的值
    pub fn query(&self, name: &str) -> Option<String> {
        let query = self.path.split_once('?')?.1;

        url::form_urlencoded::parse(query.as_bytes()).find(|(key, _)| key == name).map(|(_, value)| value.into_owned())
    }

    /// 不含查询串的路径
    pub fn route(&self) -> &str {
        self.path.split('?').next().unwrap_or_default()
    }
}

/// 预设的响应
pub struct Canned {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Canned {
    pub fn json(status: u16, body: Value) -> Self {
        Self { status, headers: vec![("Content-Type".into(), "application/json".into())], body: body.to_string().into_bytes() }
    }

    pub fn ok(body: Value) -> Self {
        Self::json(200, body)
    }

    pub fn empty(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Vec::new() }
    }

    pub fn bytes(content_type: &str, body: &[u8]) -> Self {
        Self { status: 200, headers: vec![("Content-Type".into(), content_type.into())], body: body.to_vec() }
    }

    pub fn header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

pub struct Mock {
    pub addr: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Mock {
    /// 启动模拟站点，`handler` 按请求返回响应；服务随测试结束的运行时一起退出
    pub async fn start(handler: impl Fn(&Recorded) -> Canned + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let handler = Arc::new(handler);
        let log = requests.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else { return };
                let handler = handler.clone();
                let log = log.clone();

                tokio::spawn(async move {
                    let Some(request) = read_request(&mut stream).await else { return };
                    let reply = handler(&request);
                    log.lock().unwrap().push(request);

                    let reason = match reply.status {
                        200 => "OK",
                        201 => "Created",
                        204 => "No Content",
                        400 => "Bad Request",
                        401 => "Unauthorized",
                        402 => "Payment Required",
                        403 => "Forbidden",
                        404 => "Not Found",
                        409 => "Conflict",
                        429 => "Too Many Requests",
                        _ => "Status",
                    };
                    let mut head =
                        format!("HTTP/1.1 {} {reason}\r\nContent-Length: {}\r\nConnection: close\r\n", reply.status, reply.body.len());
                    for (name, value) in &reply.headers {
                        head.push_str(&format!("{name}: {value}\r\n"));
                    }
                    head.push_str("\r\n");

                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&reply.body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        Self { addr, requests }
    }

    pub fn url(&self) -> url::Url {
        format!("http://{}", self.addr).parse().unwrap()
    }

    /// 带登录会话（令牌 `test-token`）的客户端，不读写本机的会话文件
    pub fn client(&self) -> Client {
        Client::with_site(self.url(), Some("test-token".into()))
    }

    /// 没有登录会话的客户端
    pub fn anonymous(&self) -> Client {
        Client::with_site(self.url(), None)
    }

    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }

    /// 最近一次请求
    pub fn last(&self) -> Recorded {
        self.requests().pop().expect("no request received")
    }
}

async fn read_request(stream: &mut tokio::net::TcpStream) -> Option<Recorded> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 8192];

    let head_end = loop {
        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break position;
        }

        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
    };

    let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_owned()))
        .collect();

    let mut body = buffer[head_end + 4..].to_vec();

    if headers.get("transfer-encoding").is_some_and(|value| value.eq_ignore_ascii_case("chunked")) {
        // 分块编码：逐块读到 0 长度的结尾块
        let mut decoded = Vec::new();

        loop {
            let line_end = loop {
                if let Some(position) = body.windows(2).position(|window| window == b"\r\n") {
                    break position;
                }
                let read = stream.read(&mut chunk).await.ok()?;
                if read == 0 {
                    return None;
                }
                body.extend_from_slice(&chunk[..read]);
            };

            let size = usize::from_str_radix(String::from_utf8_lossy(&body[..line_end]).trim(), 16).ok()?;
            body.drain(..line_end + 2);

            while body.len() < size + 2 {
                let read = stream.read(&mut chunk).await.ok()?;
                if read == 0 {
                    return None;
                }
                body.extend_from_slice(&chunk[..read]);
            }

            if size == 0 {
                break;
            }

            decoded.extend_from_slice(&body[..size]);
            body.drain(..size + 2);
        }

        body = decoded;
    } else {
        let length: usize = headers.get("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);

        while body.len() < length {
            let read = stream.read(&mut chunk).await.ok()?;
            if read == 0 {
                break;
            }
            body.extend_from_slice(&chunk[..read]);
        }
    }

    Some(Recorded { method, path, headers, body })
}
