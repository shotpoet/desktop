mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{
    Error,
    mcp::{self, Limits},
};

#[tokio::test]
async fn tokens_apps_and_limits() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/mcp/tokens") => Canned::ok(json!([{ "key": "t1", "name": "cli", "canvas": false, "createdAt": "2026-01-02T03:04:05Z", "lastUsedAt": null, "callLimit": null, "dailyLimit": 500, "used": 12 }])),
        ("POST", "/api/mcp/tokens") => Canned::json(201, json!({ "key": "t2", "name": "n", "canvas": false, "createdAt": "x", "lastUsedAt": null, "callLimit": null, "dailyLimit": null, "used": 0, "token": "sp_secret" })),
        ("GET", "/api/mcp/apps") => Canned::ok(json!([{ "key": "a1", "name": "app", "canvas": true, "createdAt": "x", "lastUsedAt": "y", "callLimit": 5, "dailyLimit": null, "used": 0, "host": "example.com" }])),
        ("PUT", "/api/mcp/grants/a1/limits") => Canned::ok(json!({ "callLimit": 10, "dailyLimit": null })),
        ("DELETE", "/api/mcp/tokens/gone") => Canned::json(404, json!({ "error": "not found" })),
        ("DELETE", "/api/mcp/apps/a1") => Canned::empty(204),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let tokens = client.mcp_tokens().await.unwrap();
    assert_eq!((tokens[0].daily_limit, tokens[0].call_limit, tokens[0].used), (Some(500), None, 12));

    let created = client.create_mcp_token("n", false).await.unwrap();
    assert_eq!(created.token, "sp_secret");
    assert_eq!(mock.last().json(), json!({ "name": "n" }));

    let apps = client.mcp_apps().await.unwrap();
    assert_eq!((apps[0].host.as_str(), apps[0].grant.canvas), ("example.com", true));

    let limits = client.set_mcp_limits("a1", Limits { call_limit: Some(10), daily_limit: None }).await.unwrap();
    assert_eq!(limits.call_limit, Some(10));
    assert_eq!(mock.last().json(), json!({ "callLimit": 10, "dailyLimit": null }));

    client.revoke_mcp_token("gone").await.unwrap();
    client.revoke_mcp_app("a1").await.unwrap();

    assert!(mcp::setup_prompt(&client, Some("abc")).contains("Bearer abc"));
    assert!(mcp::server_url(&client).ends_with("/mcp"));
}

#[tokio::test]
async fn limit_errors() {
    let mock = Mock::start(|_| Canned::json(400, json!({ "message": "limit out of range" }))).await;

    assert!(
        matches!(mock.client().set_mcp_limits("a", Limits::default()).await, Err(Error::Status { status: 400, message }) if message == "limit out of range")
    );
    assert!(matches!(mock.anonymous().mcp_tokens().await, Err(Error::Unauthorized)));
}
