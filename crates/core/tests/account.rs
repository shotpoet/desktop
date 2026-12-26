//! 账户资料与登录设备接口

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{
    Error,
    account::{Device, ProfileChange},
    library::UploadFile,
};

fn session_json() -> serde_json::Value {
    json!({
        "email": "ada@example.com", "name": "", "avatar": "av_1", "role": "user", "credits": 120, "newsletter": true,
        "connections": { "google": "ada@gmail.com" }, "creator": false, "features": null,
        "restrictedCredits": 20, "freeCreditsByCategory": { "cat1": 20 }, "dailyBonus": 5,
        "workspace": { "key": "t1", "name": "Team", "role": "member", "dir": "d", "credits": 900, "cap": null, "used": 3 }
    })
}

#[tokio::test]
async fn reads_the_profile() {
    let mock = Mock::start(|_| Canned::ok(session_json())).await;
    let profile = mock.client().profile().await.unwrap();

    assert_eq!(profile.display_name(), "ada");
    assert_eq!(profile.avatar_path().as_deref(), Some("/api/files/av_1"));
    assert!(profile.features.is_empty());
    assert_eq!(profile.connections["google"], "ada@gmail.com");
    assert_eq!(profile.free_credits_by_category["cat1"], 20);
    assert_eq!(profile.daily_bonus, 5);
    let workspace = profile.workspace.clone().unwrap();
    assert_eq!((workspace.cap, workspace.used), (None, 3));
    assert!(!profile.is_staff());
}

#[tokio::test]
async fn switches_between_team_and_personal_workspaces() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/teams") => Canned::ok(json!([{ "key": "t1", "name": "Team", "role": "member" }])),
        ("PUT", "/api/workspace") if request.json()["team"] == "removed" => Canned::empty(403),
        ("PUT", "/api/workspace") => Canned::empty(204),
        _ => Canned::empty(404),
    })
    .await;
    let old = mock.client();
    let teams = old.teams().await.unwrap();
    assert_eq!(teams[0].name, "Team");

    let client = old.transfer_session();
    assert!(matches!(old.teams().await, Err(Error::Unauthorized)));
    client.switch_workspace(&teams[0].key).await.unwrap();
    assert_eq!(mock.last().header("cookie"), Some("sp_session=test-token"));
    assert_eq!(mock.last().json(), json!({ "team": "t1" }));
    assert!(matches!(client.switch_workspace("removed").await, Err(Error::Status { status: 403, .. })));
    client.switch_workspace("").await.unwrap();
    assert_eq!(mock.last().json(), json!({ "team": "" }));
}

#[tokio::test]
async fn updates_the_profile_with_the_old_request_bodies() {
    let mock = Mock::start(|request| match request.route() {
        "/api/account/avatar" if !request.has_field("avatar") => Canned::json(400, json!({ "message": "Choose an image" })),
        _ => Canned::ok(json!({ "email": "ada@example.com", "name": "Ada", "avatar": "", "role": "user", "credits": 1, "newsletter": false, "connections": null, "creator": false })),
    })
    .await;
    let client = mock.client();

    let profile = client.update_profile(&ProfileChange { name: Some("Ada".into()), language: None }).await.unwrap();
    assert_eq!(profile.name, "Ada");
    assert!(profile.connections.is_empty());
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("PATCH", "/api/account"));
    assert_eq!(request.json(), json!({ "name": "Ada" }));

    client.update_profile(&ProfileChange { name: None, language: Some("zh".into()) }).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "language": "zh" }));

    client.set_newsletter(true).await.unwrap();
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("PUT", "/api/account/newsletter"));
    assert_eq!(request.json(), json!({ "subscribed": true }));

    client.upload_avatar(&UploadFile::bytes("me.jpg", vec![1, 2, 3])).await.unwrap();
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("PUT", "/api/account/avatar"));
    assert!(request.has_field("avatar"));

    client.unlink_connection("google").await.unwrap();
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("DELETE", "/api/account/connections/google"));
}

#[tokio::test]
async fn avatar_rejection_is_a_status_error() {
    let mock = Mock::start(|_| Canned::json(413, json!({ "message": "Use an image under 10 MB" }))).await;

    assert!(matches!(mock.client().upload_avatar(&UploadFile::bytes("me.jpg", vec![0])).await, Err(Error::Status { status: 413, .. })));
}

#[tokio::test]
async fn lists_and_removes_devices() {
    let mock = Mock::start(|request| match request.method.as_str() {
        "GET" => Canned::ok(json!([
            { "key": "d1", "mobile": false, "system": "macOS", "browser": "Safari", "ip": "1.2.3.4", "current": true, "online": true },
            { "key": "d2", "mobile": true, "system": "iOS", "browser": "Safari", "ip": "5.6.7.8", "current": false, "online": false }
        ])),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let devices: Vec<Device> = client.devices().await.unwrap();
    assert!(devices[0].current && devices[1].mobile);

    client.remove_device(&devices[1]).await.unwrap();
    assert_eq!(mock.last().path, "/api/devices/d2");
    assert!(client.has_session());

    client.remove_device(&devices[0]).await.unwrap();
    assert!(!client.has_session());
}

#[tokio::test]
async fn removing_all_devices_clears_the_session() {
    let mock = Mock::start(|_| Canned::empty(204)).await;
    let client = mock.client();

    client.remove_all_devices().await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().path.as_str()), ("DELETE", "/api/devices"));
    assert!(!client.has_session());
}
