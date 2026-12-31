//! 访客画布只使用对应分享令牌的接口和文件，登录后与主窗口共用会话状态

use reqwest::{Method, RequestBuilder, header};
use url::Url;

use super::{Client, Error};

impl Client {
    pub fn canvas_guest(&self, token: &str) -> Option<Self> {
        if token.is_empty() || !token.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')) {
            return None;
        }
        Some(Self {
            http: self.http.clone(),
            site: self.site.clone(),
            token: self.token.clone(),
            shared: Some(format!("/api/canvas/shared/{token}/")),
            scope: self.scope.clone(),
            com: self.com.clone(),
            persist: self.persist,
        })
    }

    pub fn is_canvas_guest(&self) -> bool {
        self.shared.is_some()
    }

    pub(in crate::api) fn shared_file(&self, path: &str) -> Option<Url> {
        let prefix = self.shared.as_ref()?;
        let url = self.site_url(path)?;
        (!url.path().strip_prefix(prefix)?.strip_prefix("files/")?.is_empty()).then_some(url)
    }

    pub(in crate::api) fn shared_request(&self, method: Method, path: &str) -> Result<RequestBuilder, Error> {
        let denied = || Error::Status { status: 403, message: String::new() };
        let prefix = self.shared.as_ref().ok_or_else(denied)?;
        if method == Method::HEAD {
            let url = self.shared_file(path).ok_or_else(denied)?;
            return Ok(self.http.head(url));
        }
        if method == Method::GET {
            if let Some(url) = self.shared_file(path) {
                return Ok(self.http.get(url));
            }
            if path == "/api/models" {
                return Ok(self.http.get(self.url(path)));
            }
            if matches!(path, "/api/audio-models" | "/api/video-edit-models") {
                let cookie = self.cookie().ok_or(Error::Unauthorized)?;
                return Ok(self.http.get(self.url(path)).header(header::COOKIE, cookie));
            }
        }
        let route = path.strip_prefix("/api/canvas/").ok_or_else(denied)?;
        let allowed = route == "board" || matches!(route.split('/').next(), Some("boards" | "nodes" | "comments" | "groups" | "frames"));
        let url = self.site.join(&format!("{prefix}{route}")).map_err(|_| denied())?;
        if !allowed || !url.path().starts_with(prefix) {
            return Err(denied());
        }
        let request = self.http.request(method.clone(), url);
        match self.cookie() {
            Some(cookie) => Ok(request.header(header::COOKIE, cookie)),
            None if method == Method::GET => Ok(request),
            None => Err(denied()),
        }
    }
}
