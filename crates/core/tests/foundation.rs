//! 客户端基础能力：状态码映射、查询串与测试用模拟站点

mod common;

use common::{Canned, Mock};
use serde_json::{Value, json};
use shotpoet_core::api::{Error, with_query};

#[tokio::test]
async fn json_maps_failures() {
    let mock = Mock::start(|request| match request.route() {
        "/limited" => Canned::json(429, json!({ "message": "slow down" })).header("Retry-After", "7"),
        "/paid" => Canned::json(402, json!({ "error": "not enough credits" })),
        "/plain" => Canned::json(409, json!({ "error": "conflict" })),
        "/empty" => Canned::empty(204),
        _ => Canned::ok(json!({ "ok": true })),
    })
    .await;
    let client = mock.client();

    match client.get::<Value>("/limited").await {
        Err(Error::RateLimited { message, retry_after }) => assert_eq!((message.as_str(), retry_after), ("slow down", Some(7))),
        other => panic!("{other:?}"),
    }
    assert!(matches!(client.get::<Value>("/paid").await, Err(Error::PaymentRequired { message }) if message == "not enough credits"));
    assert!(matches!(client.get::<Value>("/plain").await, Err(Error::Status { status: 409, .. })));
    assert_eq!(client.get::<Value>("/empty").await.unwrap(), Value::Null);
    assert_eq!(client.get::<Value>("/x").await.unwrap()["ok"], true);
    assert_eq!(mock.last().header("cookie"), Some("sp_session=test-token"));
}

#[tokio::test]
async fn unauthorized_without_touching_the_session_file() {
    let mock = Mock::start(|_| Canned::empty(401)).await;
    let client = mock.client();

    assert!(matches!(client.get::<Value>("/api/x").await, Err(Error::Unauthorized)));
    assert!(!client.has_session());
    assert!(matches!(mock.anonymous().get::<Value>("/api/x").await, Err(Error::Unauthorized)));
}

#[test]
fn query_string() {
    assert_eq!(with_query("/a", &[("x", None)]), "/a");
    assert_eq!(with_query("/a", &[("x", Some("1 2".into())), ("y", Some("&".into()))]), "/a?x=1+2&y=%26");
}
