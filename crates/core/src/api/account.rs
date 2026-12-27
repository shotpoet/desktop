//! 账户资料与登录设备，数据形状与站点 `internal/server/session.go`、`account.go` 一致；
//! 验证码登录、密码登录与找回密码走网页与交接登录，桌面客户端不提供

use std::collections::HashMap;

use reqwest::{Method, multipart};
use serde::{Deserialize, Deserializer, Serialize, de::IgnoredAny};

use super::{Client, Error, library::UploadFile};
use crate::agent::nullable;

/// 接口里的空映射可能序列化为 `null`
fn map<'de, D>(deserializer: D) -> Result<HashMap<String, String>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

fn counts<'de, D>(deserializer: D) -> Result<HashMap<String, i64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(Option::deserialize(deserializer)?.unwrap_or_default())
}

/// 当前账户加入的团队
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
pub struct Team {
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub role: String,
}

/// 会话所在的团队工作区，个人工作区时没有；有它时积分与免费积分是团队账户的
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Workspace {
    pub key: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub dir: String,
    #[serde(default)]
    pub credits: i64,
    /// 当前成员本月的额度，不限额时为 `None`
    #[serde(default)]
    pub cap: Option<i64>,
    #[serde(default)]
    pub used: i64,
}

/// 账户资料：`GET /api/session`、修改资料、头像、订阅偏好与解绑第三方账户的响应共用；
/// 后几个响应只含前半部分，其余字段取默认值。
/// `avatar` 是头像的存储键（站内地址为 `/api/files/<键>`），为空时显示首字母；`role` 为 `user` 以外时可以进入管理端；
/// `connections` 是已关联的第三方账户，键为登录方式（`google`、`discord`、`x`），值为显示名称，关联较早的在下一次用该方式登录前为空
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Profile {
    /// 账户 ID，只返回给后台角色
    #[serde(default)]
    pub id: i64,
    pub email: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub avatar: String,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub credits: i64,
    /// 是否订阅营销邮件
    #[serde(default)]
    pub newsletter: bool,
    #[serde(default, deserialize_with = "map")]
    pub connections: HashMap<String, String>,
    #[serde(default)]
    pub creator: bool,
    /// 账户所在启用的内测组开放的功能标识
    #[serde(default, deserialize_with = "nullable")]
    pub features: Vec<String>,
    /// 免费积分合计
    #[serde(default, rename = "restrictedCredits")]
    pub restricted_credits: i64,
    /// 免费积分，键为分类的随机标识
    #[serde(default, rename = "freeCreditsByCategory", deserialize_with = "counts")]
    pub free_credits_by_category: HashMap<String, i64>,
    /// 这次发放的每日登录奖励
    #[serde(default, rename = "dailyBonus")]
    pub daily_bonus: i64,
    /// 新用户注册奖励尚未判定，需先完成人机验证再领取
    #[serde(default, rename = "signupPending")]
    pub signup_pending: bool,
    #[serde(default)]
    pub workspace: Option<Workspace>,
}

impl Profile {
    /// 显示名称：用户名，没有时取邮箱 `@` 之前的部分
    pub fn display_name(&self) -> &str {
        if self.name.is_empty() { self.email.split('@').next().unwrap_or_default() } else { &self.name }
    }

    /// 头像的站内地址，没有头像时为 `None`
    pub fn avatar_path(&self) -> Option<String> {
        (!self.avatar.is_empty()).then(|| format!("/api/files/{}", self.avatar))
    }

    /// 是否为后台角色
    pub fn is_staff(&self) -> bool {
        !self.role.is_empty() && self.role != "user"
    }
}

/// 修改资料的内容：用户名去掉首尾空白后 1 至 32 个字符，`language` 为界面语言，之后的通知邮件用这种语言；只发送给出的项
#[derive(Clone, Debug, Default, Serialize)]
pub struct ProfileChange {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
}

/// 一台登录设备：`current` 是当前设备，`online` 表示最近仍有活动
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Device {
    pub key: String,
    #[serde(default)]
    pub mobile: bool,
    #[serde(default)]
    pub system: String,
    #[serde(default)]
    pub browser: String,
    #[serde(default)]
    pub ip: String,
    #[serde(default)]
    pub current: bool,
    #[serde(default)]
    pub online: bool,
}

#[derive(Serialize)]
struct Newsletter {
    subscribed: bool,
}

impl Client {
    pub async fn teams(&self) -> Result<Vec<Team>, Error> {
        let teams: Option<Vec<Team>> = self.get("/api/teams").await?;

        Ok(teams.unwrap_or_default())
    }

    /// 切换当前会话的工作区，空字符串表示个人工作区
    pub async fn switch_workspace(&self, team: &str) -> Result<(), Error> {
        self.put::<_, IgnoredAny>("/api/workspace", &serde_json::json!({ "team": team })).await.map(drop)
    }

    /// 读取当前账户的完整资料；会话失效时清除本机保存的令牌
    pub async fn profile(&self) -> Result<Profile, Error> {
        self.get("/api/session").await
    }

    /// 修改用户名或界面语言，返回修改后的资料
    pub async fn update_profile(&self, change: &ProfileChange) -> Result<Profile, Error> {
        self.patch("/api/account", change).await
    }

    /// 订阅或退订营销邮件
    pub async fn set_newsletter(&self, subscribed: bool) -> Result<Profile, Error> {
        self.put("/api/account/newsletter", &Newsletter { subscribed }).await
    }

    /// 上传头像，站点居中裁成正方形后保存，大小上限 10 MB
    pub async fn upload_avatar(&self, file: &UploadFile) -> Result<Profile, Error> {
        let form = multipart::Form::new().part("avatar", file.part(None).await?);

        self.json(self.request(Method::PUT, "/api/account/avatar")?.multipart(form)).await
    }

    /// 解除第三方账户的关联，`method` 为 `google`、`discord` 或 `x`；关联需要在网页上授权，桌面客户端不提供
    pub async fn unlink_connection(&self, method: &str) -> Result<Profile, Error> {
        self.call(Method::DELETE, &format!("/api/account/connections/{method}")).await
    }

    /// 登录设备，当前设备在其中
    pub async fn devices(&self) -> Result<Vec<Device>, Error> {
        let devices: Option<Vec<Device>> = self.get("/api/devices").await?;

        Ok(devices.unwrap_or_default())
    }

    /// 踢出一台设备；踢出的是当前设备时本机的登录会话随之失效，一并清除保存的令牌
    pub async fn remove_device(&self, device: &Device) -> Result<(), Error> {
        self.call::<IgnoredAny>(Method::DELETE, &format!("/api/devices/{}", device.key)).await?;

        if device.current {
            self.forget()?;
        }

        Ok(())
    }

    /// 踢出全部设备，包括当前设备：本机的登录会话随之失效，一并清除保存的令牌
    pub async fn remove_all_devices(&self) -> Result<(), Error> {
        self.call::<IgnoredAny>(Method::DELETE, "/api/devices").await?;

        self.forget()
    }
}
