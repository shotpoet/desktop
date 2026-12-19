//! 平台 Agent 接口：项目、对话与消息，数据形状与站点 `internal/agent/serialize.go` 一致

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::{Client, Error};

/// Agent 项目，只取列表与侧栏用到的字段
#[derive(Clone, Debug, Deserialize)]
pub struct Project {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub assets: i64,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

/// 对话状态：`idle` 空闲、`running` 运行中、`waiting` 等待用户
#[derive(Clone, Debug, Deserialize)]
pub struct Session {
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub step: String,
    #[serde(default)]
    pub pending: bool,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

impl Session {
    /// 对话是否在工作，界面据此加快刷新
    pub fn busy(&self) -> bool {
        self.pending || self.status == "running"
    }
}

/// 消息：`kind` 决定 `content` 的形状，未识别的种类按 `Value` 保留
#[derive(Clone, Debug, Deserialize)]
pub struct Message {
    pub seq: i64,
    pub role: String,
    pub kind: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default)]
    pub content: Value,
}

impl Message {
    /// 文本类内容（`text`、`thought`、`operation`、`event`）的正文
    pub fn text(&self) -> Option<&str> {
        self.content.get("text").and_then(Value::as_str)
    }
}

/// 一次读取消息的结果
#[derive(Debug, Deserialize)]
pub struct Page {
    pub session: Session,
    #[serde(default)]
    pub messages: Vec<Message>,
    #[serde(default, rename = "hasMore")]
    pub has_more: bool,
}

#[derive(Deserialize)]
struct Workspace {
    #[serde(default)]
    sessions: Vec<Session>,
}

#[derive(Serialize)]
struct Text<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct Title<'a> {
    title: &'a str,
}

impl Client {
    pub async fn projects(&self) -> Result<Vec<Project>, Error> {
        self.get("/api/agent/projects").await
    }

    /// 新建项目，名称为空时由站点取默认名称
    pub async fn create_project(&self, name: &str) -> Result<Project, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            name: &'a str,
        }

        self.post("/api/agent/projects", &Body { name }).await
    }

    /// 项目的对话列表，取自工作台
    pub async fn sessions(&self, project: &str) -> Result<Vec<Session>, Error> {
        let workspace: Workspace = self.get(&format!("/api/agent/projects/{project}")).await?;

        Ok(workspace.sessions)
    }

    pub async fn create_session(&self, project: &str, title: &str) -> Result<Session, Error> {
        self.post(&format!("/api/agent/projects/{project}/sessions"), &Title { title }).await
    }

    /// 读取消息：`after` 为 0 且 `limit` 大于 0 时取最近一页，`after` 大于 0 时读取其后的新消息；
    /// `watched` 是界面持有的、状态还可能变化的卡片序号，变化后的卡片随结果带回，界面按序号替换
    pub async fn messages(&self, session: &str, after: i64, limit: u32, watched: &[i64]) -> Result<Page, Error> {
        let mut path = format!("/api/agent/sessions/{session}/messages?after={after}&limit={limit}");
        if !watched.is_empty() {
            let cards: Vec<String> = watched.iter().take(100).map(i64::to_string).collect();
            path.push_str(&format!("&cards={}", cards.join(",")));
        }

        self.get(&path).await
    }

    /// 发送一条文字消息
    pub async fn send_message(&self, session: &str, text: &str) -> Result<Message, Error> {
        self.post(&format!("/api/agent/sessions/{session}/messages"), &Text { text }).await
    }

    pub async fn stop_session(&self, session: &str) -> Result<Session, Error> {
        self.post(&format!("/api/agent/sessions/{session}/stop"), &serde_json::json!({})).await
    }
}
