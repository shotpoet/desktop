//! 测试用的本机模拟上游：一个只处理带 `Content-Length` 请求体的 HTTP/1.1 服务，记录收到的请求，按处理函数返回响应

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// 收到的一次请求，`path` 含查询串，请求头名为小写
#[derive(Clone, Debug, Default)]
pub struct Recorded {
    pub method: String,
    pub path: String,
    pub headers: BTreeMap<String, String>,
    pub body: Vec<u8>,
}

impl Recorded {
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// 模拟上游的响应
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn json(status: u16, body: serde_json::Value) -> Self {
        Self { status, headers: vec![("Content-Type".into(), "application/json".into())], body: body.to_string().into_bytes() }
    }

    pub fn bytes(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self { status, headers: Vec::new(), body: body.into() }
    }

    pub fn with_header(mut self, name: &str, value: &str) -> Self {
        self.headers.push((name.to_owned(), value.to_owned()));
        self
    }
}

/// 运行中的模拟上游，`base` 形如 `http://127.0.0.1:端口`
pub struct Mock {
    pub base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl Mock {
    /// 按到达顺序收到的全部请求
    pub fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

/// 在本机随机端口启动模拟上游，`handler` 对每个请求返回响应；测试结束时随运行时一并退出
pub async fn serve(handler: impl Fn(&Recorded) -> Reply + Send + Sync + 'static) -> Mock {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(Mutex::new(Vec::new()));
    let handler = Arc::new(handler);
    let log = requests.clone();

    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else { return };
            let handler = handler.clone();
            let log = log.clone();

            tokio::spawn(async move {
                let mut buffer = Vec::new();

                loop {
                    // 读到完整的请求头
                    let header_end = loop {
                        if let Some(position) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
                            break position + 4;
                        }

                        let mut chunk = [0u8; 8192];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                        }
                    };

                    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
                    let mut lines = head.split("\r\n");
                    let mut request_line = lines.next().unwrap_or_default().split(' ');
                    let mut recorded = Recorded {
                        method: request_line.next().unwrap_or_default().to_owned(),
                        path: request_line.next().unwrap_or_default().to_owned(),
                        ..Default::default()
                    };

                    for line in lines {
                        if let Some((name, value)) = line.split_once(':') {
                            recorded.headers.insert(name.trim().to_lowercase(), value.trim().to_owned());
                        }
                    }

                    let length: usize = recorded.headers.get("content-length").and_then(|value| value.parse().ok()).unwrap_or(0);

                    while buffer.len() < header_end + length {
                        let mut chunk = [0u8; 8192];
                        match stream.read(&mut chunk).await {
                            Ok(0) | Err(_) => return,
                            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
                        }
                    }

                    recorded.body = buffer[header_end..header_end + length].to_vec();
                    buffer.drain(..header_end + length);

                    let reply = handler(&recorded);
                    log.lock().unwrap().push(recorded);

                    let mut response = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\n", reply.status, reply.body.len());

                    for (name, value) in &reply.headers {
                        response.push_str(&format!("{name}: {value}\r\n"));
                    }

                    response.push_str("\r\n");

                    if stream.write_all(response.as_bytes()).await.is_err() || stream.write_all(&reply.body).await.is_err() {
                        return;
                    }
                }
            });
        }
    });

    Mock { base, requests }
}

/// 让测试里的轮询间隔与重试等待缩短到毫秒级
pub fn fast_waits() {
    super::task::FAST_WAIT.store(true, std::sync::atomic::Ordering::Relaxed);
    super::http::DOWNLOAD_DELAY_OVERRIDE.store(2, std::sync::atomic::Ordering::Relaxed);
}
