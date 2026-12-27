use std::sync::{Arc, Mutex};

use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use url::Url;

pub mod account;
pub mod billing;
pub mod canvas;
pub mod canvas_live;
pub mod canvas_projects;
pub mod channels;
pub mod library;
pub mod mcp;
pub mod models;
pub mod referral;
pub mod site;
pub mod teams;

use crate::{auth::Handoff, config, session_file};

const SESSION_COOKIE: &str = "sp_session";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// 交接码无效或已过期，交接仍在进行，用户可重新在浏览器里确认
    #[error("the sign-in code is invalid or expired")]
    Expired,
    /// 登录会话失效
    #[error("not signed in")]
    Unauthorized,
    /// 站点返回的错误信息，可能为空
    #[error("{0}")]
    Server(String),
    /// 非 2xx 响应：状态码与站点给出的原因
    #[error("{message}")]
    Status { status: u16, message: String },
    /// 429：`retry_after` 为还需等待的秒数，取响应头 `Retry-After`，没有时取响应体的 `retryAfter`
    #[error("{message}")]
    RateLimited { message: String, retry_after: Option<u64> },
    /// 402：积分不足等需要先付费的请求
    #[error("{message}")]
    PaymentRequired { message: String },
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    /// 响应不是预期的 JSON
    #[error("unexpected response: {0}")]
    Decode(#[from] serde_json::Error),
    #[error("secure storage error: {0}")]
    Vault(#[from] keyring::Error),
    #[error("cannot save the session: {0}")]
    Session(#[from] std::io::Error),
}

/// 当前登录的账户，字段与站点 `GET /api/session` 一致，只取客户端用到的
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Account {
    #[serde(default)]
    pub id: i64,
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub workspace: Option<account::Workspace>,
}

#[derive(Serialize)]
struct Exchange<'a> {
    code: &'a str,
    verifier: &'a str,
}

#[derive(Deserialize)]
struct Failure {
    #[serde(default)]
    message: String,
}

/// 站点接口的客户端：登录会话令牌存在用户数据目录的 `session` 文件，请求时以 Cookie 带上
pub struct Client {
    http: reqwest::Client,
    site: Url,
    token: Arc<Mutex<Option<String>>>,
    /// 访客独立使用分享链接下的画布接口
    shared: Option<String>,
    /// 令牌是否与本机的 `session` 文件同步；测试用的客户端不读写这个文件
    persist: bool,
}

/// 已完成兑换、待界面确认的登录。取消或重试时直接丢弃
pub struct Login {
    account: Account,
    token: String,
    site: Url,
}

/// 一次请求的完整响应：非 2xx 不转成错误，供需要读取错误响应体的接口自行处理
#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub headers: header::HeaderMap,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn is_success(&self) -> bool {
        self.status.is_success()
    }

    /// 把响应体解析为 JSON；没有内容（204 或空体）按 `null` 解析
    pub fn json<T: serde::de::DeserializeOwned>(&self) -> Result<T, Error> {
        if self.status == StatusCode::NO_CONTENT || self.body.iter().all(u8::is_ascii_whitespace) {
            return Ok(serde_json::from_value(serde_json::Value::Null)?);
        }

        Ok(serde_json::from_slice(&self.body)?)
    }

    /// 非 2xx 响应的原因：依次取响应体的 `message` 与 `error`，没有时取状态码的说明
    pub fn message(&self) -> String {
        #[derive(Deserialize)]
        struct Body {
            message: Option<String>,
            error: Option<String>,
        }

        serde_json::from_slice::<Body>(&self.body)
            .ok()
            .and_then(|body| body.message.or(body.error))
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| self.status.canonical_reason().unwrap_or_default().to_owned())
    }

    /// 非 2xx 响应对应的错误：429 为 `RateLimited`，402 为 `PaymentRequired`，其余为 `Status`
    pub fn failure(&self) -> Error {
        let message = self.message();

        match self.status {
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_after = self
                    .headers
                    .get(header::RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.trim().parse().ok())
                    .or_else(|| serde_json::from_slice::<serde_json::Value>(&self.body).ok()?.get("retryAfter")?.as_u64());

                Error::RateLimited { message, retry_after }
            }
            StatusCode::PAYMENT_REQUIRED => Error::PaymentRequired { message },
            status => Error::Status { status: status.as_u16(), message },
        }
    }

    /// 2xx 时解析 JSON，否则返回 `failure`
    pub fn into_json<T: serde::de::DeserializeOwned>(self) -> Result<T, Error> {
        if self.is_success() { self.json() } else { Err(self.failure()) }
    }
}

/// 拼接查询串：值会做百分号编码，`None` 的项省略
pub fn with_query(path: &str, query: &[(&str, Option<String>)]) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    let mut any = false;

    for (name, value) in query {
        if let Some(value) = value {
            serializer.append_pair(name, value);
            any = true;
        }
    }

    if any { format!("{path}?{}", serializer.finish()) } else { path.to_owned() }
}

impl Client {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("valid http client");
        let site = config::site();
        let (token, persist) = session_file::load(&site);

        Self { http, site, token: Arc::new(Mutex::new(token)), shared: None, persist }
    }

    /// 指定站点与会话令牌的客户端，不读写本机的 `session` 文件；用于测试与不经本机会话的场景
    pub fn with_site(site: Url, token: Option<String>) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("valid http client");

        Self { http, site, token: Arc::new(Mutex::new(token)), shared: None, persist: false }
    }

    /// 站点的根地址
    pub fn site(&self) -> &Url {
        &self.site
    }

    /// 是否保存着登录会话，不核对是否仍然有效
    pub fn has_session(&self) -> bool {
        self.token.lock().unwrap().is_some()
    }

    /// 将会话移交给新客户端，旧工作区的后台任务无法再发起带会话的请求
    pub fn transfer_session(&self) -> Self {
        self.with_token(self.token.lock().unwrap().take())
    }

    /// 释放旧工作区持有的会话，回到匿名界面。网络故障或取消登录时保留站点的本机文件
    pub fn disconnect(&self) -> Self {
        self.token.lock().unwrap().take();
        self.with_token(None)
    }

    fn with_token(&self, token: Option<String>) -> Self {
        Self { http: self.http.clone(), site: self.site.clone(), token: Arc::new(Mutex::new(token)), shared: None, persist: self.persist }
    }

    /// 站内路径的完整地址与带登录会话的请求头，供播放器等直接读取站内文件的组件使用；没有保存会话时请求头为空
    pub fn file_source(&self, path: &str) -> (String, Vec<(String, String)>) {
        if self.shared.is_some() {
            return (self.shared_file(path).map(String::from).unwrap_or_default(), Vec::new());
        }
        let headers = self.cookie().map(|cookie| vec![("Cookie".to_owned(), cookie)]).unwrap_or_default();

        (self.url(path).to_string(), headers)
    }

    fn url(&self, path: &str) -> Url {
        self.site.join(path).expect("valid path")
    }

    fn cookie(&self) -> Option<String> {
        self.token.lock().unwrap().as_ref().map(|token| format!("{SESSION_COOKIE}={token}"))
    }

    /// 交接码兑换与本机登录分开，响应返回时原登录请求可能已取消
    pub async fn exchange(&self, handoff: &Handoff) -> Result<Login, Error> {
        let response = self
            .http
            .post(self.url("/api/desktop/session"))
            .json(&Exchange { code: &handoff.code, verifier: &handoff.verifier })
            .send()
            .await?;

        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(Error::Expired);
        }

        if !status.is_success() {
            let message = response.json::<Failure>().await.map(|failure| failure.message).unwrap_or_default();
            return Err(Error::Server(message));
        }

        let token = response
            .headers()
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .find_map(|value| value.strip_prefix(&format!("{SESSION_COOKIE}=")))
            .and_then(|value| value.split(';').next())
            .filter(|value| !value.trim().is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Error::Server(String::new()))?;

        Ok(Login { account: response.json().await?, token, site: self.site.clone() })
    }

    /// 确认本次登录，为新账户创建独立客户端，旧工作区和访客无法使用新令牌
    pub fn activate(&self, login: Login) -> Result<(Self, Account), Error> {
        if login.site.origin() != self.site.origin() || self.shared.is_some() {
            return Err(Error::Expired);
        }
        let mut old = self.token.lock().unwrap();
        if self.persist {
            session_file::save(&self.site, &login.token)?;
        }
        old.take();
        Ok((self.with_token(Some(login.token)), login.account))
    }

    /// 读取当前账户，服务端拒绝本次会话时清除对应令牌
    pub async fn account(&self) -> Result<Account, Error> {
        self.get("/api/session").await
    }

    /// 调用时同步移除本机会话，返回的任务只向站点注销本次登录
    pub fn sign_out(&self) -> impl Future<Output = Result<(), Error>> + Send + 'static + use<> {
        let request = self.cookie().map(|cookie| self.http.delete(self.url("/api/session")).header(header::COOKIE, cookie));
        let result = self.forget();
        async move {
            if let Some(request) = request {
                let _ = request.send().await;
            }
            result
        }
    }

    /// 构造带登录会话的请求，路径相对平台站点；没有保存会话时返回 `Unauthorized`
    pub fn request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, Error> {
        if self.shared.is_some() {
            return self.shared_request(method, path);
        }
        let cookie = self.cookie().ok_or(Error::Unauthorized)?;

        Ok(self.http.request(method, self.url(path)).header(header::COOKIE, cookie))
    }

    /// 仅在服务端拒绝当前请求携带的会话时退出。匿名文件和公开接口的响应保留状态码
    async fn send(&self, request: reqwest::RequestBuilder) -> Result<reqwest::Response, Error> {
        let (http, request) = request.build_split();
        let request = request?;
        let cookie = request.headers().get(header::COOKIE).cloned();
        let response = http.execute(request).await?;
        if response.status() == StatusCode::UNAUTHORIZED
            && let Some(cookie) = cookie
            && self.cookie().is_some_and(|current| current.as_bytes() == cookie.as_bytes())
        {
            self.forget()?;
            return Err(Error::Unauthorized);
        }
        Ok(response)
    }

    /// 发送请求并读出完整响应，当前会话失效时返回 `Unauthorized`
    pub async fn exec(&self, request: reqwest::RequestBuilder) -> Result<Reply, Error> {
        let response = self.send(request).await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await?.to_vec();

        Ok(Reply { status, headers, body })
    }

    /// 发送请求并解析 JSON 响应：401 清除本机保存的令牌并返回 `Unauthorized`，429 为 `RateLimited`，402 为 `PaymentRequired`，
    /// 其他非 2xx 返回 `Status`，204 与空响应体按 `null` 解析
    pub async fn json<T: serde::de::DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> Result<T, Error> {
        self.exec(request).await?.into_json()
    }

    /// 读取接口的 JSON：`GET path`
    pub async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::GET, path)?).await
    }

    /// 提交 JSON 并读取响应：`POST path`
    pub async fn post<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::POST, path)?.json(body)).await
    }

    /// 提交 JSON 并读取响应：`PUT path`
    pub async fn put<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::PUT, path)?.json(body)).await
    }

    /// 提交 JSON 并读取响应：`PATCH path`
    pub async fn patch<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::PATCH, path)?.json(body)).await
    }

    /// 不带请求体的请求：`method path`，用于 `POST`、`PUT`、`DELETE`
    pub async fn call<T: serde::de::DeserializeOwned>(&self, method: reqwest::Method, path: &str) -> Result<T, Error> {
        self.json(self.request(method, path)?).await
    }

    /// 提交 multipart 表单并读取响应：`POST path`
    pub async fn post_form<T: serde::de::DeserializeOwned>(&self, path: &str, form: reqwest::multipart::Form) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::POST, path)?.multipart(form)).await
    }

    /// 读取站内文件（预览图等）：路径必须是站内的绝对路径，完整地址与 `//host` 会把登录会话发给别的主机，一律拒绝；
    /// 返回文件内容与响应的 `Content-Type`
    pub async fn bytes(&self, path: &str) -> Result<(Vec<u8>, Option<String>), Error> {
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(Error::Server("invalid file path".to_owned()));
        }

        let response = self.send(self.request(reqwest::Method::GET, path)?).await?;
        let status = response.status();

        if !status.is_success() {
            return Err(Error::Status { status: status.as_u16(), message: status.canonical_reason().unwrap_or_default().to_owned() });
        }

        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or_default().trim().to_owned());

        Ok((response.bytes().await?.to_vec(), content_type))
    }

    /// 清除本机的登录会话
    fn forget(&self) -> Result<(), Error> {
        if let Some(token) = self.token.lock().unwrap().take()
            && self.persist
        {
            session_file::remove_if(&self.site, Some(&token))?;
        }

        Ok(())
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}
