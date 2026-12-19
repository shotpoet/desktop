//! Agent 工作台：项目、剧本、分集、镜头与资产的解析与请求体

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::{
    agent::{
        AssetCancel, AssetPatch, EpisodeSettings, MediaSource, ProjectPatch, ScriptEpisodePatch, ScriptPatch, ScriptSpec, ShotContentPatch,
        ShotSettings,
    },
    api::Error,
};

fn workspace() -> serde_json::Value {
    json!({
        "project": {
            "key": "p1", "name": "Demo", "ratio": "16:9", "resolution": "1080p", "imageModel": "img", "videoModel": "auto", "style": "", "assets": 2,
            "covers": null, "updatedAt": "2026-01-02T03:04:05Z", "scriptVersion": 3, "scriptConfirmedVersion": 2, "version": 41,
            "scriptEdited": null, "storyboardStale": true, "segmentLocked": true, "ownChannel": false
        },
        "script": { "body": "# t", "spec": { "ratio": "16:9", "resolution": "1080p" }, "worldview": "w" },
        "episodes": [{ "key": "e1", "number": 1, "title": "One", "synopsis": "s", "screenplay": "", "screenplayStats": { "scenes": 2, "lines": 5, "beats": 1, "seconds": 12.5 }, "targetSeconds": 30, "ratio": null, "resolution": "720p" }],
        "shots": [{ "key": "s1", "episode": "e1", "number": 1, "name": "", "seconds": 5, "prompt": "p", "assets": null, "scene": "1", "videoModel": "m", "status": "planned", "media": [{ "key": "m1", "kind": "video", "number": 1, "prompt": "p", "adopted": true, "status": "ready" }], "videoFailure": "boom" }],
        "assets": [{ "key": "a1", "kind": "character", "name": "A", "description": "", "tags": null, "style": "", "medium": "", "layout": "", "current": 1, "versions": [{ "key": "v1", "number": 1, "prompt": "x", "source": "agent", "status": "ready", "createdAt": "2026-01-01T00:00:00Z" }] }],
        "generations": null, "uploads": null, "edits": null, "cuts": null, "exports": null, "sessions": null,
        "notes": [{ "key": "n1", "doc": "script", "quote": "q", "note": "hi", "createdAt": "2026-01-01T00:00:00Z" }],
        "credits": 120, "memberLeft": null
    })
}

#[tokio::test]
async fn parses_the_workspace_with_the_full_fields() {
    let mock = Mock::start(|_| Canned::ok(workspace())).await;
    let board = mock.client().workspace("p1").await.unwrap();

    assert_eq!(board.project.video_model, "auto");
    assert!(board.project.segment_locked && board.project.script_edited.is_empty() && board.project.covers.is_empty());
    assert_eq!(board.script.unwrap().spec.resolution, "1080p");
    let episode = &board.episodes[0];
    assert_eq!((episode.target_seconds, episode.ratio.as_deref(), episode.resolution.as_deref()), (30, None, Some("720p")));
    assert_eq!(episode.screenplay_stats.as_ref().unwrap().scenes, 2);
    let shot = &board.shots[0];
    assert!(shot.assets.is_empty() && shot.media[0].adopted);
    assert_eq!((shot.video_model.as_deref(), shot.video_failure.as_deref(), shot.resolution.as_deref()), (Some("m"), Some("boom"), None));
    assert_eq!(board.assets[0].versions[0].source, "agent");
    assert_eq!(board.notes[0].note, "hi");
    assert_eq!((board.credits, board.member_left), (120, None));
}

#[tokio::test]
async fn project_requests() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/agent/projects") => Canned::ok(json!([{ "key": "p1", "name": "Demo", "ratio": "16:9", "resolution": "1080p", "imageModel": "i", "videoModel": "v", "style": "anime", "assets": 0, "covers": [{ "id": "o1", "kind": "image", "status": "succeeded", "image": "/f/o1" }], "updatedAt": "t" }])),
        ("GET", "/api/agent/projects/p1/version") => Canned::ok(json!({ "version": 9, "credits": 77, "memberLeft": 5 })),
        ("PATCH", _) => Canned::ok(json!({ "key": "p1", "name": "New", "ratio": "9:16", "resolution": "720p", "imageModel": "", "videoModel": "", "style": "", "assets": 0, "covers": null, "updatedAt": "t" })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let projects = client.projects().await.unwrap();
    assert_eq!((projects[0].style.as_str(), projects[0].covers[0].id.as_str()), ("anime", "o1"));

    let state = client.project_state("p1").await.unwrap();
    assert_eq!((state.version, state.credits, state.member_left), (9, 77, Some(5)));
    assert_eq!(client.project_version("p1").await.unwrap(), 9);

    let patch = ProjectPatch { name: Some("New".into()), style: Some(String::new()), segment_locked: Some(false), ..Default::default() };
    assert_eq!(client.update_project("p1", &patch).await.unwrap().name, "New");
    assert_eq!(mock.last().json(), json!({ "name": "New", "style": "", "segmentLocked": false }));

    client.delete_project("p1").await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().path.as_str()), ("DELETE", "/api/agent/projects/p1"));
}

#[tokio::test]
async fn script_requests() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/projects/p1/script" => Canned::ok(json!({ "version": 4, "merged": true })),
        "/api/agent/projects/p1/script/confirm" => Canned::ok(json!({ "version": 4 })),
        "/api/agent/projects/p1/script/versions" => Canned::ok(json!([{ "number": 4, "author": "agent", "edited": null, "createdAt": "t" }])),
        "/api/agent/projects/p1/script/versions/4" => Canned::ok(json!({
            "number": 4, "author": "user", "edited": ["overview.synopsis"], "createdAt": "t",
            "document": { "body": "b", "spec": { "ratio": "16:9", "resolution": "1080p" }, "worldview": "" },
            "episodes": [{ "number": 1, "key": "e1", "title": "T", "synopsis": "S" }],
            "shots": { "1": [{ "key": "s1", "number": 1, "name": "", "shotSize": "wide", "camera": "", "seconds": 4, "action": "", "dialogue": "", "assets": null }] }
        })),
        "/api/agent/projects/p1/script/versions/3/restore" => Canned::json(409, json!({ "error": "The segment has an adopted video" })),
        "/api/agent/projects/p1/script/versions/2/restore" => Canned::ok(json!({ "version": 5 })),
        "/api/agent/projects/p1/episodes" | "/api/agent/projects/p1/episodes/insert" => Canned::json(201, json!({ "key": "e2", "number": 2, "title": "", "synopsis": "", "screenplay": "", "screenplayStats": null, "targetSeconds": 0, "ratio": null, "resolution": null })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let patch = ScriptPatch {
        body: Some("b".into()),
        spec: Some(ScriptSpec { ratio: "16:9".into(), resolution: "720p".into() }),
        episodes: Some(vec![ScriptEpisodePatch { key: Some("e1".into()), title: Some("T".into()), ..Default::default() }]),
        shots: Some([("s1".to_owned(), ShotContentPatch { seconds: Some(6.0), ..Default::default() })].into()),
        ..Default::default()
    };
    let saved = client.save_script("p1", &patch).await.unwrap();
    assert_eq!((saved.version, saved.merged), (4, true));
    let request = mock.last();
    assert_eq!(request.method, "PUT");
    assert_eq!(
        request.json(),
        json!({ "body": "b", "spec": { "ratio": "16:9", "resolution": "720p" }, "episodes": [{ "key": "e1", "title": "T" }], "shots": { "s1": { "seconds": 6.0 } } })
    );

    assert_eq!(client.confirm_script("p1").await.unwrap(), 4);
    assert_eq!(client.script_versions("p1").await.unwrap()[0].edited.len(), 0);

    let detail = client.script_version("p1", 4).await.unwrap();
    assert_eq!(detail.shots.unwrap()["1"][0].shot_size, "wide");
    assert_eq!(detail.episodes[0].title, "T");

    assert_eq!(client.restore_script("p1", 2).await.unwrap(), 5);
    match client.restore_script("p1", 3).await {
        Err(Error::Status { status: 409, message }) => assert!(message.contains("adopted")),
        other => panic!("{other:?}"),
    }

    assert_eq!(client.add_episode("p1", "").await.unwrap().key, "e2");
    assert_eq!(mock.last().json(), json!({ "title": "" }));

    client
        .update_episode("e1", &EpisodeSettings { resolution: Some(String::new()), target_seconds: Some(0), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(mock.last().json(), json!({ "resolution": "", "targetSeconds": 0 }));

    client.reorder_episodes("p1", &["e2".into(), "e1".into()]).await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().json()), ("PUT", json!({ "keys": ["e2", "e1"] })));
    client.insert_episode("p1", 0, "x").await.unwrap();
    assert_eq!(mock.last().json(), json!({ "index": 0, "title": "x" }));
    client.delete_episode("e1").await.unwrap();
}

#[tokio::test]
async fn shot_requests() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/episodes/e1/shots" => Canned::json(201, json!({ "key": "s9" })),
        "/api/agent/shots/s1/media" => Canned::json(201, json!({ "key": "m2", "kind": "image", "number": 2, "prompt": "", "adopted": false, "status": "ready" })),
        "/api/agent/shots/s1/media/m2" => Canned::ok(json!({ "key": "m2", "kind": "image", "number": 2, "prompt": "new", "adopted": false, "status": "ready" })),
        "/api/agent/shots/locked" => Canned::json(409, json!({ "error": "The segment has an adopted video, remove it first" })),
        "/api/agent/projects/p1/segments/quote" => Canned::ok(json!([{ "shot": "s1", "model": "m", "modelName": "M", "credits": 12, "sound": true }, { "shot": "s2", "credits": 0, "sound": false, "error": "no model" }])),
        "/api/agent/projects/p1/segments/generate" => Canned::ok(json!({ "session": "c1" })),
        "/api/agent/projects/p1/canvas" => Canned::ok(json!({ "project": { "key": "k", "slug": "sl", "name": "N", "board": "b" }, "nodes": ["n1"], "created": 1 })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    assert_eq!(client.add_segment("e1", 2).await.unwrap(), "s9");
    assert_eq!(mock.last().json(), json!({ "index": 2 }));

    let source = MediaSource::File { name: "a.png".into(), mime: "image/png".into(), bytes: vec![1, 2, 3] };
    assert_eq!(client.add_shot_media("s1", "image", &source).await.unwrap().key, "m2");
    let request = mock.last();
    assert!(request.header("content-type").unwrap().starts_with("multipart/form-data"));
    assert_eq!(request.field("kind").as_deref(), Some("image"));
    assert!(request.has_field("file") && request.text().contains("filename=\"a.png\""));

    client.add_shot_media("s1", "video", &MediaSource::Library("lib.mp4".into())).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "kind": "video", "library": "lib.mp4" }));

    assert_eq!(client.update_shot_media_prompt("s1", "m2", "new").await.unwrap().prompt, "new");
    client.adopt_shot_media("s1", "m2").await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().path.as_str()), ("PUT", "/api/agent/shots/s1/media/m2/adopt"));

    client.update_shot_settings("s1", &ShotSettings { video_model: Some("auto".into()), resolution: None }).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "videoModel": "auto" }));
    client.reorder_shots("e1", &["s1".into()]).await.unwrap();

    let quotes = client.quote_segments("p1").await.unwrap();
    assert_eq!((quotes[0].credits, quotes[0].sound, quotes[1].error.as_deref()), (12, true, Some("no model")));

    assert_eq!(client.generate_segments("p1", None, &["s1".into()], 12).await.unwrap(), "c1");
    assert_eq!(mock.last().json(), json!({ "session": "", "shots": ["s1"], "expected": 12 }));

    let sent = client.send_segments_to_canvas("p1", &["s1".into()]).await.unwrap();
    assert_eq!((sent.project.board.as_str(), sent.nodes.len(), sent.created), ("b", 1, 1));

    assert!(matches!(client.delete_shot("locked").await, Err(Error::Status { status: 409, .. })));
}

#[tokio::test]
async fn asset_requests() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("POST", "/api/agent/projects/p1/assets") => Canned::json(201, json!({ "key": "a2", "kind": "prop", "name": "Cup", "description": "", "tags": null, "style": "", "medium": "", "layout": "", "current": 1, "versions": null })),
        ("DELETE", "/api/agent/assets/a1") if request.query("dry").is_some() => Canned::ok(json!({ "shots": ["s1", "s2"] })),
        ("DELETE", "/api/agent/assets/a1") => Canned::empty(204),
        ("GET", "/api/agent/projects/p1/assets/quote") => Canned::ok(json!([{ "asset": "a1", "model": "m", "modelName": "M", "credits": 3 }])),
        ("POST", "/api/agent/assets/a1/generate") => Canned::ok(json!({ "session": "c2" })),
        ("POST", "/api/agent/assets/a1/cancel") if request.body.is_empty() => Canned::json(409, json!({ "error": "started", "started": true })),
        ("POST", "/api/agent/assets/a1/cancel") => Canned::empty(204),
        ("POST", "/api/agent/assets/a1/versions") => Canned::json(201, json!({ "key": "v2", "number": 2, "prompt": "", "source": "upload", "status": "ready", "createdAt": "t" })),
        ("PATCH", "/api/agent/assets/a1/versions/2") => Canned::ok(json!({ "key": "v2", "number": 2, "prompt": "p2", "source": "upload", "status": "ready", "createdAt": "t" })),
        ("PATCH", "/api/agent/assets/gone") => Canned::json(404, json!({ "message": "Not Found" })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let asset = client.create_asset("p1", "prop", "", None).await.unwrap();
    assert!(asset.versions.is_empty() && asset.tags.is_empty());
    assert_eq!(mock.last().json(), json!({ "kind": "prop", "name": "" }));

    let source = MediaSource::File { name: "c.png".into(), mime: "image/png".into(), bytes: vec![9; 4] };
    client.create_asset("p1", "prop", "Cup", Some(&source)).await.unwrap();
    let request = mock.last();
    assert_eq!((request.field("kind").as_deref(), request.field("name").as_deref()), (Some("prop"), Some("Cup")));
    assert!(request.has_field("file"));
    client.create_asset("p1", "prop", "Cup", Some(&MediaSource::Library("l.png".into()))).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "kind": "prop", "name": "Cup", "library": "l.png" }));

    assert_eq!(client.delete_asset("a1", true).await.unwrap(), ["s1", "s2"]);
    assert_eq!(mock.last().path, "/api/agent/assets/a1?dry=1");
    assert!(client.delete_asset("a1", false).await.unwrap().is_empty());

    assert_eq!(client.quote_assets("p1").await.unwrap()[0].credits, 3);
    assert_eq!(client.generate_asset("a1", Some("c1"), 3).await.unwrap(), "c2");
    assert_eq!(mock.last().json(), json!({ "session": "c1", "expected": 3 }));

    assert_eq!(client.cancel_asset_generation("a1", false).await.unwrap(), AssetCancel::NeedsConfirmation);
    assert_eq!(client.cancel_asset_generation("a1", true).await.unwrap(), AssetCancel::Cancelled);
    assert_eq!(mock.last().json(), json!({ "unrefunded": true }));

    let version = client.add_asset_version("a1", &source).await.unwrap();
    assert_eq!(version.source, "upload");
    assert!(mock.last().has_field("file") && !mock.last().has_field("kind"));
    assert_eq!(client.update_asset_version_prompt("a1", 2, "p2").await.unwrap().prompt, "p2");
    client.set_asset_version("a1", 2).await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().path.as_str()), ("PUT", "/api/agent/assets/a1/versions/2/current"));

    client.update_asset("a1", &AssetPatch { tags: Some(vec!["t".into()]), ..Default::default() }).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "tags": ["t"] }));
    assert!(matches!(client.update_asset("gone", &AssetPatch::default()).await, Err(Error::Status { status: 404, .. })));
}

#[tokio::test]
async fn library_images_merge_generations_and_uploads() {
    let mock = Mock::start(|request| match request.route() {
        "/api/generations" => Canned::ok(json!([
            { "key": "g1", "kind": "image", "title": "Cat", "createdAt": "2026-01-02T00:00:00Z", "outputs": [{ "id": "o1", "kind": "image", "status": "succeeded", "image": "/api/files/p1", "file": "/api/files/f1" }] },
            { "key": "g2", "kind": "video", "title": "Clip", "createdAt": "2026-01-03T00:00:00Z", "outputs": [{ "id": "o2", "kind": "video", "image": "/api/files/p2" }] }
        ])),
        "/api/uploads" => Canned::ok(json!([{ "title": "ref", "kind": "image", "createdAt": "2026-01-04T00:00:00Z", "output": { "id": "u1", "kind": "image", "title": "ref", "file": "/api/files/u1" } }])),
        _ => Canned::empty(404),
    })
    .await;
    let images = mock.client().library_images().await.unwrap();

    assert_eq!(images.iter().map(|image| image.id.as_str()).collect::<Vec<_>>(), ["u1", "o1"]);
    assert_eq!(
        (images[1].name.as_str(), images[1].url.as_str(), images[1].preview.as_deref()),
        ("Cat", "/api/files/f1", Some("/api/files/p1"))
    );
}

#[tokio::test]
async fn parses_video_outputs_and_exposes_the_file_source() {
    let mut body = workspace();
    body["generations"] = json!([{ "key": "g1", "duration": 5, "sound": false, "outputs": [{ "id": "o1", "kind": "video", "image": "/api/files/p.jpg", "video": "/api/files/v.mp4", "file": "/api/files/v.mp4", "location": "local" }] }]);
    body["shots"][0]["media"][0]["generation"] = json!("g1");
    body["shots"][0]["media"][0]["output"] = json!(0);

    let mock = Mock::start(move |_| Canned::ok(body.clone())).await;
    let client = mock.client();
    let board = client.workspace("p1").await.unwrap();
    let output = board.media_output(&board.shots[0].media[0]).unwrap();

    assert_eq!((output.video.as_deref(), output.location.as_deref()), (Some("/api/files/v.mp4"), Some("local")));
    assert_eq!(board.generations[0].sound, Some(false));

    let (url, headers) = client.file_source("/api/files/v.mp4");

    assert!(url.ends_with("/api/files/v.mp4"));
    assert_eq!(headers.len(), 1);
    assert!(headers[0].1.starts_with("sp_session="));
}

#[tokio::test]
async fn batch_generation_conflicts_and_partial_shot_updates() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/projects/p1/segments/generate" => Canned::json(409, json!({ "error": "The credits changed, please check again" })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    // 积分重算不一致时为 409，调用方据此提示站点给出的原因
    match client.generate_segments("p1", Some("c1"), &["s1".into(), "s2".into()], 20).await {
        Err(Error::Status { status: 409, message }) => assert!(message.contains("credits")),
        other => panic!("unexpected {other:?}"),
    }
    assert_eq!(mock.last().json(), json!({ "session": "c1", "shots": ["s1", "s2"], "expected": 20 }));

    // 只提交给出的字段
    client
        .update_shot("s1", &ShotContentPatch { prompt: Some("p".into()), assets: Some(vec!["a1".into()]), ..Default::default() })
        .await
        .unwrap();
    assert_eq!(mock.last().json(), json!({ "prompt": "p", "assets": ["a1"] }));
    client.update_shot("s1", &ShotContentPatch { name: Some(String::new()), ..Default::default() }).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "name": "" }));
}
