//! 计划卡与它的操作接口：执行、暂不执行、换模型、开关声音、重试与跳过

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::{CardTarget, nullable};
use crate::api::{Client, Error};

/// 计划卡里的一项：`kind` 为 `image` 或 `video`，`status` 为 `pending`、`waiting`、`running`、`succeeded`、`failed`、`skipped`、`cancelled`
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanItem {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub target: CardTarget,
    #[serde(default)]
    pub model: String,
    #[serde(default, rename = "modelName")]
    pub model_name: String,
    /// 模型由系统选择
    #[serde(default)]
    pub auto: bool,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub ratio: String,
    #[serde(default)]
    pub resolution: String,
    #[serde(default)]
    pub duration: Option<f64>,
    /// 视频项实际是否带声音；`muted` 为用户或 Agent 要求无声
    #[serde(default)]
    pub sound: Option<bool>,
    #[serde(default)]
    pub muted: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub refs: Vec<String>,
    /// 视频项的参考音频，为消息里附上的音频文件名
    #[serde(default, deserialize_with = "nullable")]
    pub audios: Vec<String>,
    #[serde(default, rename = "startFrame")]
    pub start_frame: Option<String>,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub selected: bool,
    #[serde(default, rename = "dependsOn", deserialize_with = "nullable")]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub generation: Option<String>,
    #[serde(default)]
    pub media: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub refunded: Option<i64>,
    #[serde(default)]
    pub attempts: i64,
    #[serde(default)]
    pub launches: Option<i64>,
    #[serde(default)]
    pub charged: Option<i64>,
    #[serde(default)]
    pub basis: Option<String>,
    /// 程序因依赖结束而跳过或取消这一项时的依赖项标识
    #[serde(default, rename = "skippedBy")]
    pub skipped_by: Option<String>,
    /// 计价与发起所按的生成方式
    #[serde(default)]
    pub mode: Option<String>,
    /// 在本机执行、积分为 0；`cost` 是按上游官网原价估算的费用（美元）
    #[serde(default)]
    pub local: bool,
    #[serde(default)]
    pub cost: Option<f64>,
}

/// 计划结束后卡片上的统计
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanSummary {
    #[serde(default)]
    pub succeeded: i64,
    #[serde(default)]
    pub failed: i64,
    #[serde(default)]
    pub skipped: i64,
    #[serde(default)]
    pub planned: i64,
    #[serde(default)]
    pub charged: i64,
    #[serde(default)]
    pub refunded: i64,
    #[serde(default)]
    pub balance: i64,
}

/// 计划卡：`status` 为 `pending`、`running`、`done`、`cancelled`、`declined`，`stage` 为 `assets`、`storyboard`、`video`、`redo`；
/// `usable` 是按勾选项逐项模拟扣费得出的可用积分，`limited` 是它小于 `balance` 的原因（`member` 为团队成员本月额度，`credits` 为免费积分等使用限制，没有限制时为空）
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanContent {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub stage: String,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub usable: i64,
    #[serde(default)]
    pub limited: String,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<PlanItem>,
    #[serde(default)]
    pub summary: Option<PlanSummary>,
    /// 用户暂不执行时填写的原因，或 Agent 撤回时的说明
    #[serde(default)]
    pub reason: Option<String>,
    /// Agent 撤回了这个计划
    #[serde(default)]
    pub withdrawn: bool,
}

/// 重试前的核对结果：`credits` 是这次重试要花的积分，`usable` 与 `limited` 口径同计划卡
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanRetryQuote {
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub usable: i64,
    #[serde(default)]
    pub limited: String,
}

/// 重试后的计划卡与这次重试要花的积分
#[derive(Clone, Debug, Deserialize)]
pub struct PlanRetried {
    pub plan: PlanContent,
    #[serde(default)]
    pub total: i64,
}

#[derive(Deserialize)]
struct PlanBody {
    plan: PlanContent,
}

/// 计划操作的失败：重算后与界面上的不一致时为 `Changed`（409，带服务端的新计划卡，界面换上它让用户再看一遍），其余为 `Api`
#[derive(Debug, thiserror::Error)]
pub enum PlanError {
    #[error("{message}")]
    Changed { message: String, plan: Box<PlanContent> },
    #[error(transparent)]
    Api(#[from] Error),
}

impl Client {
    /// 发送计划操作并按 409 带 `plan` 区分 `Changed`
    async fn plan_call<T: serde::de::DeserializeOwned>(&self, path: String, body: serde_json::Value) -> Result<T, PlanError> {
        let reply = self.exec(self.request(reqwest::Method::POST, &path)?.json(&body)).await?;

        if reply.status.as_u16() == 409 {
            #[derive(Deserialize)]
            struct Conflict {
                #[serde(default)]
                error: String,
                plan: Option<PlanContent>,
            }

            if let Ok(Conflict { error, plan: Some(plan) }) = serde_json::from_slice(&reply.body) {
                return Err(PlanError::Changed { message: error, plan: Box::new(plan) });
            }
        }

        Ok(reply.into_json()?)
    }

    /// 确认并执行计划：`selected` 为勾选的项，`expected` 是界面上显示的总积分，服务端重算不一致时为 `PlanError::Changed`
    pub async fn run_plan(&self, plan: &str, selected: &[String], expected: i64) -> Result<PlanContent, PlanError> {
        Ok(self
            .plan_call::<PlanBody>(format!("/api/agent/plans/{plan}/run"), json!({ "selected": selected, "expected": expected }))
            .await?
            .plan)
    }

    /// 暂不执行计划，可附一句原因
    pub async fn decline_plan(&self, plan: &str, reason: &str) -> Result<PlanContent, PlanError> {
        Ok(self.plan_call::<PlanBody>(format!("/api/agent/plans/{plan}/decline"), json!({ "reason": reason })).await?.plan)
    }

    /// 待执行的计划里给一项换用模型，`auto` 为由系统选择；返回按新模型计价的计划卡
    pub async fn change_plan_item_model(&self, plan: &str, item: &str, model: &str) -> Result<PlanContent, PlanError> {
        Ok(self.plan_call::<PlanBody>(format!("/api/agent/plans/{plan}/items/{item}/model"), json!({ "model": model })).await?.plan)
    }

    /// 打开或关闭待执行计划里一个视频项的声音
    pub async fn change_plan_item_sound(&self, plan: &str, item: &str, sound: bool) -> Result<PlanContent, PlanError> {
        Ok(self.plan_call::<PlanBody>(format!("/api/agent/plans/{plan}/items/{item}/sound"), json!({ "sound": sound })).await?.plan)
    }

    /// 重试计划里失败、跳过或取消的一项：`model` 为换用的模型，`expected` 是界面上显示的这次重试的积分，不给时服务端不比对；
    /// 不一致时为 `PlanError::Changed`（换模型时新模型已写入该项）
    pub async fn retry_plan_item(
        &self,
        plan: &str,
        item: &str,
        model: Option<&str>,
        expected: Option<i64>,
    ) -> Result<PlanRetried, PlanError> {
        let mut body = json!({});
        if let Some(model) = model {
            body["model"] = json!(model);
        }
        if let Some(expected) = expected {
            body["expected"] = json!(expected);
        }

        self.plan_call(format!("/api/agent/plans/{plan}/items/{item}/retry"), body).await
    }

    /// 重试前按现状（含换用的模型）核对这次要花的积分与能否扣得下，不做改动
    pub async fn check_plan_retry(&self, plan: &str, item: &str, model: Option<&str>) -> Result<PlanRetryQuote, PlanError> {
        let mut body = json!({ "check": true });
        if let Some(model) = model {
            body["model"] = json!(model);
        }

        self.plan_call(format!("/api/agent/plans/{plan}/items/{item}/retry"), body).await
    }

    /// 跳过计划里尚未发起或失败的项
    pub async fn skip_plan_item(&self, plan: &str, item: &str) -> Result<PlanContent, PlanError> {
        Ok(self.plan_call::<PlanBody>(format!("/api/agent/plans/{plan}/items/{item}/skip"), json!({})).await?.plan)
    }
}
