//! Agent 对话与消息，数据形状与站点 `internal/agent/serialize.go` 一致

use serde::{Deserialize, Serialize};
use serde_json::Value;

use std::collections::BTreeMap;

use reqwest::multipart::{Form, Part};

use super::MessageContent;
use crate::api::{Client, Error};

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
    /// 对话被回退（含编辑与重试）的次数，消息缓存据此判断对话是否在别处回退过
    #[serde(default)]
    pub rewinds: i64,
    /// 最近一步上下文占压缩上限的百分比
    #[serde(default)]
    pub context: u8,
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

    /// 原始的 `content`
    pub fn raw(&self) -> &Value {
        &self.content
    }

    /// 按 `kind` 解析成带类型的卡片内容，未识别的种类为 `MessageContent::Unknown`
    pub fn card(&self) -> Result<MessageContent, serde_json::Error> {
        MessageContent::parse(&self.kind, &self.content)
    }

    /// 卡片的状态还没结束：问答卡、确认卡与结果组卡为 `open`，计划卡为 `pending` 或 `running`，待办卡还有没完成的项；
    /// 界面据此决定是否把卡片序号放进 `messages` 的 `watched`
    pub fn card_open(&self) -> bool {
        match self.card() {
            Ok(content) => content.is_open(),
            Err(_) => false,
        }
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

/// 消息里引用的对象：资产、镜头、导出、资源库文件、画布节点或模型，只填一项
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Mention {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub export: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// 要发送的用户消息：`files` 为已在资源库里的文件名（重新发出一条消息时沿用它的附件，只在没有本机附件时随 JSON 发送），
/// `skill` 为技能标识，`mode` 为只做某一阶段时的阶段（`script`、`assets`、`storyboard`、`editing`，空或 `agent` 为全流程），
/// `scope` 为 `mentions` 时本轮只改动引用的资产与分镜，`results` 为要求修改的结果组卡，`replace` 大于 0 时为编辑或重试（回退到这条序号的用户消息再发出），
/// `answers` 为随消息提交的问答卡回答（键为题目标识），`defaulted` 为其中按没有改动的预选项作答的题目标识
#[derive(Clone, Debug, Default, Serialize)]
pub struct MessageInput {
    pub text: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<Mention>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub skill: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub scope: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub results: String,
    #[serde(skip_serializing_if = "is_zero")]
    pub replace: i64,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, Vec<String>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub defaulted: Vec<String>,
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}

/// 随消息上传的附件：图片、视频存为资源库上传文件，`.txt`、`.md` 的内容并入文字
#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// 回退的结果：回退后的对话与被删的那条用户消息
#[derive(Debug, Deserialize)]
pub struct Rewound {
    pub session: Session,
    pub message: Message,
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

    /// 读取序号小于 `before` 的最近 `limit` 条消息，用于向上翻页；`has_more` 表示更早还有消息
    pub async fn messages_before(&self, session: &str, before: i64, limit: u32) -> Result<Page, Error> {
        self.get(&format!("/api/agent/sessions/{session}/messages?after=0&limit={limit}&before={before}")).await
    }

    /// 发送一条文字消息
    pub async fn send_message(&self, session: &str, text: &str) -> Result<Message, Error> {
        self.post(&format!("/api/agent/sessions/{session}/messages"), &Text { text }).await
    }

    pub async fn stop_session(&self, session: &str) -> Result<Session, Error> {
        self.post(&format!("/api/agent/sessions/{session}/stop"), &serde_json::json!({})).await
    }

    /// 发送一条用户消息：没有附件时为 JSON，有附件时为 multipart；一分钟内超过 10 条时为 `Error::RateLimited`
    pub async fn post_message(&self, session: &str, input: &MessageInput, attachments: Vec<Attachment>) -> Result<Message, Error> {
        let path = format!("/api/agent/sessions/{session}/messages");

        if attachments.is_empty() {
            return self.post(&path, input).await;
        }

        let mut form = Form::new().text("text", input.text.clone());

        if !input.mentions.is_empty() {
            form = form.text("mentions", serde_json::to_string(&input.mentions)?);
        }
        for (name, value) in [("skill", &input.skill), ("mode", &input.mode), ("scope", &input.scope), ("results", &input.results)] {
            if !value.is_empty() {
                form = form.text(name, value.clone());
            }
        }
        if input.replace > 0 {
            form = form.text("replace", input.replace.to_string());
        }
        if !input.answers.is_empty() {
            form = form.text("answers", serde_json::to_string(&input.answers)?);
        }
        if !input.defaulted.is_empty() {
            form = form.text("defaulted", serde_json::to_string(&input.defaulted)?);
        }
        for attachment in attachments {
            form = form.part("files[]", Part::bytes(attachment.data).file_name(attachment.name).mime_str(&attachment.mime)?);
        }

        self.post_form(&path, form).await
    }

    /// 修改对话的标题
    pub async fn rename_session(&self, session: &str, title: &str) -> Result<Session, Error> {
        self.patch(&format!("/api/agent/sessions/{session}"), &Title { title }).await
    }

    pub async fn delete_session(&self, session: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/sessions/{session}")).await
    }

    /// 回退到序号为 `seq` 的用户消息之前：画布还原为它发出前的状态，这条及之后的消息删除
    pub async fn rewind_session(&self, session: &str, seq: i64) -> Result<Rewound, Error> {
        self.post(&format!("/api/agent/sessions/{session}/rewind"), &serde_json::json!({ "seq": seq })).await
    }
}
