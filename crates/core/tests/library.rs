//! 资源库接口：上传、收藏、删除、合集与公开链接

mod common;

use std::sync::{Arc, Mutex};

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{
    Error,
    library::{CollectionSave, MediaKind, UploadFile},
};

fn upload_json() -> serde_json::Value {
    json!({
        "title": "cat.png", "kind": "image", "createdAt": "2026-05-01T08:00:00Z",
        "output": { "id": "up_1", "kind": "image", "favorite": false, "status": "succeeded", "image": "/api/files/a.webp", "file": "/api/files/a.png", "width": 640, "height": 480, "refundedCredits": 0, "credits": 0, "storageBytes": 1234 }
    })
}

#[tokio::test]
async fn lists_uploads_and_collections() {
    let mock = Mock::start(|request| match request.route() {
        "/api/uploads" => Canned::ok(json!([upload_json()])),
        "/api/collections" => Canned::ok(json!([{ "key": "c1", "slug": "trip", "name": "Trip", "updatedAt": "2026-05-01T08:00:00Z", "names": null }, { "key": "c2", "slug": "x", "name": "X", "updatedAt": "", "names": ["up_1"] }])),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let uploads = client.uploads().await.unwrap();
    assert_eq!(uploads[0].output.id, "up_1");
    assert_eq!(uploads[0].kind, MediaKind::Image);
    assert_eq!(uploads[0].output.storage_bytes, 1234);
    assert!(uploads[0].output.video.is_none());

    let collections = client.collections().await.unwrap();
    assert!(collections[0].names.is_empty());
    assert_eq!(collections[1].names, ["up_1"]);
}

#[tokio::test]
async fn uploads_with_progress() {
    let mock = Mock::start(|_| Canned::json(201, upload_json())).await;
    let client = mock.client();
    let data = vec![7u8; 150_000];
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();

    let upload = client
        .upload_with_progress(&UploadFile::bytes("cat.png", data), move |sent, total| log.lock().unwrap().push((sent, total)))
        .await
        .unwrap();
    assert_eq!(upload.output.id, "up_1");

    let seen = seen.lock().unwrap();
    assert_eq!(*seen.last().unwrap(), (150_000, 150_000));
    assert!(seen.len() >= 3);

    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("POST", "/api/uploads"));
    assert!(request.has_field("file"));
    assert!(request.text().contains("filename=\"cat.png\""));
    assert!(request.text().contains("Content-Type: image/png"));
}

#[tokio::test]
async fn uploads_a_local_path_and_reports_failure() {
    let mock = Mock::start(|_| Canned::json(413, json!({ "message": "Upload one file under 100 MB" }))).await;
    let path = std::env::temp_dir().join(format!("shotpoet-upload-{}.mp4", std::process::id()));
    std::fs::write(&path, b"video").unwrap();

    let result = mock.client().upload(&UploadFile::path(&path)).await;
    std::fs::remove_file(&path).ok();

    assert!(matches!(result, Err(Error::Status { status: 413, ref message }) if message.contains("100 MB")));
    assert!(mock.last().text().contains("video/mp4"));

    assert!(mock.client().upload(&UploadFile::path("/nonexistent/file.png")).await.is_err());
}

#[tokio::test]
async fn favorite_delete_and_collections_requests() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("POST", "/api/collections") | ("PATCH", "/api/collections/c1") => {
            Canned::ok(json!({ "key": "c1", "slug": "trip", "name": "Trip", "updatedAt": "2026-05-01T08:00:00Z" }))
        }
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    client.set_favorite("up 1", true).await.unwrap();
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("PUT", "/api/assets/up%201/favorite"));
    assert_eq!(request.json(), json!({ "favorite": true }));

    client.delete_assets(&["a".into(), "b".into()]).await.unwrap();
    let request = mock.last();
    assert_eq!((request.method.as_str(), request.path.as_str()), ("DELETE", "/api/assets"));
    assert_eq!(request.json(), json!({ "names": ["a", "b"] }));

    let created = client
        .create_collection(&CollectionSave { name: Some("Trip".into()), names: Some(vec!["a".into()]), remove: false })
        .await
        .unwrap();
    assert_eq!(created.slug, "trip");
    assert_eq!(mock.last().json(), json!({ "name": "Trip", "names": ["a"] }));

    client.update_collection("c1", &CollectionSave { names: Some(vec!["a".into()]), remove: true, ..Default::default() }).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "names": ["a"], "remove": true }));

    client.delete_collection("c1").await.unwrap();
    assert_eq!(mock.last().method, "DELETE");
}

#[tokio::test]
async fn share_links() {
    let mock = Mock::start(|request| match request.method.as_str() {
        "GET" => Canned::ok(json!(null)),
        "POST" => Canned::ok(json!({ "token": "tok", "createdAt": "2026-05-01T08:00:00Z", "allowDownload": true, "hasOriginal": true })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    assert!(client.share_link("up_1").await.unwrap().is_none());
    let link = client.create_share("up_1", Some(true)).await.unwrap().unwrap();
    assert_eq!(link.token, "tok");
    assert_eq!(mock.last().json(), json!({ "allowDownload": true }));
    client.revoke_share("up_1").await.unwrap();
}

#[tokio::test]
async fn lists_recent_generations_for_the_picker() {
    let mock = Mock::start(|request| match request.route() {
        "/api/generations" => Canned::ok(json!([
            { "key": "g1", "kind": "image", "title": "Night", "createdAt": "2026-12-18T08:00:00Z", "outputs": [{ "id": "o1", "kind": "image", "status": "succeeded", "image": "/api/files/a", "file": "/api/files/a" }] },
            { "key": "g2", "kind": "video", "title": "", "createdAt": "2026-12-17T08:00:00Z", "duration": 5, "outputs": null }
        ])),
        _ => Canned::json(404, json!({})),
    })
    .await;

    let generations = mock.client().library_generations(60).await.unwrap();

    assert_eq!(generations.len(), 2);
    assert_eq!(generations[0].outputs[0].file.as_deref(), Some("/api/files/a"));
    assert_eq!((generations[1].kind, generations[1].duration, generations[1].outputs.len()), (MediaKind::Video, 5, 0));
    assert_eq!(mock.last().path, "/api/generations?limit=60");
}
