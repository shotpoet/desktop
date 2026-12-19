//! 对话、卡片、计划、剪辑方案、导出、转写与杂项接口

mod common;

use std::collections::BTreeMap;

use common::{Canned, Mock};
use serde_json::{Value, json};
use shotpoet_core::{
    agent::{Attachment, ExportUpload, LocalExportRecord, Mention, MessageContent, MessageInput, PlanError, RunMemberInput, SaveEditError},
    api::Error,
};
use shotpoet_editor::Timeline;

fn plan_card(total: i64) -> Value {
    json!({
        "key": "plan1", "status": "pending", "stage": "video", "note": "n", "total": total, "balance": 500, "usable": 500, "limited": "",
        "items": [{
            "key": "i1", "name": "镜头 1", "kind": "video", "target": { "shot": "s1" }, "model": "m", "modelName": "M", "ratio": "16:9", "resolution": "720p",
            "duration": 5, "sound": true, "refs": null, "credits": 40, "reason": "r", "selected": true, "dependsOn": null, "status": "pending", "attempts": 0
        }]
    })
}

#[tokio::test]
async fn messages_parse_every_card_kind() {
    let mock = Mock::start(|_| {
        Canned::ok(json!({
            "session": { "key": "se1", "title": "t", "status": "waiting", "step": "", "pending": false, "rewinds": 2, "updatedAt": "2026-01-01T00:00:00Z" },
            "hasMore": false,
            "messages": [
                { "seq": 1, "role": "user", "kind": "text", "createdAt": "x", "content": { "text": "你好", "mentions": [{ "asset": "a1" }], "files": ["f.png"], "skill": { "key": "k", "name": "N" }, "checkpoint": "c1" } },
                { "seq": 2, "role": "agent", "kind": "operation", "createdAt": "x", "content": { "text": "改了剧本", "targets": [{ "kind": "script", "key": "k" }], "delta": -3 } },
                { "seq": 3, "role": "agent", "kind": "question", "createdAt": "x", "content": { "key": "q1", "status": "answered", "stage": "script", "questions": [{ "key": "a", "question": "?", "options": [{ "label": "是", "preferred": { "project": "p" } }] }], "answers": { "a": "是", "b": ["x", "y"] } } },
                { "seq": 4, "role": "agent", "kind": "confirmation", "createdAt": "x", "content": { "key": "c1", "status": "open", "target": "run", "note": "n", "nodes": ["n1"] } },
                { "seq": 5, "role": "agent", "kind": "plan", "createdAt": "x", "content": plan_card(40) },
                { "seq": 6, "role": "agent", "kind": "results", "createdAt": "x", "content": { "key": "r1", "status": "open", "plan": "plan1", "items": [{ "key": "i1", "target": { "shot": "s1" }, "media": "m1", "adopted": true, "status": "succeeded", "review": { "verdict": "pass", "reason": "" } }] } },
                { "seq": 7, "role": "agent", "kind": "todo", "createdAt": "x", "content": { "items": [{ "title": "a", "status": "completed" }, { "title": "b", "status": "in_progress" }] } },
                { "seq": 8, "role": "agent", "kind": "future", "createdAt": "x", "content": { "z": 1 } }
            ]
        }))
    })
    .await;

    let page = mock.client().messages("se1", 0, 30, &[3, 5]).await.unwrap();
    assert_eq!(page.session.rewinds, 2);
    assert_eq!(mock.last().query("cards").as_deref(), Some("3,5"));

    let cards: Vec<MessageContent> = page.messages.iter().map(|message| message.card().unwrap()).collect();
    assert_eq!(page.messages[0].text(), Some("你好"));
    assert_eq!(page.messages[0].raw()["text"], "你好");

    match &cards[0] {
        MessageContent::Text(text) => assert_eq!(
            (text.mentions[0].asset.as_deref(), text.skill.as_ref().unwrap().name.as_str(), text.checkpoint.as_deref()),
            (Some("a1"), "N", Some("c1"))
        ),
        other => panic!("{other:?}"),
    }
    assert!(matches!(&cards[1], MessageContent::Operation(operation) if operation.delta == Some(-3) && operation.targets.len() == 1));
    match &cards[2] {
        MessageContent::Question(question) => {
            assert_eq!(question.answers["a"], vec!["是"]);
            assert_eq!(question.answers["b"], vec!["x", "y"]);
            assert_eq!(question.questions[0].options[0].preferred.as_ref().unwrap().project, "p");
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(&cards[3], MessageContent::Confirmation(card) if card.target == "run" && card.nodes == ["n1"]));
    match &cards[4] {
        MessageContent::Plan(plan) => {
            assert_eq!((plan.items[0].credits, plan.items[0].sound, plan.items[0].refs.len(), plan.total), (40, Some(true), 0, 40))
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(&cards[5], MessageContent::Results(results) if results.items[0].review.as_ref().unwrap().verdict == "pass"));
    assert!(matches!(&cards[6], MessageContent::Todo(todo) if todo.items.len() == 2));
    assert!(matches!(&cards[7], MessageContent::Unknown(value) if value["z"] == 1));

    let open: Vec<bool> = page.messages.iter().map(|message| message.card_open()).collect();
    assert_eq!(open, [false, false, false, true, true, true, true, false]);
}

#[tokio::test]
async fn post_message_json_and_multipart() {
    let mock = Mock::start(|_| {
        Canned::json(201, json!({ "seq": 9, "role": "user", "kind": "text", "createdAt": "x", "content": { "text": "hi" } }))
    })
    .await;
    let client = mock.client();

    let mut input = MessageInput {
        text: "hi".into(),
        mentions: vec![Mention { shot: Some("s1".into()), ..Default::default() }],
        skill: "sk".into(),
        replace: 4,
        ..Default::default()
    };
    client.post_message("se1", &input, Vec::new()).await.unwrap();

    let request = mock.last();
    assert_eq!((request.method.as_str(), request.route()), ("POST", "/api/agent/sessions/se1/messages"));
    assert_eq!(request.json(), json!({ "text": "hi", "mentions": [{ "shot": "s1" }], "skill": "sk", "replace": 4 }));

    input.mode = "script".into();
    input.scope = "mentions".into();
    input.results = "r1".into();
    input.answers = BTreeMap::from([("q".to_owned(), vec!["a".to_owned()])]);
    input.defaulted = vec!["q".into()];

    let message = client
        .post_message("se1", &input, vec![Attachment { name: "a.png".into(), mime: "image/png".into(), data: vec![1, 2, 3] }])
        .await
        .unwrap();
    assert_eq!(message.seq, 9);

    let request = mock.last();
    assert!(request.header("content-type").unwrap().starts_with("multipart/form-data"));
    assert_eq!(request.field("text").as_deref(), Some("hi"));
    assert_eq!(request.field("mentions").as_deref(), Some(r#"[{"shot":"s1"}]"#));
    assert_eq!(request.field("mode").as_deref(), Some("script"));
    assert_eq!(request.field("scope").as_deref(), Some("mentions"));
    assert_eq!(request.field("results").as_deref(), Some("r1"));
    assert_eq!(request.field("replace").as_deref(), Some("4"));
    assert_eq!(request.field("answers").as_deref(), Some(r#"{"q":["a"]}"#));
    assert_eq!(request.field("defaulted").as_deref(), Some(r#"["q"]"#));
    assert!(request.text().contains("name=\"files[]\"; filename=\"a.png\""));
}

#[tokio::test]
async fn rate_limit_carries_retry_after() {
    let mock = Mock::start(|_| Canned::json(429, json!({ "message": "too many" })).header("Retry-After", "12")).await;

    match mock.client().post_message("se1", &MessageInput::default(), Vec::new()).await {
        Err(Error::RateLimited { retry_after, message }) => assert_eq!((retry_after, message.as_str()), (Some(12), "too many")),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn session_actions() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("PATCH", "/api/agent/sessions/se1") => Canned::ok(
            json!({ "key": "se1", "title": "新名字", "status": "idle", "step": "", "pending": false, "rewinds": 0, "updatedAt": "x" }),
        ),
        ("DELETE", _) => Canned::empty(204),
        ("POST", "/api/agent/sessions/se1/rewind") => Canned::ok(json!({
            "session": { "key": "se1", "title": "", "status": "idle", "step": "", "pending": false, "rewinds": 1, "updatedAt": "x" },
            "message": { "seq": 3, "role": "user", "kind": "text", "createdAt": "x", "content": { "text": "旧消息" } }
        })),
        _ => Canned::json(404, json!({ "error": "not found" })),
    })
    .await;
    let client = mock.client();

    assert_eq!(client.rename_session("se1", "新名字").await.unwrap().title, "新名字");
    assert_eq!(mock.last().json(), json!({ "title": "新名字" }));
    client.delete_session("se1").await.unwrap();

    let rewound = client.rewind_session("se1", 3).await.unwrap();
    assert_eq!((rewound.session.rewinds, rewound.message.text()), (1, Some("旧消息")));
    assert_eq!(mock.last().json(), json!({ "seq": 3 }));

    assert!(matches!(client.rename_session("zz", "x").await, Err(Error::Status { status: 404, message }) if message == "not found"));
}

#[tokio::test]
async fn plan_operations_and_conflict() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/plans/plan1/run" => Canned::json(409, json!({ "error": "积分有变化", "plan": plan_card(55) })),
        "/api/agent/plans/plan1/decline" => Canned::json(500, json!({ "error": "boom" })),
        "/api/agent/plans/plan1/items/i1/retry" if request.json()["check"] == true => {
            Canned::ok(json!({ "credits": 40, "usable": 100, "limited": "member" }))
        }
        "/api/agent/plans/plan1/items/i1/retry" => Canned::ok(json!({ "plan": plan_card(40), "total": 40 })),
        _ => Canned::ok(json!({ "plan": plan_card(40) })),
    })
    .await;
    let client = mock.client();

    match client.run_plan("plan1", &["i1".into()], 40).await {
        Err(PlanError::Changed { message, plan }) => assert_eq!((message.as_str(), plan.total), ("积分有变化", 55)),
        other => panic!("{other:?}"),
    }
    assert_eq!(mock.last().json(), json!({ "selected": ["i1"], "expected": 40 }));

    assert!(matches!(client.decline_plan("plan1", "").await, Err(PlanError::Api(Error::Status { status: 500, .. }))));

    assert_eq!(client.change_plan_item_model("plan1", "i1", "auto").await.unwrap().items[0].key, "i1");
    assert_eq!(mock.last().json(), json!({ "model": "auto" }));
    client.change_plan_item_sound("plan1", "i1", false).await.unwrap();
    assert_eq!(mock.last().json(), json!({ "sound": false }));
    client.skip_plan_item("plan1", "i1").await.unwrap();

    let retried = client.retry_plan_item("plan1", "i1", Some("m2"), Some(40)).await.unwrap();
    assert_eq!(retried.total, 40);
    assert_eq!(mock.last().json(), json!({ "model": "m2", "expected": 40 }));

    let quote = client.check_plan_retry("plan1", "i1", None).await.unwrap();
    assert_eq!((quote.credits, quote.limited.as_str()), (40, "member"));
}

#[tokio::test]
async fn card_actions() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/questions/q1/answer" => Canned::ok(json!({ "key": "q1", "status": "answered", "questions": [], "answers": { "a": ["是"] } })),
        "/api/agent/confirmations/c1" => Canned::ok(json!({ "key": "c1", "status": "declined", "target": "script", "note": "", "reason": "改" })),
        "/api/agent/results/r1/confirm" => Canned::ok(json!({ "key": "r1", "status": "confirmed", "plan": "plan1", "items": null })),
        "/api/agent/runs/c2/start" => Canned::json(201, json!({
            "run": { "key": "run1", "status": "running", "members": [{ "node": "n1", "maxUnitCredits": 30, "status": "waiting", "reason": "limited" }], "createdAt": 1, "updatedAt": 2 },
            "card": { "key": "c2", "status": "running", "target": "run", "note": "", "nodes": ["n1"], "run": "run1", "started": 1 }
        })),
        "/api/agent/runs/c2/decline" => Canned::ok(json!({ "key": "c2", "status": "declined", "target": "run", "note": "" })),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let answers = BTreeMap::from([("a".to_owned(), vec!["是".to_owned()])]);
    let question = client.answer_question("q1", &answers, &["a".into()]).await.unwrap();
    assert_eq!(question.answers["a"], vec!["是"]);
    assert_eq!(mock.last().json(), json!({ "answers": { "a": ["是"] }, "defaulted": ["a"] }));

    assert_eq!(client.respond_confirmation("c1", false, "改").await.unwrap().reason.as_deref(), Some("改"));
    assert_eq!(mock.last().json(), json!({ "confirm": false, "reason": "改" }));
    assert!(client.confirm_results("r1", &["m1".into()]).await.unwrap().items.is_empty());

    let started = client.start_run("c2", &[RunMemberInput { node: "n1".into(), max_unit_credits: Some(30) }]).await.unwrap();
    assert_eq!((started.run.members[0].reason.as_deref(), started.card.started), (Some("limited"), Some(1)));
    assert_eq!(mock.last().json(), json!({ "members": [{ "node": "n1", "maxUnitCredits": 30 }] }));
    assert_eq!(client.decline_run("c2", "").await.unwrap().status, "declined");
}

fn edit_json(revision: i64) -> Value {
    json!({
        "key": "e1", "episode": "ep1", "name": "方案", "revision": revision,
        "timeline": { "tracks": [{ "key": "v1", "kind": "video", "items": [] }] },
        "transcription": { "key": "t1", "status": "done" }
    })
}

#[tokio::test]
async fn edit_plans() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("POST", "/api/agent/projects/p1/edits") => Canned::json(201, edit_json(1)),
        ("PUT", "/api/agent/edits/e1") if request.json()["revision"] == 1 => {
            Canned::json(409, json!({ "error": "已在别处保存", "edit": edit_json(5) }))
        }
        ("PUT", "/api/agent/edits/e1") => Canned::ok(edit_json(2)),
        ("PUT", _) => Canned::json(400, json!({ "message": "bad" })),
        ("PATCH", _) => Canned::ok(edit_json(3)),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let created = client.create_edit("p1", &Default::default()).await.unwrap();
    assert_eq!(created.edit.key, "e1");
    assert_eq!(created.transcription.as_ref().unwrap().status, "done");
    // 缺少主轨时补上
    assert!(created.edit.timeline.main_track().is_some());

    let first = mock.last().json();
    assert!(first["clientSeq"].as_u64().unwrap() >= 1);
    assert!(first["client"].as_str().unwrap().len() >= 16);

    let saved = client.save_edit("e1", &Timeline::default(), None).await.unwrap();
    assert_eq!(saved.edit.revision, Some(2));
    let body = mock.last().json();
    assert!(body.get("revision").is_none());
    // 序号在进程内递增（其他测试并行使用同一计数，只断言递增）
    assert!(body["clientSeq"].as_u64().unwrap() > first["clientSeq"].as_u64().unwrap());
    assert_eq!(body["client"], first["client"]);

    match client.save_edit("e1", &Timeline::default(), Some(1)).await {
        Err(SaveEditError::Conflict { message, edit }) => assert_eq!((message.as_str(), edit.edit.revision), ("已在别处保存", Some(5))),
        other => panic!("{other:?}"),
    }
    assert_eq!(mock.last().json()["revision"], 1);

    assert_eq!(client.rename_edit("e1", "新").await.unwrap().edit.revision, Some(3));
    client.delete_edit("e1").await.unwrap();
}

#[tokio::test]
async fn save_edit_other_failure() {
    let mock = Mock::start(|_| Canned::json(400, json!({ "message": "时间线无效" }))).await;

    assert!(
        matches!(mock.client().save_edit("e1", &Timeline::default(), None).await, Err(SaveEditError::Api(Error::Status { status: 400, message })) if message == "时间线无效")
    );
}

#[tokio::test]
async fn exports_and_transcription() {
    let export = json!({ "key": "x1", "episode": "ep1", "edit": "e1", "number": 2, "name": "成片", "status": "done", "upload": "u.mp4", "resolution": "1080p", "fps": 30, "createdAt": "2026-01-01T00:00:00Z" });
    let mock = Mock::start(move |request| match (request.method.as_str(), request.route()) {
        ("POST", "/api/agent/edits/e1/exports") => Canned::json(201, export.clone()),
        ("GET", "/api/agent/exports/x1") | ("PATCH", "/api/agent/exports/x1") => Canned::ok(export.clone()),
        ("GET", "/api/agent/transcription") => Canned::ok(json!({ "available": true, "creditsPerMinute": 3, "usable": 90 })),
        ("POST", "/api/agent/edits/e1/transcribe") => Canned::json(202, json!({ "key": "t1", "credits": 3, "balance": 87 })),
        ("GET", "/api/agent/transcriptions/t1") => Canned::ok(json!({ "key": "t1", "status": "done", "segments": [{ "text": "你好", "start": 0.5, "end": 1.5 }], "credits": 3, "refunded": 0 })),
        ("POST", "/api/agent/transcriptions/t1/applied") => Canned::empty(204),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let record = client
        .upload_export("e1", vec![0; 16], &ExportUpload { timeline: Timeline::default(), resolution: "1080p".into(), fps: 30 })
        .await
        .unwrap();
    assert_eq!((record.upload.as_deref(), record.fps, record.number), (Some("u.mp4"), Some(30), 2));
    let request = mock.last();
    assert_eq!(request.field("resolution").as_deref(), Some("1080p"));
    assert_eq!(request.field("fps").as_deref(), Some("30"));
    assert_eq!(request.field("timeline").as_deref(), Some(r#"{"tracks":[]}"#));
    assert!(request.text().contains("filename=\"export.mp4\""));

    client
        .record_local_export(
            "e1",
            &LocalExportRecord {
                timeline: Timeline::default(),
                resolution: "720p".into(),
                fps: 29.97,
                width: 1280,
                height: 720,
                poster: vec![9],
                client_key: "ck".into(),
            },
        )
        .await
        .unwrap();
    let request = mock.last();
    assert_eq!(
        (request.field("local").as_deref(), request.field("clientKey").as_deref(), request.field("width").as_deref()),
        (Some("1"), Some("ck"), Some("1280"))
    );
    assert!(request.text().contains("name=\"poster\"; filename=\"poster.jpg\""));
    assert!(!request.has_field("file"));

    assert_eq!(client.export_status("x1").await.unwrap().status, "done");
    assert_eq!(client.rename_export("x1", "新").await.unwrap().name, "成片");
    assert_eq!(mock.last().json(), json!({ "name": "新" }));

    let quote = client.transcription_quote().await.unwrap();
    assert_eq!((quote.available, quote.credits_per_minute), (true, 3));
    let started = client.transcribe("e1", b"RIFF".to_vec()).await.unwrap();
    assert_eq!((started.key.as_str(), started.balance), ("t1", 87));
    assert_eq!(mock.last().header("content-type"), Some("audio/wav"));
    assert_eq!(mock.last().body, b"RIFF");
    assert_eq!(client.transcription("t1").await.unwrap().segments[0].text, "你好");
    client.mark_transcription_applied("t1").await.unwrap();

    assert!(matches!(client.export_status("zz").await, Err(Error::Status { status: 404, .. })));
}

#[tokio::test]
async fn misc_lists() {
    let mock = Mock::start(|request| match request.route() {
        "/api/agent/durations" => Canned::ok(json!({ "m1": 12000, "m2": 0 })),
        "/api/agent/preferences" => Canned::ok(json!([{ "key": "p1", "value": "偏好", "project": { "key": "pr", "name": "项目" }, "createdAt": "x" }, { "key": "p2", "value": "v", "project": null, "createdAt": "x" }])),
        "/api/agent/skills" => Canned::ok(json!([{ "key": "s", "name": "技能", "description": "d" }])),
        "/api/agent/styles" => Canned::ok(json!(null)),
        "/api/agent/projects/pr/credits" => Canned::ok(json!({
            "balance": 100, "spent": 30, "assetImages": { "count": 1, "credits": 5 }, "storyboards": { "count": 0, "credits": 0 },
            "videos": { "count": 2, "credits": 25 }, "regenerations": { "count": 0, "credits": 0 }, "local": { "count": 1, "cost": 0.5, "partial": true }
        })),
        _ => Canned::empty(204),
    })
    .await;
    let client = mock.client();

    let durations = client.model_durations(&["m1", "m 2"]).await.unwrap();
    assert_eq!(durations["m1"], 12000);
    assert_eq!(mock.last().path, "/api/agent/durations?model=m1&model=m+2");

    let preferences = client.preferences().await.unwrap();
    assert_eq!((preferences[0].project.as_ref().unwrap().name.as_str(), preferences[1].project.is_none()), ("项目", true));
    assert_eq!(client.skills().await.unwrap()[0].name, "技能");
    assert!(client.styles().await.unwrap().is_empty());

    let credits = client.project_credits("pr").await.unwrap();
    assert_eq!((credits.spent, credits.videos.credits, credits.local.partial), (30, 25, true));

    client.delete_preference("p1").await.unwrap();
    assert_eq!((mock.last().method.as_str(), mock.last().route()), ("DELETE", "/api/agent/preferences/p1"));
}

#[tokio::test]
async fn messages_before_pages_upwards() {
    let mock = Mock::start(|_| {
        Canned::ok(json!({
            "session": { "key": "se1", "title": "t", "status": "idle", "step": "", "pending": false, "rewinds": 0, "updatedAt": "x" },
            "hasMore": true,
            "messages": [{ "seq": 3, "role": "user", "kind": "text", "createdAt": "x", "content": { "text": "a" } }]
        }))
    })
    .await;

    let page = mock.client().messages_before("se1", 4, 50).await.unwrap();
    assert!(page.has_more);
    assert_eq!(page.messages.len(), 1);
    assert_eq!(mock.last().query("before").as_deref(), Some("4"));
    assert_eq!(mock.last().query("limit").as_deref(), Some("50"));
    assert_eq!(mock.last().query("after").as_deref(), Some("0"));
}
