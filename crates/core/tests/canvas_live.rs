//! 画布协作事件和写入共用同一登录会话与客户端标识

mod common;

use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::canvas_live::{Access, Discussion, Link, Room, Signal, Spot};

#[tokio::test]
async fn joins_canvas_and_shares_selected_nodes() {
    let mock = Mock::start(|request| match request.route() {
        "/api/canvas/boards/board1/live" => Canned::bytes(
            "text/event-stream",
            concat!(
                "retry: 2000\n\n: alive\n\n",
                "data: {\"kind\":\"join\",\"client\":\"other\",\"presence\":{\"user\":\"user2\",\"name\":\"林青\"}}\r\n\r\n",
                "data: {\"kind\":\"change\"}\n\n",
                "data: {\"kind\":\"comments\"}\n\n",
                "data: {\"kind\":\"workspace\"}\n\n",
                "data: {\"kind\":\"sync\"}\n\n",
                "data: {\"kind\":\"leave\",\"client\":\"other\"}\n\n"
            )
            .as_bytes(),
        ),
        "/api/canvas/boards/board1/presence" => Canned::empty(204),
        _ => Canned::empty(404),
    })
    .await;
    let room = Room::new(Arc::new(mock.client()), "board1", "viewer");
    let mut events = room.events();
    tokio::time::timeout(Duration::from_secs(3), async {
        assert!(matches!(events.recv().await, Some(Signal::Connected)));
        assert!(matches!(events.recv().await, Some(Signal::Join { presence, .. }) if presence.name=="林青" && presence.nodes.is_empty()));
        assert!(matches!(events.recv().await, Some(Signal::Change)));
        assert!(matches!(events.recv().await, Some(Signal::Comments)));
        assert!(matches!(events.recv().await, Some(Signal::Workspace)));
        assert!(matches!(events.recv().await, Some(Signal::Sync)));
        assert!(matches!(events.recv().await, Some(Signal::Leave { client }) if client=="other"));
        assert!(matches!(events.recv().await, Some(Signal::Connected)));
    })
    .await
    .unwrap();
    drop(events);
    assert_eq!(mock.last().query("client").as_deref(), Some("viewer"));
    let nodes: Vec<_> = (0..22).map(|i| format!("node{i}")).collect();
    room.presence(Some((2.6, -7.2)), &nodes).await.unwrap();
    assert_eq!(mock.last().json(), json!({"x":3.0,"y":-7.0,"client":"viewer","nodes":nodes[2..]}));
    assert!(
        mock.requests()
            .iter()
            .all(|req| req.header("x-canvas-client") == Some("viewer") && req.header("cookie") == Some("sp_session=test-token"))
    );
}

#[tokio::test]
async fn reports_disconnection_only_after_quiet_reconnects_fail() {
    let visits = AtomicUsize::new(0);
    let mock = Mock::start(move |_| match visits.fetch_add(1, Ordering::Relaxed) {
        0 => Canned::bytes("text/event-stream", b"retry: 2000\n\n"),
        _ => Canned::empty(503),
    })
    .await;
    let mut events = Room::new(Arc::new(mock.client()), "board1", "viewer").events();
    assert!(matches!(events.recv().await, Some(Signal::Connected)));
    let lost = Instant::now();
    let signal = tokio::time::timeout(Duration::from_secs(8), events.recv()).await.unwrap();
    assert!(matches!(signal, Some(Signal::Disconnected)));
    assert!(lost.elapsed() >= Duration::from_millis(4900));
    assert!(mock.requests().len() >= 3);
}

#[tokio::test]
async fn comments_and_share_links_use_board_and_comment_keys() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("POST", "/api/canvas/boards/board1/comments") => Canned::json(201, json!({"key":"a"})),
        ("PATCH", "/api/canvas/comments/a") | ("DELETE", "/api/canvas/boards/board1/share") => Canned::empty(204),
        ("PUT", "/api/canvas/boards/board1/share") => Canned::ok(json!({"token":"abc","access":request.json()["access"]})),
        _ => Canned::empty(404),
    })
    .await;
    let room = Room::new(Arc::new(mock.client()), "board1", "viewer");
    room.discuss(Discussion::Post(Spot { node: "node1".into(), x: 0.5, y: 0.25 }, "好".into())).await.unwrap();
    assert_eq!(mock.last().json(), json!({"node":"node1","x":0.5,"y":0.25,"text":"好"}));
    room.discuss(Discussion::Reply("a".into(), "收到".into())).await.unwrap();
    assert_eq!(mock.last().json(), json!({"parent":"a","text":"收到"}));
    room.discuss(Discussion::Move("a".into(), Spot { node: String::new(), x: 12., y: -20. })).await.unwrap();
    assert_eq!(mock.last().json(), json!({"node":"","x":12.0,"y":-20.0}));
    room.discuss(Discussion::Resolve("a".into(), true)).await.unwrap();
    assert_eq!(mock.last().json(), json!({"resolved":true}));
    let share = room.link(Link::Save(Access::Edit)).await.unwrap().unwrap();
    assert_eq!(share.access, Access::Edit);
    assert!(room.link(Link::Revoke).await.unwrap().is_none());
}
