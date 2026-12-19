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
        let token = vault::get(VAULT_SESSION).ok().flatten();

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

    fn forget(&self) -> Result<(), Error> {
        vault::remove(VAULT_SESSION)?;
        *self.token.lock().unwrap() = None;

        Ok(())
    }
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}
