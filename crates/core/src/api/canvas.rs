//! 画布快照、增量与写入。每个视图的请求和房间事件使用相同的客户端标识

use std::time::Duration;

use reqwest::{Method, multipart};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{Client, Error};
use crate::agent::nullable;

pub mod erase;
mod shared;
mod snapshot_writes;

pub const LAYOUT_VERSION: u8 = 2;

/// 修改请求等待响应的最长时间，超时按网络中断处理
const WRITE_LIMIT: Duration = Duration::from_secs(45);

/// 站点处理一次模型请求最长 270 秒，新建与请模型处理的请求按更长的时间等待，避免把处理中的请求当成失败
const TASK_LIMIT: Duration = Duration::from_secs(600);

#[derive(Deserialize)]
pub struct CreditUse {
    pub count: i64,
    pub credits: i64,
}

#[derive(Deserialize)]
pub struct BoardCredits {
    pub spent: i64,
    pub images: CreditUse,
    pub videos: CreditUse,
    pub audios: CreditUse,
    pub speech: CreditUse,
}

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
    /// 未提供增量游标的站点只支持完整快照
    #[serde(default)]
    pub at: i64,
    #[serde(default)]
    pub access: Option<String>,
    #[serde(default, rename = "signIn")]
    pub sign_in: bool,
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
    pub async fn canvas_credits(&self, board: &str) -> Result<BoardCredits, Error> {
        self.get(&format!("/api/canvas/boards/{board}/credits")).await
    }

    pub async fn canvas_snapshot(&self, client: &str, slug: &str, team: Option<&str>) -> Result<Snapshot, Error> {
        self.canvas_snapshot_for(client, slug, team, "").await
    }

    pub async fn canvas_snapshot_for(&self, client: &str, slug: &str, team: Option<&str>, member: &str) -> Result<Snapshot, Error> {
        if self.is_canvas_guest() {
            let request = self.request(Method::GET, "/api/canvas/board")?.header("X-Canvas-Client", client);
            return self.json(request.timeout(Duration::from_secs(45))).await;
        }
        let slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
        let mut request = self.request(Method::GET, &format!("/api/canvas/projects/{slug}"))?.header("X-Canvas-Client", client);
        if let Some(key) = team {
            request = request.query(&[("team", key)]);
        }
        let mut snapshot: Snapshot = self.json(request.timeout(Duration::from_secs(45))).await?;
        let board = &mut snapshot.board;
        let tag = board["memberTag"].as_str().filter(|s| !s.is_empty()).or_else(|| team.map(|_| member));
        if let Some(tag) = tag {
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
        self.json(self.request(Method::GET, &path)?.header("X-Canvas-Client", client).timeout(Duration::from_secs(25))).await
    }

    pub async fn canvas_write(&self, client: &str, method: Method, path: &str, body: &Value) -> Result<(u16, Value), Error> {
        if path == "/api/generations" {
            return self.canvas_generate(client, body, &[]).await;
        }
        let limit = if method == Method::POST { TASK_LIMIT } else { WRITE_LIMIT };
        self.canvas_write_within(limit, client, method, path, body).await
    }

    /// 新建节点，与修改请求使用同一时限，调用方须能在回执不明时核对结果
    pub async fn canvas_create(&self, client: &str, path: &str, body: &Value) -> Result<(u16, Value), Error> {
        self.canvas_write_within(WRITE_LIMIT, client, Method::POST, path, body).await
    }

    async fn canvas_write_within(
        &self,
        limit: Duration,
        client: &str,
        method: Method,
        path: &str,
        body: &Value,
    ) -> Result<(u16, Value), Error> {
        let request = self.request(method, path)?.header("X-Canvas-Client", client).timeout(limit);
        self.canvas_reply(if body.is_null() { request } else { request.json(body) }).await
    }

    /// 发起生成，请求以序号引用随附的文件
    pub async fn canvas_generate(&self, client: &str, body: &Value, files: &[super::library::UploadFile]) -> Result<(u16, Value), Error> {
        let mut form = multipart::Form::new().text("payload", body.to_string());
        for file in files {
            form = form.part("uploads", file.part(None).await?);
        }
        let request = self.request(Method::POST, "/api/generations")?.header("X-Canvas-Client", client).timeout(TASK_LIMIT);
        self.canvas_reply(request.multipart(form)).await
    }

    async fn canvas_reply(&self, request: reqwest::RequestBuilder) -> Result<(u16, Value), Error> {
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

    /// 局部重绘、擦除与扩图。底图可选，蒙版放在附件的最后一项
    pub async fn canvas_refine(&self, body: &Value, files: &[super::library::UploadFile]) -> Result<Value, Error> {
        let mut form = multipart::Form::new().text("payload", body.to_string());
        for file in files {
            form = form.part("uploads", file.part(None).await?);
        }
        self.post_form("/api/refinements", form).await
    }

    /// 画布成片不超过 90 MiB 时直接随时间线上传，更大的成片每 32 MiB 一段，按原顺序提交分段标识
    pub async fn upload_canvas_export(
        &self,
        edit: &str,
        video: Vec<u8>,
        timeline: &shotpoet_editor::Timeline,
    ) -> Result<super::library::Upload, Error> {
        const WHOLE_LIMIT: usize = 90 * 1024 * 1024;
        const PART_SIZE: usize = 32 * 1024 * 1024;
        #[derive(Deserialize)]
        struct UploadedPart {
            part: String,
        }

        let mut form = multipart::Form::new().text("timeline", serde_json::to_string(timeline)?);
        if video.len() <= WHOLE_LIMIT {
            form = form.part("file", multipart::Part::bytes(video).file_name("export.mp4").mime_str("video/mp4")?);
        } else {
            let mut remaining = bytes::Bytes::from(video);
            while !remaining.is_empty() {
                let len = remaining.len().min(PART_SIZE);
                let part = multipart::Part::stream_with_length(remaining.split_to(len), len as u64).file_name("part");
                let reply: UploadedPart = self.post_form("/api/uploads/parts", multipart::Form::new().part("file", part)).await?;
                form = form.text("part", reply.part);
            }
        }
        self.post_form(&format!("/api/canvas/edits/{edit}/exports"), form).await
    }
}
