//! MCP 接入：个人访问令牌、经 OAuth 授权的应用与授权额度，字段与站点 `internal/server/mcp.go` 一致

use serde::{Deserialize, Serialize};

use super::{Client, Error};

/// 个人访问令牌或应用授权：`last_used_at` 为空表示还没有用过；`call_limit` 与 `daily_limit` 是单次与 24 小时积分上限，为空时不限；
/// `used` 是最近 24 小时已扣除的积分
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Grant {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub canvas: bool,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default, rename = "lastUsedAt")]
    pub last_used_at: Option<String>,
    #[serde(default, rename = "callLimit")]
    pub call_limit: Option<i64>,
    #[serde(default, rename = "dailyLimit")]
    pub daily_limit: Option<i64>,
    #[serde(default)]
    pub used: i64,
}

/// 经 OAuth 授权的应用：`host` 是以 HTTPS 地址登记的应用的域名，动态注册的应用为空
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct AuthorizedApp {
    #[serde(flatten)]
    pub grant: Grant,
    #[serde(default)]
    pub host: String,
}

/// 新建的令牌：`token` 是令牌原文，只在创建时返回这一次
#[derive(Clone, Debug, Deserialize)]
pub struct CreatedToken {
    #[serde(flatten)]
    pub grant: Grant,
    pub token: String,
}

/// 授权额度，`None` 为不限
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Limits {
    #[serde(rename = "callLimit")]
    pub call_limit: Option<i64>,
    #[serde(rename = "dailyLimit")]
    pub daily_limit: Option<i64>,
}

impl Client {
    /// 个人访问令牌列表
    pub async fn mcp_tokens(&self) -> Result<Vec<Grant>, Error> {
        self.get("/api/mcp/tokens").await
    }

    /// 创建个人访问令牌，仅在用户勾选画布权限时发送 `canvas`
    pub async fn create_mcp_token(&self, name: &str, canvas: bool) -> Result<CreatedToken, Error> {
        let body = if canvas { serde_json::json!({ "name": name, "canvas": true }) } else { serde_json::json!({ "name": name }) };

        self.post("/api/mcp/tokens", &body).await
    }

    /// 撤销个人访问令牌，令牌已不存在（404）视为成功
    pub async fn revoke_mcp_token(&self, key: &str) -> Result<(), Error> {
        self.revoke(&format!("/api/mcp/tokens/{key}")).await
    }

    /// 经 OAuth 授权的应用列表
    pub async fn mcp_apps(&self) -> Result<Vec<AuthorizedApp>, Error> {
        self.get("/api/mcp/apps").await
    }

    /// 撤销应用授权，应用随即不能访问；已不存在（404）视为成功
    pub async fn revoke_mcp_app(&self, key: &str) -> Result<(), Error> {
        self.revoke(&format!("/api/mcp/apps/{key}")).await
    }

    /// 设置令牌或应用授权的单次与 24 小时积分上限，返回设置后的上限
    pub async fn set_mcp_limits(&self, key: &str, limits: Limits) -> Result<Limits, Error> {
        self.put(&format!("/api/mcp/grants/{key}/limits"), &limits).await
    }

    async fn revoke(&self, path: &str) -> Result<(), Error> {
        match self.call::<()>(reqwest::Method::DELETE, path).await {
            Err(Error::Status { status: 404, .. }) => Ok(()),
            other => other,
        }
    }
}

/// MCP 服务地址：站点根地址加 `/mcp`
pub fn server_url(client: &Client) -> String {
    format!("{}/mcp", client.site().as_str().trim_end_matches('/'))
}

/// 使用手册地址
pub fn guide_url(client: &Client) -> String {
    format!("{}/mcp-guide.html", client.site().as_str().trim_end_matches('/'))
}

/// 发给 AI Agent 的接入说明，未指定令牌时优先引导用户通过 OAuth 授权
pub fn setup_prompt(client: &Client, token: Option<&str>) -> String {
    let origin = client.site().as_str().trim_end_matches('/');
    let authentication = match token {
        Some(token) => format!("send the HTTP header \"Authorization: Bearer {token}\" with every request"),
        None => "sign in with ShotPoet (OAuth) if this client supports it, otherwise send the HTTP header \"Authorization: Bearer <ACCESS_TOKEN>\" with every request".to_owned(),
    };
    let step = if token.is_some() {
        "Use the access token above. Keep it out of files that are shared or committed to version control."
    } else {
        "If the client signs in with OAuth, tell me when to sign in and click Allow. If you need an access token, ask me for it; I can create one in ShotPoet under Manage Account → MCP. Keep it out of files that are shared or committed to version control."
    };

    [
        "Connect the ShotPoet MCP server to this AI client so you can generate images and videos with my ShotPoet account.".to_owned(),
        String::new(),
        format!("Server URL: {origin}/mcp"),
        "Transport: Streamable HTTP".to_owned(),
        format!("Authentication: {authentication}"),
        format!("Setup guide for each client: {origin}/mcp-guide.html"),
        String::new(),
        "Steps:".to_owned(),
        "1. Read the setup guide and follow the section for the client you are running in. If you can't change your own MCP configuration, tell me exactly what to add and where.".to_owned(),
        format!("2. {step}"),
        "3. Reload or restart the client if it needs it, then call the get_balance tool and tell me my credit balance to confirm the connection.".to_owned(),
    ]
    .join("\n")
}

impl CreatedToken {
    /// 根据站点实际授予的权限生成接入说明
    pub fn setup_prompt(&self, client: &Client) -> String {
        let mut prompt = setup_prompt(client, Some(&self.token));
        if self.grant.canvas {
            prompt.push_str(
                "\n4. This token includes access to personal canvases. Check the MCP tool list for list_canvases, list_nodes and upsert_drafts. Report which tools are available without opening or editing a project during setup.\n\nFor canvas requests, use the MCP tools directly. Read the current revision with list_nodes before editing. Team workspaces are outside this grant.",
            );
        }
        prompt
    }
}
