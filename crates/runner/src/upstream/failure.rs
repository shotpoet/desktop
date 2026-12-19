//! 上游错误的分类：各供应商的错误码与原因归入生成流程共用的分类后写入 `ApiError::code`

use super::{ApiError, Channel};

/// 上游的安全审核拒绝请求或生成结果
pub const CODE_MODERATION_BLOCKED: &str = "moderation_blocked";

/// 上游认为提示词、参考文件或生成结果可能涉及版权或知名 IP
pub const CODE_COPYRIGHT: &str = "copyright_restricted";

/// 上游认为参考文件或生成结果包含真人，可能涉及肖像或伪造
pub const CODE_LIKENESS: &str = "likeness_restricted";

/// 上游限流或并发超出上限
pub const CODE_RATE_LIMITED: &str = "rate_limited";

/// 上游鉴权失败、账户欠费、额度用尽或模型服务未开通
pub const CODE_UNAVAILABLE: &str = "service_unavailable";

/// 上游处理超时或任务过期
pub const CODE_TIMEOUT: &str = "timeout";

/// 上游拒绝的是参考图或参考视频
pub const SUBJECT_REFERENCE: &str = "reference";

/// 上游拒绝的是生成的音频
pub const SUBJECT_AUDIO: &str = "audio";

/// 各供应商通用的文字错误码（小写）对应的分类
fn code_category(code: &str) -> Option<&'static str> {
    Some(match code {
        "content_policy_violation"
        | "content_filter"
        | "safety"
        | "moderation_blocked"
        | "inputdatainspectionfailed"
        | "outputdatainspectionfailed"
        | "datainspectionfailed"
        | "data_inspection_failed"
        | "failedoperation.sensitivecontent" => CODE_MODERATION_BLOCKED,
        "ipinfringementsuspect" => CODE_COPYRIGHT,
        "rate_limit_exceeded" | "requestbursttoofast" | "serveroverloaded" | "inflightbatchsizeexceeded" | "resource_exhausted" => {
            CODE_RATE_LIMITED
        }
        "insufficient_quota"
        | "billing_hard_limit_reached"
        | "invalid_api_key"
        | "authenticationerror"
        | "accountoverdueerror"
        | "operationdenied.serviceoverdue"
        | "operationdenied.servicenotopen"
        | "accountquotaexceeded"
        | "setlimitexceeded"
        | "modelnotopen"
        | "arrearage"
        | "budgetlimitexceeded"
        | "prepaidbilloverdue"
        | "postpaidbilloverdue"
        | "allocationquota.freetieronly"
        | "internalserviceerror"
        | "internalerror"
        | "modelloading"
        | "serviceconnectionrefused"
        | "noavailableservice"
        | "serviceunavailable" => CODE_UNAVAILABLE,
        "requesttimeout" | "internalerror.timeout" | "deadline_exceeded" => CODE_TIMEOUT,
        _ => return None,
    })
}

/// 只在单个供应商内有意义的数字错误码对应的分类
fn provider_category(provider: &str, code: &str) -> Option<&'static str> {
    Some(match (provider, code) {
        ("minimax", "1001") => CODE_TIMEOUT,
        ("minimax", "1002" | "1039") => CODE_RATE_LIMITED,
        ("minimax", "1004" | "1008" | "1013" | "2049") => CODE_UNAVAILABLE,
        ("minimax", "1026" | "1027") => CODE_MODERATION_BLOCKED,
        ("kling", "1000" | "1001" | "1002" | "1003" | "1004" | "1100" | "1101" | "1102" | "1103") => CODE_UNAVAILABLE,
        ("kling", "1301") => CODE_MODERATION_BLOCKED,
        ("kling", "1302" | "1303") => CODE_RATE_LIMITED,
        ("kling", "5000" | "5001") => CODE_UNAVAILABLE,
        ("kling", "5002") => CODE_TIMEOUT,
        _ => return None,
    })
}

/// 供应商明确表示凭证无效的文字错误码（小写），上游没有返回 401 时据此识别凭证被拒
fn auth_code(code: &str) -> bool {
    matches!(code, "invalid_api_key" | "authenticationerror" | "invalidapikey")
}

/// 只在单个供应商内表示凭证无效的数字错误码
fn provider_auth_code(provider: &str, code: &str) -> bool {
    matches!((provider, code), ("minimax", "1004" | "2049") | ("kling", "1000" | "1001" | "1002" | "1003" | "1004"))
}

/// 原因文字（小写）中的关键词与对应的分类，用于错误码识别不出分类的情况；
/// 转发其他厂商的平台常把厂商的错误码写在原因开头，如 `InputImageSensitiveContentDetected.PolicyViolation`
struct ReasonRule {
    category: &'static str,
    keywords: &'static [&'static str],
}

/// 识别版权与真人肖像，先于错误码判断：同一个审核错误码下的版权与肖像拒绝不能靠改写提示词解决
const RESTRICTION_RULES: &[ReasonRule] = &[
    ReasonRule {
        category: CODE_COPYRIGHT,
        keywords: &["policyviolation", "copyright", "intellectual property", "ip infringement", "ipinfringement"],
    },
    ReasonRule {
        category: CODE_LIKENESS,
        keywords: &["privacyinformation", "deepfake", "real person", "real people", "real human", "celebrit", "public figure"],
    },
];

/// 在错误码识别不出分类时按顺序判断
const REASON_RULES: &[ReasonRule] = &[
    ReasonRule {
        category: CODE_MODERATION_BLOCKED,
        keywords: &["sensitivecontentdetected", "datainspectionfailed", "inappropriate content", "content policy", "safety system"],
    },
    ReasonRule { category: CODE_RATE_LIMITED, keywords: &["rate limit", "too many requests"] },
    ReasonRule { category: CODE_TIMEOUT, keywords: &["timed out", "timeout"] },
    ReasonRule { category: CODE_UNAVAILABLE, keywords: &["internal error", "internal server error", "service unavailable"] },
];

impl Channel {
    /// 判断上游拒绝了渠道的凭证：渠道的请求返回 401，或供应商明确表示凭证无效的错误码（腾讯云为 `AuthFailure` 开头）；
    /// 403 可能是欠费、未开通或地区与防火墙拦截，不算；不经渠道的请求（下载结果文件等，`provider` 为空）不算
    pub(crate) fn rejects_credential(&self, status: u16, code: &str) -> bool {
        if self.provider.is_empty() {
            return false;
        }

        if status == 401 {
            return true;
        }

        let lower = code.to_lowercase();

        auth_code(&lower) || provider_auth_code(&self.provider, &lower) || lower.starts_with("authfailure")
    }

    /// 把上游的错误码与原因归入生成流程共用的分类：先按版权与真人肖像的错误码与原因文字识别，
    /// 再按错误码与其余原因文字识别；都对不上时返回原来的错误码
    pub(crate) fn failure_code(&self, code: &str, reason: &str) -> String {
        let lower = code.to_lowercase();

        // 火山方舟按子类区分版权（PolicyViolation）与真人（PrivacyInformation、DeepFake）
        if lower.ends_with(".policyviolation") {
            return CODE_COPYRIGHT.to_owned();
        }

        if lower.ends_with(".privacyinformation") || lower.ends_with(".deepfake") {
            return CODE_LIKENESS.to_owned();
        }

        let text = reason.to_lowercase();

        if let Some(category) = match_reason(&text, RESTRICTION_RULES) {
            return category.to_owned();
        }

        if let Some(category) = provider_category(&self.provider, &lower) {
            return category.to_owned();
        }

        if let Some(category) = code_category(&lower) {
            return category.to_owned();
        }

        // 火山方舟、阿里云百炼与腾讯云的同类错误码按前缀或片段归类，如 InputTextSensitiveContentDetected、Throttling.RateQuota
        if lower.contains("sensitivecontentdetected") {
            return CODE_MODERATION_BLOCKED.to_owned();
        }

        if lower.starts_with("throttling") || lower.contains("ratelimit") || lower.starts_with("requestlimitexceeded") {
            return CODE_RATE_LIMITED.to_owned();
        }

        if lower.starts_with("quotaexceeded") {
            return CODE_UNAVAILABLE.to_owned();
        }

        if let Some(category) = match_reason(&text, REASON_RULES) {
            return category.to_owned();
        }

        code.to_owned()
    }

    /// 任务失败转为错误：状态码固定为 400，原因为空时为 `Generation failed`
    pub(crate) fn task_error(&self, code: &str, message: &str) -> super::Error {
        let message = if message.is_empty() { "Generation failed" } else { message };

        super::Error::Api(ApiError {
            status_code: 400,
            code: self.failure_code(code, message),
            reason: super::mask_secret(message, &self.api_key),
            unauthorized: self.rejects_credential(400, code),
            ..Default::default()
        })
    }
}

/// 返回第一条关键词出现在 `text` 中的规则的分类，都没有出现时返回 `None`
fn match_reason(text: &str, rules: &[ReasonRule]) -> Option<&'static str> {
    rules.iter().find(|rule| rule.keywords.iter().any(|keyword| text.contains(keyword))).map(|rule| rule.category)
}

impl ApiError {
    /// 上游拒绝的内容：参考图或参考视频为 `SUBJECT_REFERENCE`，生成的音频为 `SUBJECT_AUDIO`，原因中看不出时为空
    pub fn subject(&self) -> &'static str {
        let text = self.reason.to_lowercase();

        if ["input image", "input video", "inputimage", "inputvideo", "reference image", "reference video"]
            .iter()
            .any(|keyword| text.contains(keyword))
        {
            SUBJECT_REFERENCE
        } else if text.contains("audio") {
            SUBJECT_AUDIO
        } else {
            ""
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn channel(provider: &str) -> Channel {
        Channel { provider: provider.to_owned(), api_key: "sk-test-key-12345678".to_owned(), ..Default::default() }
    }

    #[test]
    fn classifies_by_code() {
        let ark = channel("ark");

        assert_eq!(ark.failure_code("InputTextSensitiveContentDetected", ""), CODE_MODERATION_BLOCKED);
        assert_eq!(ark.failure_code("Throttling.RateQuota", ""), CODE_RATE_LIMITED);
        assert_eq!(ark.failure_code("QuotaExceeded.Foo", ""), CODE_UNAVAILABLE);
        assert_eq!(ark.failure_code("rate_limit_exceeded", ""), CODE_RATE_LIMITED);
        assert_eq!(ark.failure_code("AccountOverdueError", ""), CODE_UNAVAILABLE);
        assert_eq!(ark.failure_code("RequestTimeout", ""), CODE_TIMEOUT);
        assert_eq!(ark.failure_code("Something", "plain"), "Something");
    }

    #[test]
    fn classifies_by_provider_code() {
        assert_eq!(channel("minimax").failure_code("1026", ""), CODE_MODERATION_BLOCKED);
        assert_eq!(channel("minimax").failure_code("1002", ""), CODE_RATE_LIMITED);
        assert_eq!(channel("kling").failure_code("1302", ""), CODE_RATE_LIMITED);
        assert_eq!(channel("openai").failure_code("1302", ""), "1302");
    }

    #[test]
    fn copyright_and_likeness_win_over_moderation() {
        let ark = channel("ark");

        assert_eq!(ark.failure_code("InputImageSensitiveContentDetected.PrivacyInformation", ""), CODE_LIKENESS);
        assert_eq!(ark.failure_code("OutputVideoSensitiveContentDetected.PolicyViolation", ""), CODE_COPYRIGHT);
        assert_eq!(ark.failure_code("x", "InputImageSensitiveContentDetected.PolicyViolation: the request"), CODE_COPYRIGHT);
        assert_eq!(ark.failure_code("content_filter", "the image shows a real person"), CODE_LIKENESS);
    }

    #[test]
    fn classifies_by_reason_when_code_is_unknown() {
        let openai = channel("openai");

        assert_eq!(openai.failure_code("", "Your request was rejected by the safety system"), CODE_MODERATION_BLOCKED);
        assert_eq!(openai.failure_code("", "Too many requests"), CODE_RATE_LIMITED);
        assert_eq!(openai.failure_code("", "upstream timed out"), CODE_TIMEOUT);
        assert_eq!(openai.failure_code("", "internal server error"), CODE_UNAVAILABLE);
        assert_eq!(openai.failure_code("odd", "something else"), "odd");
    }

    #[test]
    fn credential_rejection() {
        assert!(channel("openai").rejects_credential(401, ""));
        assert!(!channel("openai").rejects_credential(403, ""));
        assert!(channel("openai").rejects_credential(400, "invalid_api_key"));
        assert!(channel("minimax").rejects_credential(200, "1004"));
        assert!(!channel("openai").rejects_credential(200, "1004"));
        assert!(channel("tencent-vod").rejects_credential(400, "AuthFailure.SignatureFailure"));
        assert!(!Channel::default().rejects_credential(401, ""));
    }

    #[test]
    fn task_error_masks_the_key_and_defaults_the_reason() {
        let error = channel("openai").task_error("", "failed with sk-test-key-12345678");
        let failure = error.api().unwrap();

        assert_eq!(failure.status_code, 400);
        assert_eq!(failure.reason, "failed with sk-****5678");
        assert_eq!(channel("openai").task_error("", "").api().unwrap().reason, "Generation failed");
    }

    #[test]
    fn subject_of_a_rejection() {
        let error = |reason: &str| ApiError { reason: reason.to_owned(), ..Default::default() };

        assert_eq!(error("The input image may contain sensitive content").subject(), SUBJECT_REFERENCE);
        assert_eq!(error("generated audio blocked").subject(), SUBJECT_AUDIO);
        assert_eq!(error("other").subject(), "");
    }
}
