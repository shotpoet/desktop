//! 可灵 Kling（待移植）；`authorization` 为全部供应商共用的鉴权头，已按 Go 版移植，保持不变

#![allow(unused_imports, dead_code)]

use base64::Engine as _;
use hmac::{Hmac, Mac};
use sha2::Sha256;

use super::{Channel, Ctx, Error, ImageRequest, ImageResult, Result, TaskResult, VideoRequest, VideoResult};

impl Channel {
    /// 鉴权头：Vidu 为 `Token`，fal 为 `Key`，可灵的 `AccessKey:SecretKey` 签成 JWT，其余为 `Bearer`
    pub(crate) fn authorization(&self) -> Result<String> {
        if self.api_key.is_empty() {
            return Ok(String::new());
        }

        match self.provider.as_str() {
            "vidu" => return Ok(format!("Token {}", self.api_key)),
            "fal" => return Ok(format!("Key {}", self.api_key)),
            _ => {}
        }

        if self.provider == "kling" && self.api_key.contains(':') {
            let (access, secret) = self.api_key.split_once(':').unwrap_or_default();

            if access.is_empty() || secret.is_empty() {
                return Err(Error::msg("可灵凭证格式应为 AccessKey:SecretKey"));
            }

            let url_safe = base64::engine::general_purpose::URL_SAFE_NO_PAD;
            let header = url_safe.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let payload = serde_json::to_vec(&serde_json::json!({"iss": access, "exp": now + 1800, "nbf": now - 5}))?;
            let unsigned = format!("{header}.{}", url_safe.encode(payload));
            let mut signature = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|error| Error::msg(error.to_string()))?;

            signature.update(unsigned.as_bytes());

            return Ok(format!("Bearer {unsigned}.{}", url_safe.encode(signature.finalize().into_bytes())));
        }

        Ok(format!("Bearer {}", self.api_key))
    }

    pub(crate) async fn kling_image(&self, _ctx: &Ctx, _request: &ImageRequest) -> Result<ImageResult> {
        Err(Error::msg("尚未移植"))
    }

    pub(crate) async fn kling_video(&self, _ctx: &Ctx, _request: &VideoRequest) -> Result<VideoResult> {
        Err(Error::msg("尚未移植"))
    }
}

pub(crate) fn decode_kling_task(_body: &[u8]) -> Result<TaskResult> {
    Err(Error::msg("尚未移植"))
}
