use std::sync::Mutex;

use reqwest::{StatusCode, header};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::{auth::Handoff, config, vault};

const SESSION_COOKIE: &str = "sp_session";
const VAULT_SESSION: &str = "session";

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
    #[error("network error: {0}")]
    Network(#[from] reqwest::Error),
    #[error("secure storage error: {0}")]
    Vault(#[from] keyring::Error),
}

/// 当前登录的账户，字段与站点 `GET /api/session` 一致，只取客户端用到的
#[derive(Clone, Debug, Deserialize)]
pub struct Account {
    #[serde(default)]
    pub id: i64,
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub credits: i64,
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

/// 站点接口的客户端：登录会话令牌存在系统钥匙串，请求时以 Cookie 带上
pub struct Client {
    http: reqwest::Client,
    site: Url,
    token: Mutex<Option<String>>,
}

impl Client {
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("ShotPoet-Desktop/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("valid http client");
        let token = vault::get(VAULT_SESSION).ok().flatten().filter(|token| !token.is_empty());

        Self { http, site: config::site(), token: Mutex::new(token) }
    }

    /// 是否保存着登录会话，不核对是否仍然有效
    pub fn has_session(&self) -> bool {
        self.token.lock().unwrap().is_some()
    }

    fn url(&self, path: &str) -> Url {
        self.site.join(path).expect("valid path")
    }

    fn cookie(&self) -> Option<String> {
        self.token.lock().unwrap().as_ref().map(|token| format!("{SESSION_COOKIE}={token}"))
    }

    /// 用交接码换取登录会话，成功后保存会话令牌并返回账户
    pub async fn exchange(&self, handoff: &Handoff) -> Result<Account, Error> {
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
            .map(str::to_owned)
            .ok_or_else(|| Error::Server(String::new()))?;

        vault::set(VAULT_SESSION, &token)?;
        *self.token.lock().unwrap() = Some(token);

        Ok(response.json().await?)
    }

    /// 读取当前账户；会话失效时清除本机保存的令牌
    pub async fn account(&self) -> Result<Account, Error> {
        let Some(cookie) = self.cookie() else {
            return Err(Error::Unauthorized);
        };

        let response = self.http.get(self.url("/api/session")).header(header::COOKIE, cookie).send().await?;

        if response.status() == StatusCode::UNAUTHORIZED {
            self.forget()?;
            return Err(Error::Unauthorized);
        }

        Ok(response.error_for_status()?.json().await?)
    }

    /// 退出登录：通知站点注销会话，并清除本机保存的令牌
    pub async fn sign_out(&self) -> Result<(), Error> {
        if let Some(cookie) = self.cookie() {
            let _ = self.http.delete(self.url("/api/session")).header(header::COOKIE, cookie).send().await;
        }

        self.forget()
    }

    /// 构造带登录会话的请求，路径相对平台站点；没有保存会话时返回 `Unauthorized`
    pub fn request(&self, method: reqwest::Method, path: &str) -> Result<reqwest::RequestBuilder, Error> {
        let cookie = self.cookie().ok_or(Error::Unauthorized)?;

        Ok(self.http.request(method, self.url(path)).header(header::COOKIE, cookie))
    }

    /// 发送请求并解析 JSON 响应：401 清除本机保存的令牌并返回 `Unauthorized`，其他非 2xx 返回 `Status`，204 按 `null` 解析
    pub async fn json<T: serde::de::DeserializeOwned>(&self, request: reqwest::RequestBuilder) -> Result<T, Error> {
        let response = request.send().await?;
        let status = response.status();

        if status == StatusCode::UNAUTHORIZED {
            self.forget()?;
            return Err(Error::Unauthorized);
        }

        if !status.is_success() {
            #[derive(Deserialize)]
            struct Body {
                message: Option<String>,
                error: Option<String>,
            }

            let body = response.json::<Body>().await.ok();
            let message = body.and_then(|body| body.message.or(body.error)).unwrap_or_else(|| status.canonical_reason().unwrap_or_default().to_owned());

            return Err(Error::Status { status: status.as_u16(), message });
        }

        if status == StatusCode::NO_CONTENT {
            return Ok(serde_json::from_value(serde_json::Value::Null).map_err(|error| Error::Server(error.to_string()))?);
        }

        Ok(response.json().await?)
    }

    /// 读取接口的 JSON：`GET path`
    pub async fn get<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::GET, path)?).await
    }

    /// 提交 JSON 并读取响应：`POST path`
    pub async fn post<B: Serialize + ?Sized, T: serde::de::DeserializeOwned>(&self, path: &str, body: &B) -> Result<T, Error> {
        self.json(self.request(reqwest::Method::POST, path)?.json(body)).await
    }

    /// 读取站内文件（预览图等）：路径必须是站内的绝对路径，完整地址与 `//host` 会把登录会话发给别的主机，一律拒绝；
    /// 返回文件内容与响应的 `Content-Type`
    pub async fn bytes(&self, path: &str) -> Result<(Vec<u8>, Option<String>), Error> {
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(Error::Server("invalid file path".to_owned()));
        }

        let response = self.request(reqwest::Method::GET, path)?.send().await?;
        let status = response.status();

        if status == StatusCode::UNAUTHORIZED {
            self.forget()?;
            return Err(Error::Unauthorized);
        }

        if !status.is_success() {
            return Err(Error::Status { status: status.as_u16(), message: status.canonical_reason().unwrap_or_default().to_owned() });
        }

        let content_type = response.headers().get(header::CONTENT_TYPE).and_then(|value| value.to_str().ok()).map(|value| value.split(';').next().unwrap_or_default().trim().to_owned());

        Ok((response.bytes().await?.to_vec(), content_type))
    }

    /// 清除本机的登录会话：先清内存里的令牌；钥匙串删除失败（如条目的访问控制不允许）时改写为空值，下次启动不会恢复会话
    fn forget(&self) -> Result<(), Error> {
        *self.token.lock().unwrap() = None;

        if let Err(error) = vault::remove(VAULT_SESSION) {
            vault::set(VAULT_SESSION, "").map_err(|_| error)?;
        }

        Ok(())
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}
