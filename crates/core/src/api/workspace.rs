//! 当前工作区的生命周期。切换工作区时移交会话，旧客户端不再读写工作区

use std::{sync::OnceLock, time::Duration};

use reqwest::{Method, Request, RequestBuilder, Response, StatusCode, header};
use tokio::sync::watch;

use super::{Account, Client, Error, account::Workspace};

#[derive(Clone)]
pub(super) struct Scope {
    team: OnceLock<Option<String>>,
    gone: watch::Sender<bool>,
}

impl Default for Scope {
    fn default() -> Self {
        Self { team: OnceLock::new(), gone: watch::Sender::new(false) }
    }
}

impl Scope {
    fn suspended(&self) -> bool {
        *self.gone.borrow()
    }
}

/// 直接按会话归属创建数据的接口，没有项目或节点标识可校验工作区
fn creates(request: &Request) -> bool {
    request.method() == Method::POST
        && matches!(
            request.url().path(),
            "/api/canvas/projects"
                | "/api/agent/projects"
                | "/api/canvas/templates"
                | "/api/characters"
                | "/api/uploads"
                | "/api/uploads/extractions"
                | "/api/uploads/parts"
                | "/api/uploads/conversions"
                | "/api/generations"
                | "/api/refinements"
                | "/api/subtitle-erasures"
                | "/api/collections"
                | "/api/presets"
                | "/api/gift-cards/redeem"
                | "/api/credit-orders"
        )
}

impl Client {
    /// 主工作区建立时绑定预期的团队或个人空间，订阅会话级工作区失效通知
    pub fn watch_workspace(&self, team: Option<&str>) -> watch::Receiver<bool> {
        let _ = self.scope.team.set(team.map(str::to_owned));
        self.workspace_events()
    }

    /// 播放和导出任务仅订阅失效通知
    pub fn workspace_events(&self) -> watch::Receiver<bool> {
        self.scope.gone.subscribe()
    }

    /// 访客画布和它的文件由分享链接授权，登录会话与工作区目录仍受主窗口管理
    pub fn workspace_gone(&self) -> bool {
        !self.is_canvas_guest() && self.scope.suspended()
    }

    pub fn suspend_workspace(&self) {
        self.scope.gone.send_if_modified(|gone| !std::mem::replace(gone, true));
    }

    /// 播放器等独立下载的请求也可能首先收到工作区失效通知，写入前按站点当前工作区核对
    pub async fn check_workspace(&self) -> Result<Option<Workspace>, Error> {
        let Some(team) = self.scope.team.get() else { return Ok(None) };
        let path = if team.is_some() { "/api/workspace" } else { "/api/session" };
        let request = self.request(Method::GET, path)?.timeout(Duration::from_secs(12)).build()?;
        let response = self.dispatch(&self.http, request).await?.error_for_status()?;
        let workspace =
            if team.is_some() { response.json::<Option<Workspace>>().await? } else { response.json::<Account>().await?.workspace };
        if workspace.as_ref().map(|w| &w.key) != team.as_ref() {
            self.suspend_workspace();
            return Err(Error::WorkspaceGone);
        }
        Ok(workspace)
    }

    /// 发送站内请求，保留响应流供事件订阅与文件下载使用
    pub async fn send(&self, request: RequestBuilder) -> Result<Response, Error> {
        let (http, request) = request.build_split();
        let request = request?;
        if !self.is_canvas_guest() && creates(&request) {
            self.check_workspace().await?;
        }
        self.dispatch(&http, request).await
    }

    async fn dispatch(&self, http: &reqwest::Client, request: Request) -> Result<Response, Error> {
        let cookie = request.headers().get(header::COOKIE).cloned();
        let scoped = cookie.is_some() && self.shared.as_ref().is_none_or(|prefix| !request.url().path().starts_with(prefix));
        if scoped && self.scope.suspended() {
            return Err(Error::WorkspaceGone);
        }
        if cookie.is_some() && !self.has_session() {
            return Err(Error::Unauthorized);
        }
        let response = http.execute(request).await?;
        if scoped && self.scope.suspended() {
            return Err(Error::WorkspaceGone);
        }
        let gone =
            scoped && response.status() == StatusCode::CONFLICT && response.headers().get("X-Workspace").is_some_and(|v| v == "gone");
        if (gone || response.status() == StatusCode::UNAUTHORIZED)
            && let Some(cookie) = cookie
            && self.cookie().is_some_and(|current| current.as_bytes() == cookie.as_bytes())
        {
            if gone {
                self.suspend_workspace();
                return Err(Error::WorkspaceGone);
            }
            self.forget()?;
            return Err(Error::Unauthorized);
        }
        Ok(response)
    }
}
