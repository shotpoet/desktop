//! 积分用量、账单与订单，数据形状与站点 `internal/server/history.go`、`billing.go`、`gifts.go` 一致；
//! 付款在浏览器里完成：创建订单后由界面层打开返回的 `checkout_url`

use std::collections::HashMap;

use reqwest::Method;
use serde::{Deserialize, Deserializer, Serialize};

use super::{Client, Error, with_query};
use crate::agent::nullable;

fn counts<'de, D>(deserializer: D) -> Result<HashMap<String, i64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 积分流水的变动类型：`charge`、`refund`、`purchase`、`reversal`、`adjust`、`daily`、`referral`、`signup`、`expire`、`gift`
pub const LOG_KINDS: &[&str] = &["charge", "refund", "purchase", "reversal", "adjust", "daily", "referral", "signup", "gift", "expire"];

/// 一次最多导出的流水条数，超出时站点以 400 拒绝
pub const MAX_EXPORT: usize = 10000;

/// 一条积分流水：`title` 是生成扣除与失败退还所属生成的标题，其他类型为空；`transcription` 为真时是剪辑台语音识别的扣除与失败退还；
/// `model` 是生成或语音识别所用的模型；`balance` 是变动后的余额，`refunded` 是生成扣除之后失败退还的积分；
/// `member` 是团队账户的流水由哪个成员发起，个人账户没有
#[derive(Clone, Debug, Deserialize)]
pub struct CreditLog {
    pub kind: String,
    pub amount: i64,
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub transcription: bool,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub refunded: i64,
    #[serde(default)]
    pub member: Option<LogMember>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LogMember {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub email: String,
}

/// 一页积分流水：`total` 是符合筛选条件的总数
#[derive(Clone, Debug, Deserialize)]
pub struct LogPage {
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<CreditLog>,
    #[serde(default)]
    pub total: i64,
    #[serde(default, rename = "pageSize")]
    pub page_size: i64,
}

/// 积分流水的筛选条件：`kind` 为某一变动类型，`from` 与 `to` 为 RFC 3339 时间（含 `from`、不含 `to`），
/// `member` 为团队成员的随机标识，只在团队工作区生效；条件为空时不发送
#[derive(Clone, Debug, Default)]
pub struct LogFilter {
    pub kind: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub member: Option<String>,
}

impl LogFilter {
    fn apply(&self, path: &str, page: Option<u32>) -> String {
        let text = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());

        with_query(
            path,
            &[
                ("page", page.map(|page| page.to_string())),
                ("kind", text(&self.kind)),
                ("from", text(&self.from)),
                ("to", text(&self.to)),
                ("member", text(&self.member)),
            ],
        )
    }
}

/// 还有剩余的积分批次：`source` 是发放途径（`purchase`、`gift`、`daily`、`referral`、`signup`、`adjust`，没有记录时为空），
/// `bonus` 为真时是积分包的赠送部分，`restricted` 为真时是免费积分，`category` 是免费积分分类的随机标识，`expires_at` 为空时不过期
#[derive(Clone, Debug, Deserialize)]
pub struct CreditLot {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub bonus: bool,
    #[serde(default)]
    pub restricted: bool,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub granted: i64,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default, rename = "expiresAt")]
    pub expires_at: Option<String>,
    #[serde(default)]
    pub frozen: bool,
}

/// 免费积分分类对外展示的名称：`title` 为英文，`translations` 为其他语言，`title` 为空时以可用模型代替
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CategoryLabel {
    #[serde(default)]
    pub title: String,
    #[serde(default, deserialize_with = "text_map")]
    pub translations: HashMap<String, String>,
}

fn text_map<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 账户积分的构成：`general` 是通用积分，`restricted` 是免费积分，`other` 是不在任何批次中的余额，
/// `lots` 按扣除顺序排列，`categories` 的键为分类的随机标识
#[derive(Clone, Debug, Default, Deserialize)]
pub struct CreditLots {
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub available: i64,
    #[serde(default)]
    pub frozen: i64,
    #[serde(default)]
    pub general: i64,
    #[serde(default)]
    pub restricted: i64,
    #[serde(default)]
    pub other: i64,
    #[serde(default, rename = "nonExpiring")]
    pub non_expiring: i64,
    #[serde(default)]
    pub purchased: i64,
    #[serde(default)]
    pub bonus: i64,
    #[serde(default)]
    pub subscription: i64,
    #[serde(default, deserialize_with = "nullable")]
    pub lots: Vec<CreditLot>,
    #[serde(default, deserialize_with = "labels")]
    pub categories: HashMap<String, CategoryLabel>,
}

fn labels<'de, D>(deserializer: D) -> Result<HashMap<String, CategoryLabel>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 兑换礼品卡的结果：`credits` 是到账积分，`balance` 是兑换后的余额，`restricted` 为真时到账的是免费积分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct GiftRedeemed {
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub balance: i64,
    #[serde(default)]
    pub restricted: bool,
    #[serde(default, rename = "restrictedCredits")]
    pub restricted_credits: i64,
    #[serde(default, rename = "freeCreditsByCategory", deserialize_with = "counts")]
    pub free_credits_by_category: HashMap<String, i64>,
}

/// 账单中的一笔订单：`payment_id` 是付款 ID，按它下载发票，促销码全额减免的零元订单与非 Stripe 的订单为空；
/// `price` 是实付售价，单位为美分；`status` 为 `paid` 或 `refunded`；`kind` 为 `pack` 或 `custom`
#[derive(Clone, Debug, Deserialize)]
pub struct OrderItem {
    #[serde(default, rename = "paymentId")]
    pub payment_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub gift: bool,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub price: i64,
    #[serde(default)]
    pub discount: i64,
    #[serde(default)]
    pub status: String,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
    #[serde(default, rename = "paidAt")]
    pub paid_at: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct OrderPage {
    #[serde(default, deserialize_with = "nullable")]
    pub items: Vec<OrderItem>,
    #[serde(default)]
    pub total: i64,
    #[serde(default, rename = "pageSize")]
    pub page_size: i64,
}

/// 可用的收款选项：`direct_payment_methods` 为可直接选用的支付方式（`wechat_pay`、`alipay`），
/// `huifu_payment_methods` 是其中由汇付处理的
#[derive(Clone, Debug, Default, Deserialize)]
pub struct PaymentOptions {
    #[serde(default)]
    pub mode: String,
    #[serde(default, rename = "directPaymentMethods", deserialize_with = "nullable")]
    pub direct_payment_methods: Vec<String>,
    #[serde(default, rename = "huifuPaymentMethods", deserialize_with = "nullable")]
    pub huifu_payment_methods: Vec<String>,
    #[serde(default, rename = "managedPayments")]
    pub managed_payments: bool,
}

/// 发起购买的内容：`pack_id` 为要买的积分包，`credits` 大于 0 时改为买这个数量的自定义积分；
/// `request_id` 是这次购买意图的随机标识，重试同一次购买时沿用；`return_path` 是付款后回到的站内页面，缺省时回到购买页
#[derive(Clone, Debug, Default, Serialize)]
pub struct OrderRequest {
    #[serde(rename = "requestId", skip_serializing_if = "String::is_empty")]
    pub request_id: String,
    #[serde(rename = "packId")]
    pub pack_id: i64,
    pub gift: bool,
    pub credits: i64,
    #[serde(rename = "returnPath", skip_serializing_if = "String::is_empty")]
    pub return_path: String,
    #[serde(rename = "paymentMethod", skip_serializing_if = "String::is_empty")]
    pub payment_method: String,
}

impl OrderRequest {
    fn new() -> Self {
        Self { request_id: format!("{:032x}", rand::random::<u128>()), ..Self::default() }
    }

    /// 购买积分包
    pub fn pack(pack_id: i64) -> Self {
        Self { pack_id, ..Self::new() }
    }

    /// 购买自定义数量的积分
    pub fn custom(credits: i64) -> Self {
        Self { credits, ..Self::new() }
    }
}

/// 扫码支付的二维码：`image` 为 PNG 的 Base64
#[derive(Clone, Debug, Deserialize)]
pub struct CheckoutQr {
    #[serde(default, rename = "sessionId")]
    pub session_id: String,
    #[serde(default)]
    pub image: String,
    #[serde(default)]
    pub amount: i64,
}

/// 积分包订单：`checkout_url` 是结账页地址，`checkout_qr` 是扫码支付的二维码，二者只在创建时返回其一；
/// `price` 是以美分计的实付售价，`status` 为 `pending`、`paid` 等，`balance` 是当前余额
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Order {
    #[serde(default)]
    pub gift: bool,
    #[serde(default, rename = "checkoutUrl")]
    pub checkout_url: Option<String>,
    #[serde(default, rename = "checkoutQr")]
    pub checkout_qr: Option<CheckoutQr>,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub price: i64,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub balance: i64,
    #[serde(default, rename = "checkoutStatus")]
    pub checkout_status: String,
}

#[derive(Serialize)]
struct Code<'a> {
    code: &'a str,
}

#[derive(Serialize)]
struct SessionRef<'a> {
    #[serde(rename = "sessionId")]
    session_id: &'a str,
}

#[derive(Deserialize)]
struct Export {
    #[serde(default, deserialize_with = "nullable")]
    items: Vec<CreditLog>,
}

impl Client {
    /// 积分流水，按时间倒序，`page` 从 1 开始，每页条数见 `LogPage::page_size`
    pub async fn credit_logs(&self, page: u32, filter: &LogFilter) -> Result<LogPage, Error> {
        self.get(&filter.apply("/api/credit-logs", Some(page.max(1)))).await
    }

    /// 按筛选条件返回全部流水（至多 `MAX_EXPORT` 条，超出时站点返回 400），由界面层生成 CSV
    pub async fn export_credit_logs(&self, filter: &LogFilter) -> Result<Vec<CreditLog>, Error> {
        let export: Export = self.get(&filter.apply("/api/credit-logs/export", None)).await?;

        Ok(export.items)
    }

    /// 账户积分的构成
    pub async fn credit_lots(&self) -> Result<CreditLots, Error> {
        self.get("/api/credit-lots").await
    }

    /// 兑换礼品卡：兑换码无效或已用时站点以非 2xx 拒绝，原因在 `Error::Status` 的 `message` 里
    pub async fn redeem_gift(&self, code: &str) -> Result<GiftRedeemed, Error> {
        self.post("/api/gift-cards/redeem", &Code { code }).await
    }

    /// 已付款与已退款的订单，按创建时间倒序，`page` 从 1 开始
    pub async fn orders(&self, page: u32) -> Result<OrderPage, Error> {
        self.get(&with_query("/api/credit-orders", &[("page", Some(page.max(1).to_string()))])).await
    }

    /// 下载订单的发票：返回文件内容与 `Content-Type`；站点没有发票文件时跳转到付款收据页，返回的是那个页面
    pub async fn invoice(&self, payment_id: &str) -> Result<(Vec<u8>, Option<String>), Error> {
        self.bytes(&format!("/api/invoices/{}", super::library::segment(payment_id))).await
    }

    /// 可用的收款选项
    pub async fn payment_options(&self) -> Result<PaymentOptions, Error> {
        self.get("/api/billing").await
    }

    /// 创建待支付订单与结账会话，界面层在浏览器里打开返回的 `checkout_url`。
    /// 站点的拒绝都经 `Error::Status`：400 为数量或积分包无效、支付方式不可用、收款未开放或结账失败，410 为结账会话已过期或订单已付款；
    /// 只有团队所有者与管理员能在团队工作区创建订单
    pub async fn create_order(&self, request: &OrderRequest) -> Result<Order, Error> {
        self.post("/api/credit-orders", request).await
    }

    /// 付款后用结账会话 ID（付款后回到站内的地址里的 `session_id`）核对订单，付款未确认时订单状态仍为待支付
    pub async fn sync_order(&self, session_id: &str) -> Result<Order, Error> {
        self.json(self.request(Method::POST, "/api/credit-orders/sync")?.json(&SessionRef { session_id })).await
    }
}
