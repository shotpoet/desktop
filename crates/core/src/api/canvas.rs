//! 画布快照、增量与写入。每个视图的请求和房间事件使用相同的客户端标识

use reqwest::{Method, multipart};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Client, Error};
use crate::agent::nullable;

pub const LAYOUT_VERSION: u8 = 2;

pub fn new_key() -> String {
    const LETTERS: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    (0..12).map(|_| LETTERS[rand::random::<u8>() as usize % LETTERS.len()] as char).collect()
}

#[derive(Deserialize)]
pub struct Snapshot {
    #[serde(skip)]
    pub member_view: Option<MemberView>,
    pub project: Value,
    pub board: Value,
    #[serde(flatten)]
    pub content: Content,
}

#[derive(Deserialize)]
pub struct Delta {
    pub name: String,
    pub mode: String,
    #[serde(default, deserialize_with = "nullable")]
    pub removed: Vec<String>,
    pub total: usize,
    #[serde(flatten)]
    pub content: Content,
}

/// 节点与草稿按类型携带不同的字段，读写时保留完整参数
#[derive(Deserialize)]
pub struct Content {
    pub at: i64,
    #[serde(default)]
    pub access: Option<String>,
    #[serde(default, deserialize_with = "nullable")]
    pub nodes: Vec<Value>,
    #[serde(default, deserialize_with = "nullable")]
    pub groups: Vec<Value>,
    #[serde(default, deserialize_with = "nullable")]
    pub frames: Vec<Value>,
}

/// 团队画布的视口属于当前成员，位置与缩放保存在本机
#[derive(Clone)]
pub struct MemberView(std::path::PathBuf);

impl MemberView {
    pub fn save(&self, viewport: Value) {
        let file = self.0.clone();
        crate::spawn(async move {
            if let Some(parent) = file.parent()
                && tokio::fs::create_dir_all(parent).await.is_ok()
            {
                let _ = tokio::fs::write(file, viewport.to_string()).await;
            }
        });
    }
}

impl Client {
    pub async fn canvas_snapshot(&self, client: &str, slug: &str, team: Option<&str>) -> Result<Snapshot, Error> {
        let slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
        let mut request = self.request(Method::GET, &format!("/api/canvas/projects/{slug}"))?.header("X-Canvas-Client", client);
        if let Some(key) = team {
            request = request.query(&[("team", key)]);
        }
        let mut snapshot: Snapshot = self.json(request).await?;
        let board = &mut snapshot.board;
        if let Some(tag) = board["memberTag"].as_str().filter(|s| !s.is_empty()) {
            let scope = format!("{}\n{}\n{}\n{}\n{}", self.site(), team.unwrap_or_default(), board["key"], tag, board["layoutVersion"]);
            let file = crate::paths::data_dir().join("canvas-views").join(format!("{:x}.json", Sha256::digest(scope)));
            board["viewport"] = tokio::fs::read(&file)
                .await
                .ok()
                .and_then(|v| serde_json::from_slice::<Value>(&v).ok())
                .filter(|v| v["x"].is_number() && v["y"].is_number() && v["scale"].as_f64().is_some_and(|s| s > 0.))
                .unwrap_or_default();
            snapshot.member_view = Some(MemberView(file));
        }
        Ok(snapshot)
    }

    pub async fn canvas_delta(&self, client: &str, board: &str, since: i64) -> Result<Delta, Error> {
        let path = format!("/api/canvas/boards/{board}/delta?since={since}");
        self.json(self.request(Method::GET, &path)?.header("X-Canvas-Client", client)).await
    }

    pub async fn canvas_write(&self, client: &str, method: Method, path: &str, body: &Value) -> Result<(u16, Value), Error> {
        let request = self.request(method, path)?.header("X-Canvas-Client", client);
        let request = if path == "/api/generations" {
            request.multipart(multipart::Form::new().text("payload", body.to_string()))
        } else if !body.is_null() {
            request.json(body)
        } else {
            request
        };
        let reply = self.exec(request).await?;
        let code = reply.status.as_u16();
        if !reply.is_success() {
            return Err(reply.failure());
        }
        if reply.headers.get("content-type").and_then(|h| h.to_str().ok()).is_some_and(|s| s.starts_with("text/event-stream")) {
            let text = String::from_utf8_lossy(&reply.body);
            let line = text.lines().rev().find_map(|s| s.strip_prefix("data:")).unwrap_or("{}");
            let mut event: Value = serde_json::from_str(line)?;
            if event["body"].is_null() {
                return Err(Error::Status {
                    status: event["status"].as_u64().unwrap_or(500) as u16,
                    message: event["message"].as_str().unwrap_or_default().to_owned(),
                });
            }
            return Ok((code, event["body"].take()));
        }
        Ok((code, reply.json()?))
    }
}
