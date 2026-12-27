//! 团队成员、邀请、角色和每月可用积分

use reqwest::{Method, Url};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::json;

use super::{Client, Error, account::Team};
use crate::agent::nullable;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    #[serde(flatten)]
    pub team: Team,
    pub credits: i64,
    pub member_cap: Option<i64>,
    pub seats: i64,
    pub seat_limit: Option<i64>,
    #[serde(default, deserialize_with = "nullable")]
    pub members: Vec<Member>,
    #[serde(default, deserialize_with = "nullable")]
    pub invites: Vec<Invite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Member {
    pub key: String,
    pub name: String,
    pub email: String,
    pub role: String,
    #[serde(rename = "self")]
    pub me: bool,
    pub cap_mode: Option<String>,
    pub cap: Option<i64>,
    pub used: Option<i64>,
    pub joined_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Invite {
    pub key: String,
    pub email: String,
    pub role: String,
    pub inviter: String,
    pub expires_at: String,
}

#[derive(Deserialize)]
pub struct Invitation {
    pub team: String,
    pub inviter: String,
    pub email: String,
    pub state: String,
    pub matches: bool,
}

#[derive(Clone)]
pub enum Change {
    Create { name: String, key: String },
    Accept(String),
    Rename(String),
    DefaultCap(Option<i64>),
    SetCap { member: String, mode: &'static str, cap: Option<i64> },
    Role { member: String, role: &'static str },
    Remove(String),
    Transfer(String),
    Leave,
    Invite { email: String, role: &'static str },
    Resend(String),
    Revoke(String),
}

fn valid(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

fn segment(key: &str) -> Result<&str, Error> {
    valid(key).then_some(key).ok_or_else(|| Error::Server("Invalid request".into()))
}

impl Client {
    pub fn team_invitation_key(&self, link: &str) -> Option<String> {
        let url = Url::parse(link.trim()).ok()?;
        if url.origin() != self.site().origin() || !url.username().is_empty() || url.password().is_some() {
            return None;
        }
        let key = url.path().strip_prefix(self.site().path().trim_end_matches('/'))?.strip_prefix("/team/join/")?.trim_end_matches('/');
        valid(key).then(|| key.to_owned())
    }

    pub async fn team_invitation(&self, invite: &str) -> Result<Invitation, Error> {
        self.get(&format!("/api/team-invites/{}", segment(invite)?)).await
    }

    pub async fn team_detail(&self, team: &str) -> Result<Detail, Error> {
        self.get(&format!("/api/teams/{}", segment(team)?)).await
    }

    /// 创建或加入团队时返回新团队标识
    pub async fn change_team(&self, team: &str, change: &Change) -> Result<Option<String>, Error> {
        let path = format!("/api/teams/{team}");
        if !matches!(change, Change::Create { .. } | Change::Accept(_)) {
            segment(team)?;
        }
        let _: IgnoredAny = match change {
            Change::Create { name, key } => {
                let created: Team = self.post("/api/teams", &json!({"name":name,"key":key})).await?;
                return Ok(Some(created.key));
            }
            Change::Accept(id) => {
                #[derive(Deserialize)]
                struct Joined {
                    team: String,
                }
                let joined: Joined = self.call(Method::POST, &format!("/api/team-invites/{}/accept", segment(id)?)).await?;
                return Ok(Some(joined.team));
            }
            Change::Rename(name) => self.patch(&path, &json!({"name":name})).await?,
            Change::DefaultCap(cap) => self.patch(&path, &json!({"memberCap":cap})).await?,
            Change::SetCap { member, mode, cap } => {
                let mut body = json!({"capMode":mode});
                if let Some(cap) = cap {
                    body["cap"] = json!(cap);
                }
                self.patch(&format!("{path}/members/{}", segment(member)?), &body).await?
            }
            Change::Role { member, role } => self.patch(&format!("{path}/members/{}", segment(member)?), &json!({"role":role})).await?,
            Change::Remove(member) => self.call(Method::DELETE, &format!("{path}/members/{}", segment(member)?)).await?,
            Change::Transfer(member) => self.post(&format!("{path}/transfer"), &json!({"member":member})).await?,
            Change::Leave => self.call(Method::POST, &format!("{path}/leave")).await?,
            Change::Invite { email, role } => self.post(&format!("{path}/invites"), &json!({"email":email,"role":role})).await?,
            Change::Resend(invite) => self.call(Method::POST, &format!("{path}/invites/{}/resend", segment(invite)?)).await?,
            Change::Revoke(invite) => self.call(Method::DELETE, &format!("{path}/invites/{}", segment(invite)?)).await?,
        };
        Ok(None)
    }
}
