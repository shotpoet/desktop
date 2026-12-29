//! 画布实时协作、评论与分享链接

use std::{sync::Arc, time::Duration};

use reqwest::{Method, RequestBuilder};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::mpsc;

use super::{Client, Error};

/// 同一页面的事件订阅、位置、评论与分享请求使用同一个客户端标识
#[derive(Clone)]
pub struct Room {
    client: Arc<Client>,
    path: String,
    key: String,
}

#[derive(Deserialize, Debug)]
pub struct Peer {
    pub user: String,
    pub name: String,
    pub x: Option<f32>,
    pub y: Option<f32>,
    #[serde(default, deserialize_with = "crate::agent::nullable")]
    pub nodes: Vec<String>,
    pub view: Option<RoomView>,
}

/// 画布坐标中的可见范围，`x` 和 `y` 为视口中心
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct RoomView {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Signal {
    Change,
    Comments,
    Join {
        client: String,
        presence: Peer,
    },
    Presence {
        client: String,
        presence: Peer,
    },
    Leave {
        client: String,
    },
    Sync,
    Workspace,
    #[serde(skip)]
    Connected,
    #[serde(skip)]
    Disconnected,
    #[serde(skip)]
    SessionExpired,
    #[serde(skip)]
    Denied,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Spot {
    /// 附着节点时为节点内的比例，否则为画布坐标
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    pub x: f32,
    pub y: f32,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub key: String,
    #[serde(flatten)]
    pub spot: Spot,
    pub text: String,
    pub author: String,
    pub mine: bool,
    #[serde(default)]
    pub deletable: bool,
    pub resolved: bool,
    pub created_at: i64,
    #[serde(default, deserialize_with = "crate::agent::nullable")]
    pub replies: Vec<Comment>,
}

#[derive(Clone, PartialEq)]
pub enum Discussion {
    Post(Spot, String),
    Reply(String, String),
    Edit(String, String),
    Move(String, Spot),
    Resolve(String, bool),
    Delete(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    View,
    Edit,
}

#[derive(Deserialize)]
pub struct Share {
    pub token: String,
    pub access: Access,
}

#[derive(Clone, Copy)]
pub enum Link {
    Read,
    Save(Access),
    Revoke,
}

impl Room {
    pub fn new(client: Arc<Client>, board: &str, key: &str) -> Self {
        Self { client, path: format!("/api/canvas/boards/{board}"), key: key.to_owned() }
    }

    fn request(&self, method: Method, endpoint: &str) -> Result<RequestBuilder, Error> {
        let path = format!("{}/{endpoint}", self.path);
        Ok(self.client.request(method, &path)?.header("X-Canvas-Client", &self.key))
    }

    /// 订阅服务端事件，接收端释放时关闭连接
    pub fn events(&self) -> mpsc::Receiver<Signal> {
        let (sender, receiver) = mpsc::channel(256);
        let room = self.clone();
        crate::spawn(async move {
            tokio::select! {
                _ = sender.closed() => {},
                _ = async {
                    loop {
                        let delay = match room.listen(&sender).await {
                            Ok(()) => 2,
                            Err(Error::Unauthorized) => {
                                let _ = sender.send(Signal::SessionExpired).await;
                                break;
                            }
                            Err(Error::Status { status: 403 | 404, .. }) => {
                                let _ = sender.send(Signal::Denied).await;
                                break;
                            }
                            Err(Error::RateLimited { retry_after, .. }) => retry_after.unwrap_or(60).max(1),
                            Err(_) => 5,
                        };
                        if sender.send(Signal::Disconnected).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_secs(delay)).await;
                    }
                } => {}
            }
        });
        receiver
    }

    async fn listen(&self, sender: &mpsc::Sender<Signal>) -> Result<(), Error> {
        let request = self.request(Method::GET, "live")?.query(&[("client", &self.key)]).header("Accept", "text/event-stream");
        let Ok(response) = tokio::time::timeout(Duration::from_secs(20), self.client.send(request)).await else { return Ok(()) };
        let mut response = response?;
        if !response.status().is_success() {
            let status = response.status();
            let headers = response.headers().clone();
            let body = if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
                tokio::time::timeout(Duration::from_secs(5), response.bytes()).await.ok().and_then(Result::ok).unwrap_or_default().to_vec()
            } else {
                Vec::new()
            };
            let reply = super::Reply { status, headers, body };
            return Err(reply.failure());
        }
        let content_type = response.headers().get(reqwest::header::CONTENT_TYPE).and_then(|value| value.to_str().ok());
        if !content_type
            .is_some_and(|value| value.split(';').next().is_some_and(|mime| mime.trim().eq_ignore_ascii_case("text/event-stream")))
        {
            return Err(Error::Server("expected an event stream".to_owned()));
        }

        if sender.send(Signal::Connected).await.is_err() {
            return Ok(());
        }

        // 站点每隔 15 秒发送心跳，每条消息占一行，网络分块可能在任意字节截断
        let mut line = Vec::new();
        while let Ok(chunk) = tokio::time::timeout(Duration::from_secs(45), response.chunk()).await {
            let Some(bytes) = chunk? else { break };
            for part in bytes.split_inclusive(|&byte| byte == b'\n') {
                line.extend_from_slice(part);
                if line.len() > 64 * 1024 {
                    return Ok(());
                }
                if line.ends_with(b"\n") {
                    if let Some(message) = line.strip_prefix(b"data:")
                        && sender.send(serde_json::from_slice(message)?).await.is_err()
                    {
                        return Ok(());
                    }
                    line.clear();
                }
            }
        }
        Ok(())
    }

    pub async fn presence(&self, point: Option<(f32, f32)>, nodes: &[String]) -> Result<(), Error> {
        self.presence_with_view(point, nodes, None).await
    }

    pub async fn presence_with_view(&self, point: Option<(f32, f32)>, nodes: &[String], view: Option<RoomView>) -> Result<(), Error> {
        let mut body = json!({"client": self.key, "nodes": &nodes[nodes.len().saturating_sub(20)..]});
        if let Some((x, y)) = point {
            body["x"] = json!(x.round());
            body["y"] = json!(y.round());
        }
        if let Some(view) = view {
            body["view"] = json!(view);
        }
        let request = self.request(Method::POST, "presence")?.timeout(Duration::from_secs(5)).json(&body);
        self.client.json(request).await
    }

    pub async fn comments(&self) -> Result<Vec<Comment>, Error> {
        self.client.json(self.request(Method::GET, "comments")?.timeout(Duration::from_secs(20))).await
    }

    pub async fn discuss(&self, action: Discussion) -> Result<(), Error> {
        let creates = matches!(action, Discussion::Post(..) | Discussion::Reply(..));
        let one = |method: Method, key: String| -> Result<RequestBuilder, Error> {
            Ok(self.client.request(method, &format!("/api/canvas/comments/{key}"))?.header("X-Canvas-Client", &self.key))
        };
        let request = match action {
            Discussion::Post(spot, text) => {
                let mut body = json!(spot);
                body["text"] = json!(text);
                self.request(Method::POST, "comments")?.json(&body)
            }
            Discussion::Reply(parent, text) => self.request(Method::POST, "comments")?.json(&json!({"parent": parent, "text": text})),
            Discussion::Edit(key, text) => one(Method::PATCH, key)?.json(&json!({"text":text})),
            Discussion::Move(key, spot) => one(Method::PATCH, key)?.json(&json!({"node":spot.node,"x":spot.x,"y":spot.y})),
            Discussion::Resolve(key, resolved) => one(Method::PATCH, key)?.json(&json!({"resolved": resolved})),
            Discussion::Delete(key) => one(Method::DELETE, key)?,
        };
        let request = request.timeout(Duration::from_secs(30));
        if creates {
            #[derive(Deserialize)]
            struct Created {
                key: String,
            }
            if self.client.json::<Created>(request).await?.key.trim().is_empty() {
                return Err(Error::Server(String::new()));
            }
        } else {
            self.client.json::<serde::de::IgnoredAny>(request).await?;
        }
        Ok(())
    }

    pub async fn link(&self, action: Link) -> Result<Option<Share>, Error> {
        let request = match action {
            Link::Read => self.request(Method::GET, "share")?,
            Link::Save(access) => self.request(Method::PUT, "share")?.json(&json!({"access": access})),
            Link::Revoke => self.request(Method::DELETE, "share")?,
        };
        self.client.json(request.timeout(Duration::from_secs(20))).await
    }
}
