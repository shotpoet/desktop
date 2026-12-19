//! 偏好记忆、技能、风格、模型耗时与项目积分明细

use std::collections::BTreeMap;

use serde::Deserialize;

use crate::api::{Client, Error};

/// 偏好记忆记下时所在的项目，项目已删除时没有
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PreferenceProject {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Preference {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub project: Option<PreferenceProject>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 可选用的技能，名称与说明按原文显示
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AgentSkill {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
}

/// 可选用的风格：`category` 为 `live_action`、`anime`、`3d`，`cover` 为封面的读取地址，没有封面时为空
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AgentStyle {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub cover: String,
}

/// 一类生成的次数与积分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CreditCount {
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub credits: i64,
}

/// 用自带渠道在本机完成的生成：次数与按上游官网原价估算的费用（美元），`partial` 表示有生成缺少报价
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CreditLocal {
    #[serde(default)]
    pub count: i64,
    #[serde(default)]
    pub cost: f64,
    #[serde(default)]
    pub partial: bool,
}

/// 项目的积分汇总：账户余额、本项目生成的实扣（扣除减退还），以及各类生成的次数与积分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CreditSummary {
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub spent: i64,
    #[serde(default, rename = "assetImages")]
    pub asset_images: CreditCount,
    #[serde(default)]
    pub storyboards: CreditCount,
    #[serde(default)]
    pub videos: CreditCount,
    #[serde(default)]
    pub regenerations: CreditCount,
    #[serde(default)]
    pub local: CreditLocal,
}

impl Client {
    /// 各模型近期从发起到完成的平均耗时（毫秒），没有记录的模型为 0
    pub async fn model_durations(&self, models: &[&str]) -> Result<BTreeMap<String, i64>, Error> {
        let query = {
            let mut serializer = url::form_urlencoded::Serializer::new(String::new());
            for model in models {
                serializer.append_pair("model", model);
            }

            serializer.finish()
        };
        let path = if query.is_empty() { "/api/agent/durations".to_owned() } else { format!("/api/agent/durations?{query}") };

        Ok(self.get::<Option<BTreeMap<String, i64>>>(&path).await?.unwrap_or_default())
    }

    /// 账户的偏好记忆，新的在前
    pub async fn preferences(&self) -> Result<Vec<Preference>, Error> {
        Ok(self.get::<Option<Vec<Preference>>>("/api/agent/preferences").await?.unwrap_or_default())
    }

    pub async fn delete_preference(&self, key: &str) -> Result<(), Error> {
        self.call(reqwest::Method::DELETE, &format!("/api/agent/preferences/{key}")).await
    }

    /// 可选用的技能：只含启用的，按管理端的排序
    pub async fn skills(&self) -> Result<Vec<AgentSkill>, Error> {
        Ok(self.get::<Option<Vec<AgentSkill>>>("/api/agent/skills").await?.unwrap_or_default())
    }

    /// 可选用的风格：只含启用的，按管理端的排序
    pub async fn styles(&self) -> Result<Vec<AgentStyle>, Error> {
        Ok(self.get::<Option<Vec<AgentStyle>>>("/api/agent/styles").await?.unwrap_or_default())
    }

    /// 项目的积分汇总
    pub async fn project_credits(&self, project: &str) -> Result<CreditSummary, Error> {
        self.get(&format!("/api/agent/projects/{project}/credits")).await
    }
}
