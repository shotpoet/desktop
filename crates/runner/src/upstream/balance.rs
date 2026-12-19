//! 供应商账户余额，目前只有 Atlas Cloud 提供

use serde::{Deserialize, Serialize};

use super::{Channel, Error, Result};

/// 保留上游金额的十进制精度与币种
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Money {
    #[serde(default)]
    pub value: String,
    #[serde(default)]
    pub currency: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Account {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default, rename = "type")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct CreditGrant {
    #[serde(default)]
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining_overdraft: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overdrawn: Option<Money>,
}

/// 供应商账户余额，缺少的金额字段保持为空
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Balance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<Account>,
    pub available: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cash: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bonus: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_bonus: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frozen: Option<Money>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_grant: Option<CreditGrant>,
}

impl Channel {
    /// 读取所用凭证所属账户的余额
    pub async fn balance(&self) -> Result<Balance> {
        let channel = self.clone().resolved();

        if channel.provider != "atlascloud" {
            return Err(Error::msg("该供应商不支持余额查询"));
        }

        if channel.api_key.is_empty() {
            return Err(Error::msg("请配置 Atlas Cloud API Key"));
        }

        let body = channel.json_get("/public/v1/balance").await?;

        parse_balance(&body)
    }
}

/// 解析并校验余额响应：可用余额与各金额须是有限的数字且有币种
pub(crate) fn parse_balance(body: &[u8]) -> Result<Balance> {
    let balance: Balance = serde_json::from_slice(body)?;

    match &balance.available {
        Some(available) if !available.currency.is_empty() && !available.value.trim().is_empty() => {}
        _ => return Err(Error::msg("上游 Atlas Cloud 未返回可用余额")),
    }

    let mut amounts = vec![&balance.available, &balance.cash, &balance.bonus, &balance.subscription_bonus, &balance.frozen];

    if let Some(grant) = &balance.credit_grant {
        amounts.extend([&grant.granted, &grant.used, &grant.remaining_overdraft, &grant.overdrawn]);
    }

    for money in amounts.into_iter().flatten() {
        // Go 的 ParseFloat 不接受首尾空白，NaN 与无穷大按无效处理
        let valid = money.value.parse::<f64>().is_ok_and(f64::is_finite) && !money.currency.trim().is_empty();

        if !valid {
            return Err(Error::msg("上游 Atlas Cloud 返回了无效的余额金额"));
        }
    }

    Ok(balance)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_valid_balance() {
        let balance =
            parse_balance(br#"{"available":{"value":"12.50","currency":"USD"},"frozen":{"value":"0","currency":"USD"}}"#).unwrap();

        assert_eq!(balance.available.unwrap().value, "12.50");
    }

    #[test]
    fn rejects_missing_or_invalid_amounts() {
        let error = |body: &str| parse_balance(body.as_bytes()).unwrap_err().to_string();

        assert_eq!(error(r#"{}"#), "上游 Atlas Cloud 未返回可用余额");
        assert_eq!(error(r#"{"available":{"value":" ","currency":"USD"}}"#), "上游 Atlas Cloud 未返回可用余额");
        assert_eq!(error(r#"{"available":{"value":"abc","currency":"USD"}}"#), "上游 Atlas Cloud 返回了无效的余额金额");
        assert_eq!(
            error(r#"{"available":{"value":"1","currency":"USD"},"bonus":{"value":"NaN","currency":"USD"}}"#),
            "上游 Atlas Cloud 返回了无效的余额金额"
        );
    }
}
