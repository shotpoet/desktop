//! 画布快照与协作增量共用游标及页面标识，保存冲突直接返回给编辑器

mod common;

use common::{Canned, Mock};
use reqwest::Method;
use serde_json::json;
use shotpoet_core::api::{Error, canvas::new_key};

#[tokio::test]
async fn edits_canvases_from_the_last_server_cursor() {
    let server = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/canvas/projects/night") if request.query("team").as_deref() == Some("studio") => Canned::ok(json!({
            "board":{"key":"board","layoutVersion":2,"mode":"free","memberTag":"artist","viewport":{"x":0,"y":0,"scale":0.9}},"project":{"name":"夜景"},
            "nodes":[{"key":"n","kind":"draft","draft":{"kind":"video","sound":true}}],"at":500,"groups":null,"frames":[]
        })),
        ("GET", "/api/canvas/boards/board/delta") if request.query("since").as_deref() == Some("500") => Canned::ok(json!({
            "name":"夜景","nodes":[],"removed":["n"],"total":0,"at":550,"mode":"free","groups":[],"frames":[]
        })),
        ("PATCH", "/api/canvas/boards/board/nodes") if request.json()["nodes"][0]["expectText"] == "dark" => {
            Canned::json(409, json!({"message":"changed"}))
        }
        ("POST", "/api/canvas/nodes/n/breakdown") => {
            Canned::bytes("text/event-stream", b": ping\n\ndata: {\"status\":200,\"body\":{\"key\":\"n\"}}\n\n")
        }
        _ => Canned::empty(404),
    })
    .await;
    let client = server.client();
    let id = new_key();
    let data = client.canvas_snapshot(&id, "night", Some("studio")).await.unwrap();
    assert!(data.member_view.is_some());
    assert!(data.board["viewport"].is_null());
    assert_eq!(data.content.nodes[0]["draft"]["sound"], true);
    let body = json!({"nodes":[{"key":"n","expectText":"dark","text":"light"}],"layoutVersion":2});
    let result = client.canvas_write(&id, Method::PATCH, "/api/canvas/boards/board/nodes", &body).await;
    assert!(matches!(result, Err(Error::Status { status: 409, .. })));
    let (_, script) = client.canvas_write(&id, Method::POST, "/api/canvas/nodes/n/breakdown", &json!({})).await.unwrap();
    assert_eq!(script["key"], "n");
    let next = client.canvas_delta(&id, "board", data.content.at).await.unwrap();
    assert_eq!(next.removed, ["n"]);
    assert_eq!(next.content.at, 550);
    for request in server.requests() {
        assert_eq!(request.header("x-canvas-client"), Some(id.as_str()));
    }
}
