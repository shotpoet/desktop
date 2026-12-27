//! 消息里各种卡片的带类型内容，以及问答卡、确认卡、结果组卡与连续生成卡的接口

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use super::{Mention, PlanContent, nullable};
use crate::api::{Client, Error};

/// 一题的回答可能是字符串数组或单个字符串
fn strings_or_one<'de, D: Deserializer<'de>>(deserializer: D) -> Result<BTreeMap<String, Vec<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum One {
        Many(Vec<String>),
        One(String),
    }

    let map = Option::<BTreeMap<String, One>>::deserialize(deserializer)?.unwrap_or_default();

    Ok(map
        .into_iter()
        .map(|(key, value)| {
            let value = match value {
                One::Many(items) => items,
                One::One(item) => vec![item],
            };
            (key, value)
        })
        .collect())
}

/// 消息选用的技能：标识与当时的名称
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SkillRef {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
}

/// 文本类内容（`text`、`thought`、`event`）：`edit` 为画布上的编辑事件，不唤醒 Agent；用户消息的 `checkpoint` 为发出前画布快照的标识，
/// 有它的消息可以回退或编辑后重发
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TextContent {
    #[serde(default)]
    pub text: String,
    #[serde(default, deserialize_with = "nullable")]
    pub mentions: Vec<Mention>,
    #[serde(default, deserialize_with = "nullable")]
    pub files: Vec<String>,
    #[serde(default)]
    pub skill: Option<SkillRef>,
    #[serde(default)]
    pub results: Option<String>,
    #[serde(default)]
    pub edit: bool,
    #[serde(default)]
    pub checkpoint: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub scope: Option<String>,
}

/// 操作记录涉及的对象：`kind` 为 `script`、`asset`、`shot`、`plan`
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OperationTarget {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub key: String,
}

/// 操作记录：`targets` 为涉及的全部对象（`target` 为其中第一个），`delta` 为剧本改写前后的字数差
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct OperationContent {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub target: Option<OperationTarget>,
    #[serde(default, deserialize_with = "nullable")]
    pub targets: Vec<OperationTarget>,
    #[serde(default)]
    pub delta: Option<i64>,
}

/// 选项上记着的偏好：它来自哪个项目
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QuestionPreferred {
    #[serde(default)]
    pub project: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QuestionOption {
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub preferred: Option<QuestionPreferred>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QuestionItem {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub question: String,
    #[serde(default, deserialize_with = "nullable")]
    pub options: Vec<QuestionOption>,
}

/// 问答卡：`status` 为 `open`、`answered`、`skipped`，`stage` 为问题所属的阶段（`script`、`assets`、`storyboard`、`video`，早期的卡没有），
/// `note` 为 Agent 提问时的说明
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QuestionContent {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub stage: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub questions: Vec<QuestionItem>,
    #[serde(default, deserialize_with = "strings_or_one")]
    pub answers: BTreeMap<String, Vec<String>>,
}

/// 确认卡：`status` 为 `open`、`confirmed`、`declined`、`superseded`（Agent 再次请求确认时被新卡接替），连续生成卡另有 `running`；
/// `target` 为 `script`、`outline` 或 `run`，连续生成卡（`run`）带 `nodes`、`versions`，开始后带 `run`（队列标识）与 `started`（发起的节点数）
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ConfirmationContent {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub target: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub nodes: Vec<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub versions: Vec<String>,
    #[serde(default)]
    pub run: Option<String>,
    #[serde(default)]
    pub started: Option<i64>,
}

/// 结果组卡里一项的目标：资产或镜头
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CardTarget {
    #[serde(default)]
    pub asset: Option<String>,
    #[serde(default)]
    pub shot: Option<String>,
}

/// 评审：`verdict` 为 `pass` 或 `fail`
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResultReview {
    #[serde(default)]
    pub verdict: String,
    #[serde(default)]
    pub reason: String,
}

/// 结果组卡里的一项：`status` 为 `succeeded`、`failed`、`skipped`、`superseded`，`kind` 为计划项的类型（`image` 或 `video`）
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResultCardItem {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub target: CardTarget,
    #[serde(default)]
    pub media: String,
    #[serde(default)]
    pub adopted: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub refunded: Option<i64>,
    #[serde(default)]
    pub review: Option<ResultReview>,
}

/// 结果组卡：`status` 为 `open`、`confirmed`、`superseded`、`changes`（用户随消息要求修改），`plan` 为所属计划卡的标识
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ResultsContent {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub plan: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<ResultCardItem>,
}

/// 待办项：`status` 为 `pending`、`in_progress`、`completed`
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TodoItem {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub status: String,
}

/// 待办卡：Agent 本轮工作的步骤，随进度在原卡上改写
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TodoContent {
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<TodoItem>,
}

/// 消息内容，按消息的 `kind` 区分
#[derive(Clone, Debug)]
pub enum MessageContent {
    Text(TextContent),
    Thought(TextContent),
    Operation(OperationContent),
    Event(TextContent),
    Question(QuestionContent),
    Confirmation(ConfirmationContent),
    Plan(Box<PlanContent>),
    Results(ResultsContent),
    Todo(TodoContent),
    /// 未识别的种类，保留原始内容
    Unknown(Value),
}

impl MessageContent {
    /// 按 `kind` 解析 `content`
    pub fn parse(kind: &str, content: &Value) -> Result<Self, serde_json::Error> {
        let content = content.clone();

        Ok(match kind {
            "text" => Self::Text(serde_json::from_value(content)?),
            "thought" => Self::Thought(serde_json::from_value(content)?),
            "operation" => Self::Operation(serde_json::from_value(content)?),
            "event" => Self::Event(serde_json::from_value(content)?),
            "question" => Self::Question(serde_json::from_value(content)?),
            "confirmation" => Self::Confirmation(serde_json::from_value(content)?),
            "plan" => Self::Plan(Box::new(serde_json::from_value(content)?)),
            "results" => Self::Results(serde_json::from_value(content)?),
            "todo" => Self::Todo(serde_json::from_value(content)?),
            _ => Self::Unknown(content),
        })
    }

    /// 卡片的状态还没结束：问答卡、确认卡与结果组卡为 `open`，计划卡为 `pending` 或 `running`，待办卡还有没完成的项
    pub fn is_open(&self) -> bool {
        match self {
            Self::Question(card) => card.status == "open",
            Self::Confirmation(card) => card.status == "open",
            Self::Results(card) => card.status == "open",
            Self::Plan(card) => card.status == "pending" || card.status == "running",
            Self::Todo(card) => card.items.iter().any(|item| item.status != "completed"),
            _ => false,
        }
    }
}

/// 连续生成卡开始时的一个节点与它确认的单价上限
#[derive(Clone, Debug, Serialize)]
pub struct RunMemberInput {
    pub node: String,
    #[serde(rename = "maxUnitCredits", skip_serializing_if = "Option::is_none")]
    pub max_unit_credits: Option<i64>,
}

/// 队列的一个成员：`status` 为 `waiting`、`launching`、`launched`、`skipped`、`failed`，`reason` 为原因代码
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CardRunMember {
    #[serde(default)]
    pub node: String,
    #[serde(default, rename = "maxUnitCredits")]
    pub max_unit_credits: Option<i64>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub generation: Option<String>,
}

/// 画布上的连续生成队列
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CardRun {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub members: Vec<CardRunMember>,
    #[serde(default, rename = "createdAt")]
    pub created_at: i64,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: i64,
}

/// 开始连续生成的结果：队列与改写后的连续生成卡
#[derive(Clone, Debug, Deserialize)]
pub struct RunStarted {
    pub run: CardRun,
    pub card: ConfirmationContent,
}

impl Client {
    /// 回答问答卡，`answers` 以题目的标识为键，`defaulted` 为其中按没有改动的预选项作答的题目标识
    pub async fn answer_question(
        &self,
        card: &str,
        answers: &BTreeMap<String, Vec<String>>,
        defaulted: &[String],
    ) -> Result<QuestionContent, Error> {
        let mut body = serde_json::json!({ "answers": answers });
        if !defaulted.is_empty() {
            body["defaulted"] = serde_json::json!(defaulted);
        }

        self.post(&format!("/api/agent/questions/{card}/answer"), &body).await
    }

    /// 回应确认卡：确认，或请求修改并附一句原因
    pub async fn respond_confirmation(&self, card: &str, confirm: bool, reason: &str) -> Result<ConfirmationContent, Error> {
        self.post(&format!("/api/agent/confirmations/{card}"), &serde_json::json!({ "confirm": confirm, "reason": reason })).await
    }

    /// 确认结果组卡里采用的媒体，同一目标同类型只能一项
    pub async fn confirm_results(&self, card: &str, adopted: &[String]) -> Result<ResultsContent, Error> {
        self.post(&format!("/api/agent/results/{card}/confirm"), &serde_json::json!({ "adopted": adopted })).await
    }

    /// 按连续生成卡开始连续生成，画布上已有进行中的队列时为 409（`Error::Status`）
    pub async fn start_run(&self, card: &str, members: &[RunMemberInput]) -> Result<RunStarted, Error> {
        self.post(&format!("/api/agent/runs/{card}/start"), &serde_json::json!({ "members": members })).await
    }

    /// 暂不生成连续生成卡上的节点，可附一句原因；返回卡片的当前内容
    pub async fn decline_run(&self, card: &str, reason: &str) -> Result<ConfirmationContent, Error> {
        self.post(&format!("/api/agent/runs/{card}/decline"), &serde_json::json!({ "reason": reason })).await
    }
}
