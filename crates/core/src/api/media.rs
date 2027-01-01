//! 素材用站内路径标识。对象存储签名地址只用于本次读取，站点会话只发给本站

use std::time::Duration;

use reqwest::{Method, Response, header};
use url::{Position, Url};

use super::{Client, Error};

pub(super) fn denied() -> Error {
    Error::Status { status: 403, message: String::new() }
}

fn has_credentials(url: &Url) -> bool {
    !url.username().is_empty() || url.password().is_some()
}

impl Client {
    pub(super) fn site_url(&self, path: &str) -> Option<Url> {
        if path.trim() != path || path.contains('\\') || path.chars().any(char::is_control) || path.starts_with("//") {
            return None;
        }
        let mut url = if path.starts_with('/') { self.site.join(path).ok()? } else { Url::parse(path).ok()? };
        if !matches!(url.scheme(), "https" | "http") || url.origin() != self.site.origin() || has_credentials(&url) {
            return None;
        }
        url.set_fragment(None);
        Some(url)
    }

    fn media_url(&self, path: &str) -> Option<Url> {
        if self.is_canvas_guest() {
            return self.shared_file(path);
        }
        let mut url = self.site_url(path)?;
        if url.path().strip_prefix("/api/files/")?.is_empty() {
            return None;
        }
        if matches!(url.host_str(), Some("shotpoet.com" | "www.shotpoet.com")) && !url.query_pairs().any(|(key, _)| key == "aigc") {
            url.query_pairs_mut().append_pair("aigc", "1");
        }
        Some(url)
    }

    /// 当前工作区或画布分享中的文件路径。保留请求参数，移除片段
    pub fn media_path(&self, source: &str) -> Option<String> {
        let url = self.media_url(source)?;
        Some(url[Position::BeforePath..].to_owned())
    }

    /// 供播放器读取的文件地址和请求头，访客使用当前画布的分享地址
    pub fn file_source(&self, path: &str) -> (String, Vec<(String, String)>) {
        let Some(url) = self.media_url(path).filter(|_| !self.workspace_gone()) else { return Default::default() };
        let mut headers = Vec::new();
        if !self.is_canvas_guest()
            && let Some(cookie) = self.cookie()
        {
            headers.push(("Cookie".to_owned(), cookie));
        }
        (url.into(), headers)
    }

    /// 读取音色的试听音频，站点首次收到请求时合成
    pub async fn voice_sample(&self, model: &str, voice: &str, language: &str) -> Result<Vec<u8>, Error> {
        let mut url = self.site.join("/api/audio-models/").map_err(|_| denied())?;
        url.path_segments_mut().map_err(|_| denied())?.pop_if_empty().extend([model, "voices", voice, "sample"]);
        url.query_pairs_mut().append_pair("language", language);
        let path = &url[Position::BeforePath..];
        let reply = self.exec(self.request(Method::GET, path)?.timeout(Duration::from_secs(100))).await?;
        if reply.is_success() { Ok(reply.body) } else { Err(reply.failure()) }
    }

    /// 读取原件或预览，站内鉴权通过后至多跟随一次无凭据的 HTTPS 跳转
    pub async fn media_response(&self, path: &str) -> Result<Response, Error> {
        let path = self
            .media_path(path)
            .or_else(|| {
                let url = self.site_url(path)?;
                (!self.is_canvas_guest() && url.path().starts_with("/api/discovery/")).then(|| url[Position::BeforePath..].to_owned())
            })
            .ok_or_else(denied)?;
        let timeout = Duration::from_secs(300);
        let response = self.send(self.request(Method::GET, &path)?.timeout(timeout)).await?;
        if !response.status().is_redirection() {
            return Ok(response);
        }
        let location = response.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()).ok_or_else(denied)?;
        let target = Url::parse(location).map_err(|_| denied())?;
        if target.scheme() != "https" || has_credentials(&target) {
            return Err(denied());
        }
        let response = self.http.get(target).timeout(timeout).send().await.map_err(reqwest::Error::without_url)?;
        if self.workspace_gone() {
            return Err(Error::WorkspaceGone);
        }
        if response.status().is_redirection() {
            return Err(denied());
        }
        Ok(response)
    }
}
