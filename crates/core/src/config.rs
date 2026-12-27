use url::Url;

/// 交接登录的深链接协议，网站确认登录后打开 `shotpoet://auth?code=…&state=…`
pub const LINK_SCHEME: &str = "shotpoet";

/// 默认的平台站点
pub(crate) const DEFAULT_SITE: &str = "https://shotpoet.ai";

/// 平台站点：界面的接口、本地任务与交接登录都发到这里。
/// 安装版固定为线上站点，调试构建可用环境变量 `SHOTPOET_URL` 指向本机站点
pub fn site() -> Url {
    #[cfg(debug_assertions)]
    if let Ok(value) = std::env::var("SHOTPOET_URL")
        && let Ok(url) = Url::parse(&value)
    {
        return url;
    }

    Url::parse(DEFAULT_SITE).expect("valid default site")
}
