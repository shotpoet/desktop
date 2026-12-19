use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use sha2::{Digest, Sha256};
use url::Url;

use crate::config::{self, LINK_SCHEME};

/// 进行中的交接：状态值用于核对深链接来自这一次登录，校验值只留在客户端
#[derive(Clone)]
pub struct Pending {
    state: String,
    verifier: String,
}

/// 深链接里带回的交接码
pub struct Handoff {
    pub code: String,
    pub verifier: String,
}

fn random(bytes: usize) -> String {
    let mut buffer = vec![0u8; bytes];
    rand::rng().fill_bytes(&mut buffer);

    URL_SAFE_NO_PAD.encode(buffer)
}

impl Pending {
    /// 开始一次交接登录，返回交接状态与要在系统浏览器里打开的登录确认页地址
    pub fn begin() -> (Self, Url) {
        let verifier = random(32);
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
        let state = random(16);

        let mut url = config::site().join("/desktop/authorize").expect("valid path");
        url.query_pairs_mut().append_pair("challenge", &challenge).append_pair("state", &state);

        (Self { state, verifier }, url)
    }

    /// 解析深链接：不是 `shotpoet://auth`、状态值不符或没有交接码的链接返回 `None`
    pub fn accept(&self, link: &str) -> Option<Handoff> {
        let url = Url::parse(link).ok()?;
        if url.scheme() != LINK_SCHEME || url.host_str() != Some("auth") {
            return None;
        }

        let mut code = None;
        let mut state = None;
        for (key, value) in url.query_pairs() {
            match key.as_ref() {
                "code" => code = Some(value.into_owned()),
                "state" => state = Some(value.into_owned()),
                _ => {}
            }
        }

        let code = code.filter(|code| !code.is_empty())?;
        if state.as_deref() != Some(&self.state) {
            return None;
        }

        Some(Handoff { code, verifier: self.verifier.clone() })
    }
}

/// 链接是否属于客户端的深链接协议
pub fn is_link(value: &str) -> bool {
    value.starts_with(&format!("{LINK_SCHEME}://"))
}
