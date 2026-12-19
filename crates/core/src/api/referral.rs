//! 邀请：邀请码、被邀请的账户与奖励，数据形状与站点 `internal/server/account.go`、`campaign.go` 一致

use reqwest::Method;
use serde::{Deserialize, Serialize};

use super::{Client, Error, with_query};
use crate::agent::nullable;

/// 一个被邀请的账户：邮箱已打码；`status` 是奖励的状态（没有奖励记录时为空），`due_at` 是奖励的预计发放时间，`reward` 是已发放的积分
#[derive(Clone, Debug, Deserialize)]
pub struct Invitee {
    #[serde(default)]
    pub status: String,
    #[serde(default, rename = "dueAt")]
    pub due_at: Option<String>,
    #[serde(default)]
    pub email: String,
    #[serde(default, rename = "joinedAt")]
    pub joined_at: String,
    #[serde(default)]
    pub reward: i64,
    #[serde(default, rename = "rewardedAt")]
    pub rewarded_at: Option<String>,
}

/// 邀请页：`enabled` 为假时邀请奖励未开放；`minimum_payment`、`delay_days`、`valid_days` 与 `monthly_limit` 是站点的奖励规则，
/// `reward` 是每位被邀请人的奖励积分，`total` 是被邀请人的总数
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Referral {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, rename = "minimumPayment")]
    pub minimum_payment: i64,
    #[serde(default, rename = "delayDays")]
    pub delay_days: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default, rename = "giftEligible")]
    pub gift_eligible: bool,
    #[serde(default, rename = "monthlyLimit")]
    pub monthly_limit: i64,
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub reward: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<Invitee>,
    #[serde(default)]
    pub total: i64,
}

/// 活动中的一个被邀请人
#[derive(Clone, Debug, Deserialize)]
pub struct CampaignInvitee {
    #[serde(default)]
    pub email: String,
    #[serde(default, rename = "joinedAt")]
    pub joined_at: String,
    #[serde(default, rename = "firstLoginAt")]
    pub first_login_at: Option<String>,
    #[serde(default, rename = "loggedIn")]
    pub logged_in: bool,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub credits: i64,
}

/// 邀请活动的进度：`credited` 是已到账的人数，`earned` 是已得积分，`limit` 与 `left` 是邀请人名额与剩余名额
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CampaignInvites {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub credited: i64,
    #[serde(default)]
    pub earned: i64,
    #[serde(default)]
    pub limit: i64,
    #[serde(default)]
    pub left: i64,
    #[serde(default)]
    pub total: i64,
    #[serde(default)]
    pub page: i64,
    #[serde(default, rename = "pageSize")]
    pub page_size: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<CampaignInvitee>,
}

#[derive(Serialize)]
struct Code<'a> {
    code: &'a str,
}

#[derive(Deserialize)]
struct Saved {
    code: String,
}

impl Client {
    /// 邀请页，被邀请人按页读取，`page` 从 1 开始
    pub async fn referral(&self, page: u32) -> Result<Referral, Error> {
        self.get(&with_query("/api/referral", &[("page", Some(page.max(1).to_string()))])).await
    }

    /// 保存自定义邀请码，返回保存后的邀请码；邀请码不合格或已被占用时站点以非 2xx 拒绝，原因在 `Error::Status` 的 `message` 里
    pub async fn set_invite_code(&self, code: &str) -> Result<String, Error> {
        let saved: Saved = self.put("/api/referral/code", &Code { code }).await?;

        Ok(saved.code)
    }

    /// 邀请活动的进度与被邀请人，`page` 从 1 开始
    pub async fn campaign_invites(&self, page: u32) -> Result<CampaignInvites, Error> {
        self.call(Method::GET, &with_query("/api/campaign/invites", &[("page", Some(page.max(1).to_string()))])).await
    }
}
