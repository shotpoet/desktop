//! 站点的公共配置：启动时读取的功能开关、促销与活动、帮助与更新日志、语言包与站点状态，均不要求登录；
//! 数据形状与站点 `internal/server` 里 `beta.go`、`packs.go`、`campaign.go`、`support.go`、`announcement.go`、`help.go`、`changelog.go`、`locales.go`、`analytics.go` 一致

use std::collections::HashMap;

use reqwest::header;
use serde::{Deserialize, Deserializer};

use super::{
    Account, Client, Error, Reply,
    models::{Availability, Model},
    with_query,
};

/// 接口里的空列表或空映射可能序列化为 `null`，按默认值读取
pub(crate) fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// 积分包：`price` 与 `sale_price` 的单位为美分，`discount` 为立减的百分比，`valid_days` 为 0 时不过期
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Pack {
    #[serde(default)]
    pub tagline: String,
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub bonus: i64,
    #[serde(default)]
    pub price: i64,
    #[serde(default)]
    pub discount: i64,
    #[serde(default, rename = "salePrice")]
    pub sale_price: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default, rename = "bonusItems", deserialize_with = "null_default")]
    pub bonus_items: Vec<BonusItem>,
}

/// 大促积分包的一条赠送明细，`category` 是免费积分分类的随机标识，不限模型时为空
#[derive(Clone, Debug, Default, Deserialize)]
pub struct BonusItem {
    #[serde(default)]
    pub credits: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default)]
    pub category: String,
}

/// 自定义积分的一条赠送明细，`percent` 是按购买数量赠送的百分比
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CustomBonus {
    #[serde(default)]
    pub percent: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default)]
    pub category: String,
}

/// 自定义积分的设置
#[derive(Clone, Debug, Default, Deserialize)]
pub struct StoreCustom {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub price: i64,
    #[serde(default)]
    pub discount: i64,
    #[serde(default)]
    pub min: i64,
    #[serde(default)]
    pub max: i64,
    #[serde(default)]
    pub step: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default, rename = "bonusItems", deserialize_with = "null_default")]
    pub bonus_items: Vec<CustomBonus>,
}

/// 促销横幅的一种语言的文案
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PromotionText {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
}

/// 促销横幅：`ends_at` 为空时没有倒计时，`image` 是背景图地址，没有时为空
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Promotion {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub text: String,
    #[serde(default, rename = "endsAt")]
    pub ends_at: Option<String>,
    #[serde(default)]
    pub image: String,
    #[serde(default, deserialize_with = "null_default")]
    pub locales: HashMap<String, PromotionText>,
}

/// 购买页所需的内容（`GET /api/store`）：`refresh_at` 是下一个活动边界，`daily_bonus` 为 0 时不发放每日登录奖励
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Store {
    #[serde(default, rename = "refreshAt")]
    pub refresh_at: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub packs: Vec<Pack>,
    #[serde(default)]
    pub custom: StoreCustom,
    #[serde(default)]
    pub promotion: Option<Promotion>,
    #[serde(default, rename = "dailyBonus")]
    pub daily_bonus: i64,
    #[serde(default, rename = "dailyCategory")]
    pub daily_category: String,
}

/// 活动奖励积分可用的一个模型
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CampaignModel {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default, deserialize_with = "null_default")]
    pub tiers: Vec<String>,
}

/// 开启的活动规则，时间为 RFC 3339 字符串
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Campaign {
    #[serde(default)]
    pub key: String,
    #[serde(default, rename = "startsAt")]
    pub starts_at: String,
    #[serde(default, rename = "endsAt")]
    pub ends_at: String,
    #[serde(default, rename = "signupCredits")]
    pub signup_credits: i64,
    #[serde(default, rename = "inviteeCredits")]
    pub invitee_credits: i64,
    #[serde(default, rename = "inviterCredits")]
    pub inviter_credits: i64,
    #[serde(default, rename = "inviterLimit")]
    pub inviter_limit: i64,
    #[serde(default, rename = "validDays")]
    pub valid_days: i64,
    #[serde(default)]
    pub budget: i64,
    #[serde(default)]
    pub exhausted: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub models: Vec<CampaignModel>,
}

/// 反馈与社交链接，空字符串表示隐藏
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SupportLinks {
    #[serde(default)]
    pub feedback: String,
    #[serde(default)]
    pub x: String,
    #[serde(default)]
    pub discord: String,
    #[serde(default)]
    pub youtube: String,
}

/// 公告、更新日志与帮助条目里的图片或视频
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Media {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub width: i64,
    #[serde(default)]
    pub height: i64,
    #[serde(default)]
    pub bytes: i64,
    #[serde(default)]
    pub poster: String,
}

/// 其他语言的标题与正文
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Translation {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
}

/// 弹窗公告：标题与正文为英文，`translations` 以语言为键；界面以 `id` 与 `published_at` 判断是否关闭过
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Announcement {
    #[serde(default)]
    pub id: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, deserialize_with = "null_default")]
    pub translations: HashMap<String, Translation>,
    #[serde(default)]
    pub media: Option<Media>,
    #[serde(default, rename = "startsAt")]
    pub starts_at: Option<String>,
    #[serde(default, rename = "endsAt")]
    pub ends_at: Option<String>,
    #[serde(default, rename = "publishedAt")]
    pub published_at: Option<String>,
}

/// 更新日志的一条：`date` 为 `YYYY-MM-DD`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ChangelogEntry {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub date: String,
    #[serde(default, deserialize_with = "null_default")]
    pub tags: Vec<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, deserialize_with = "null_default")]
    pub translations: HashMap<String, Translation>,
    #[serde(default)]
    pub media: Option<Media>,
    #[serde(default, rename = "publishedAt")]
    pub published_at: Option<String>,
    #[serde(default, rename = "updatedAt")]
    pub updated_at: String,
}

/// 一页更新日志：`more` 表示后面还有，`latest` 是已发布条目中最近一次的发布时间
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Changelog {
    #[serde(default, deserialize_with = "null_default")]
    pub items: Vec<ChangelogEntry>,
    #[serde(default)]
    pub more: bool,
    #[serde(default)]
    pub latest: Option<String>,
}

/// 帮助中心的一条问答
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HelpArticle {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub body: String,
    #[serde(default, deserialize_with = "null_default")]
    pub translations: HashMap<String, Translation>,
}

/// 帮助中心的一个分类，名称为英文，`translations` 为其他语言的名称
#[derive(Clone, Debug, Default, Deserialize)]
pub struct HelpSection {
    #[serde(default)]
    pub slug: String,
    #[serde(default)]
    pub title: String,
    #[serde(default, deserialize_with = "null_default")]
    pub translations: HashMap<String, String>,
    #[serde(default, deserialize_with = "null_default")]
    pub articles: Vec<HelpArticle>,
}

/// 语言包里的一条译文：普通文案为字符串，复数文案为各形式到文字的映射
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum LocaleMessage {
    Text(String),
    Forms(HashMap<String, String>),
}

/// 一种语言后台发布的译文，`version` 是发布序号
#[derive(Clone, Debug, Default, Deserialize)]
pub struct LocalePack {
    #[serde(default)]
    pub version: i64,
    #[serde(default, deserialize_with = "null_default")]
    pub entries: HashMap<String, LocaleMessage>,
}

/// 错误上报的 Sentry 配置
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Sentry {
    #[serde(default)]
    pub dsn: String,
    #[serde(default)]
    pub environment: String,
    #[serde(default)]
    pub release: String,
}

/// 统计与错误上报的配置
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Analytics {
    #[serde(default, rename = "websiteId")]
    pub website_id: String,
    #[serde(default, rename = "scriptUrl")]
    pub script_url: String,
    #[serde(default, rename = "googleMeasurementId")]
    pub google_measurement_id: String,
    #[serde(default, rename = "googleConsentRequired")]
    pub google_consent_required: bool,
    #[serde(default)]
    pub sentry: Option<Sentry>,
}

/// 站点健康状态：`status` 为 `ok` 或 `unavailable`，`version` 是站点的发布版本
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Health {
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub frontend: String,
}

impl Health {
    pub fn ok(&self) -> bool {
        self.status == "ok"
    }
}

/// 启动时读取的内容，对应 `ui/src/startup.ts` 的初始请求；任何一项读取失败都按缺省处理，不影响其余项
#[derive(Clone, Debug, Default)]
pub struct Startup {
    /// 已登录且会话有效时的当前账户
    pub account: Option<Account>,
    pub models: Vec<Model>,
    pub store: Option<Store>,
    /// 提示词优化是否开放
    pub enhancement: bool,
    pub availability: Option<Availability>,
    pub features: Vec<String>,
    pub support_links: Option<SupportLinks>,
}

impl Client {
    /// 不带登录会话的请求，用于启动时与登录前读取的公共接口；401 不会清除本机的会话
    pub(crate) async fn public(&self, path: &str) -> Result<Reply, Error> {
        let response = self.http.get(self.site.join(path).expect("valid path")).send().await?;
        let status = response.status();
        let headers = response.headers().clone();
        let body = response.bytes().await?.to_vec();

        Ok(Reply { status, headers, body })
    }

    pub(crate) async fn public_json<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<T, Error> {
        self.public(path).await?.into_json()
    }

    /// 读取站内的公共文件（图标等）：路径必须是站内的绝对路径；返回文件内容与响应的 `Content-Type`
    pub async fn public_file(&self, path: &str) -> Result<(Vec<u8>, Option<String>), Error> {
        if !path.starts_with('/') || path.starts_with("//") {
            return Err(Error::Server("invalid file path".to_owned()));
        }

        let reply = self.public(path).await?;

        if !reply.is_success() {
            return Err(reply.failure());
        }

        let content_type = reply
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(|value| value.split(';').next().unwrap_or_default().trim().to_owned());

        Ok((reply.body, content_type))
    }

    fn com_host(&self) -> Option<bool> {
        match self.site().host_str() {
            Some("shotpoet.com" | "www.shotpoet.com") => Some(true),
            Some("shotpoet.ai" | "www.shotpoet.ai") => Some(false),
            _ => None,
        }
    }

    /// 是否为 `shotpoet.com`，站点配置还没有读到时为假
    pub fn is_com(&self) -> bool {
        self.com_host().or_else(|| self.com.get().copied()).unwrap_or(false)
    }

    /// 核对是否为 `shotpoet.com`：域名不能确定时读取一次站点配置，配置没有给出时为 `None`
    pub async fn check_com(&self) -> Result<Option<bool>, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default, rename = "legalVariant")]
            legal_variant: String,
        }

        if let Some(com) = self.com_host().or_else(|| self.com.get().copied()) {
            return Ok(Some(com));
        }

        let com = match self.public_json::<Body>("/api/site-config").await?.legal_variant.as_str() {
            "com" => true,
            "ai" => false,
            _ => return Ok(None),
        };

        Ok(Some(*self.com.get_or_init(|| com)))
    }

    /// 已全员开放的内测功能标识（`GET /api/features`）
    pub async fn released_features(&self) -> Result<Vec<String>, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default, deserialize_with = "null_default")]
            features: Vec<String>,
        }

        Ok(self.public_json::<Body>("/api/features").await?.features)
    }

    /// 购买页内容：积分包、自定义积分、促销横幅与每日登录奖励
    pub async fn store(&self) -> Result<Store, Error> {
        self.public_json("/api/store").await
    }

    /// 开启的活动，没有开启时为 `None`
    pub async fn campaign(&self) -> Result<Option<Campaign>, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default)]
            campaign: Option<Campaign>,
        }

        Ok(self.public_json::<Body>("/api/campaign").await?.campaign)
    }

    pub async fn support_links(&self) -> Result<SupportLinks, Error> {
        self.public_json("/api/support-links").await
    }

    /// 当前要弹出的公告
    pub async fn announcements(&self) -> Result<Vec<Announcement>, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default, deserialize_with = "null_default")]
            items: Vec<Announcement>,
        }

        Ok(self.public_json::<Body>("/api/announcements").await?.items)
    }

    /// 帮助中心：只含有已发布条目的分类
    pub async fn help(&self) -> Result<Vec<HelpSection>, Error> {
        #[derive(Deserialize)]
        struct Body {
            #[serde(default, deserialize_with = "null_default")]
            sections: Vec<HelpSection>,
        }

        Ok(self.public_json::<Body>("/api/help").await?.sections)
    }

    /// 一页更新日志，按日期从新到旧；`limit` 为 1 到 50，缺省时站点取 10
    pub async fn changelog(&self, offset: u32, limit: Option<u32>) -> Result<Changelog, Error> {
        self.public_json(&with_query(
            "/api/changelog",
            &[("offset", Some(offset.to_string())), ("limit", limit.map(|limit| limit.to_string()))],
        ))
        .await
    }

    /// 一种语言后台发布的译文，语言不支持时为 404（`Error::Status`）
    pub async fn locale(&self, language: &str) -> Result<LocalePack, Error> {
        self.public_json(&format!("/api/locales/{language}")).await
    }

    pub async fn analytics(&self) -> Result<Analytics, Error> {
        self.public_json("/api/analytics").await
    }

    /// 站点健康状态：数据库不可用时站点返回 503 与 `status` 为 `unavailable` 的响应体，这里同样按 `Health` 返回
    pub async fn health(&self) -> Result<Health, Error> {
        let reply = self.public("/api/health").await?;

        if (reply.is_success() || reply.status.as_u16() == 503)
            && let Ok(health) = reply.json::<Health>()
        {
            return Ok(health);
        }

        Err(reply.failure())
    }

    /// 并发读取启动时需要的内容；各项独立，读取失败的按缺省处理
    pub async fn startup(&self) -> Startup {
        let account = async { if self.has_session() { self.account().await.ok() } else { None } };

        let (account, models, store, enhancement, availability, features, support_links) = tokio::join!(
            account,
            self.models(),
            self.store(),
            self.enhancement_available(),
            self.generation_availability(),
            self.released_features(),
            self.support_links(),
        );

        Startup {
            account,
            models: models.unwrap_or_default(),
            store: store.ok(),
            enhancement: enhancement.unwrap_or(false),
            availability: availability.ok(),
            features: features.unwrap_or_default(),
            support_links: support_links.ok(),
        }
    }
}
