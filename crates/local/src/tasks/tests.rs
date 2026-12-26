use std::time::Instant;

use super::*;
use crate::testing::{HttpCloud, MemoryCredentials, Mock, Reply, scratch, wait_until};

const RESULT: &str = "/api/agent/local-tasks/t1/result";
const CLAIM: &str = "/api/agent/local-tasks/claim";

fn fast() -> TaskTiming {
    TaskTiming {
        claim: Duration::from_millis(30),
        idle: Duration::from_millis(400),
        outdated: Duration::from_secs(60),
        renew: Duration::from_millis(40),
        report_delays: vec![Duration::from_millis(5), Duration::from_millis(10)],
        max_running: 2,
    }
}

/// 不启动认领循环的执行引擎，直接调用回报与续租
fn engine(mock: &Mock, timing: TaskTiming) -> Arc<Engine<HttpCloud, MemoryCredentials>> {
    let control = TaskLoop::inactive().control;

    Arc::new(Engine {
        cloud: HttpCloud::new(mock),
        store: MemoryCredentials::with(&[("c1", false)]),
        runner: Arc::new(Runner::new("test")),
        workspace: Arc::new(Workspace::at(scratch("tasks-engine-data"))),
        version: "9.9.9".to_owned(),
        timing,
        control,
        device: OnceCell::new(),
        credentials_ok: AtomicBool::new(false),
    })
}

fn video_result() -> ExecuteResult {
    ExecuteResult {
        result: localrun::Result { succeeded: true, width: 640, height: 360, fps: 24.0, seconds: 5.5, size: 1234, ..Default::default() },
        file: None,
        preview: vec![0xff, 0xd8, 1, 2, 3],
        frames: vec![vec![0xff, 0xd8, 4], vec![0xff, 0xd8, 5]],
        rejected: false,
    }
}

#[tokio::test]
async fn report_retries_network_and_server_errors_with_the_same_form() {
    let mock = Mock::start(|_, n| match n {
        0 => Reply::Drop,
        1 => Reply::Json(500, r#"{"message":"boom"}"#),
        2 => Reply::Json(502, ""),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let engine = engine(&mock, fast());

    assert!(engine.report("t1", &video_result()).await);

    let requests = mock.requests(RESULT);
    assert_eq!(requests.len(), 4);

    for request in &requests {
        assert_eq!(request.method, "POST");
        assert_eq!(request.parts("preview"), 1);
        assert_eq!(request.parts("frames"), 2);
        assert!(request.headers["content-type"].starts_with("multipart/form-data"));
    }

    let body: Value = serde_json::from_str(&requests[3].field("result").unwrap()).unwrap();
    assert_eq!(body["result"], json!({ "succeeded": true, "width": 640, "height": 360, "fps": 24.0, "seconds": 5.5, "size": 1234 }));
    assert_eq!(body["device"].as_str().unwrap().len(), 24);
}

#[tokio::test]
async fn report_backs_off_between_retries() {
    let mock = Mock::start(|_, n| if n < 3 { Reply::Json(503, "") } else { Reply::Json(200, "{}") }).await;
    let engine = engine(&mock, TaskTiming { report_delays: vec![Duration::from_millis(60), Duration::from_millis(120)], ..fast() });
    let started = Instant::now();

    assert!(engine.report("t1", &failed("x")).await);

    // 三次重试依次等 60、120、120 毫秒（用完后按最后一个间隔继续）
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert_eq!(mock.requests(RESULT).len(), 4);
}

#[tokio::test]
async fn rejected_success_is_reported_again_as_a_failure() {
    let mock = Mock::start(|_, n| {
        if n == 0 { Reply::Json(413, r#"{"message":"The preview and frames are too large"}"#) } else { Reply::Json(200, "{}") }
    })
    .await;
    let engine = engine(&mock, fast());

    assert!(engine.report("t1", &video_result()).await);

    let requests = mock.requests(RESULT);
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].parts("preview"), 1);

    // 降级为失败回报：只带云端给出的原因，不带预览图与抽帧
    let body: Value = serde_json::from_str(&requests[1].field("result").unwrap()).unwrap();
    assert_eq!(body["result"], json!({ "succeeded": false, "error": "The preview and frames are too large" }));
    assert_eq!(requests[1].parts("preview"), 0);
    assert_eq!(requests[1].parts("frames"), 0);
}

#[tokio::test]
async fn rejected_failure_and_gone_tasks_are_not_reported_again() {
    // 失败的回报被 4xx 拒绝：不再回报
    let mock = Mock::start(|_, _| Reply::Json(400, r#"{"error":"bad"}"#)).await;
    assert!(!engine(&mock, fast()).report("t1", &failed("upstream failed")).await);
    assert_eq!(mock.requests(RESULT).len(), 1);

    // 成功的回报以 Task not found 被拒绝：任务已不归本设备，不降级
    let mock = Mock::start(|_, _| Reply::Json(404, r#"{"message":"Task not found"}"#)).await;
    assert!(!engine(&mock, fast()).report("t1", &video_result()).await);
    assert_eq!(mock.requests(RESULT).len(), 1);

    // 降级后的失败回报仍被拒绝：不接受，也不再试
    let mock = Mock::start(|_, _| Reply::Json(422, r#"{"message":"nope"}"#)).await;
    assert!(!engine(&mock, fast()).report("t1", &video_result()).await);
    assert_eq!(mock.requests(RESULT).len(), 2);
}

#[tokio::test]
async fn stop_ends_report_retries() {
    let mock = Mock::start(|_, _| Reply::Json(500, "")).await;
    let engine = engine(&mock, TaskTiming { report_delays: vec![Duration::from_secs(30)], ..fast() });
    let report = tokio::spawn({
        let engine = engine.clone();
        async move { engine.report("t1", &failed("x")).await }
    });

    mock.wait(RESULT, 1).await;
    engine.control.cancel.cancel();

    assert!(!report.await.unwrap());
    assert_eq!(mock.requests(RESULT).len(), 1);
}

#[tokio::test]
async fn submitted_is_registered_until_accepted_or_refused() {
    let mock = Mock::start(|request, n| match request.path.as_str() {
        "/api/agent/local-tasks/t1/submitted" if n < 2 => Reply::Json(500, ""),
        "/api/agent/local-tasks/t2/submitted" => Reply::Json(409, r#"{"message":"canceled"}"#),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let engine = engine(&mock, fast());

    let entry = |key: &str| {
        let entry = Arc::new(Running { registered: AtomicBool::new(false) });
        engine.control.running.lock().unwrap().insert(key.to_owned(), entry.clone());
        entry
    };
    let (first, second) = (entry("t1"), entry("t2"));
    let event = |key: &str| Event { event: "submitted", key: key.to_owned(), task: None };

    engine.clone().submitted(event("t1"), first.clone()).await;
    assert!(first.registered.load(Ordering::Relaxed));
    assert_eq!(mock.requests("/api/agent/local-tasks/t1/submitted").len(), 3);
    assert_eq!(mock.requests("/api/agent/local-tasks/t1/submitted")[0].json()["device"].as_str().unwrap().len(), 24);

    // 云端拒绝（4xx）时不再重试，也不标为已登记
    engine.clone().submitted(event("t2"), second.clone()).await;
    assert!(!second.registered.load(Ordering::Relaxed));
    assert_eq!(mock.requests("/api/agent/local-tasks/t2/submitted").len(), 1);
}

#[tokio::test]
async fn local_references_search_the_claim_root_first_then_recent_roots() {
    let data = scratch("tasks-refs-data");
    let (older, newer) = (scratch("tasks-refs-older"), scratch("tasks-refs-newer"));
    let workspace = Workspace::at(data);

    workspace.choose(older.clone(), false).await.unwrap();
    workspace.choose(newer.clone(), false).await.unwrap();

    let put = |root: &Path, relative: &str| {
        let file = root.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();

        file
    };

    // aaa 只在之前的根目录里，bbb 两边都有（认领根目录在前），ccc 只在认领根目录里
    let in_older = put(&older, "p/images/aaa.png");
    let (b_older, b_newer) = (put(&older, "p/images/bbb.png"), put(&newer, "q/images/bbb.png"));
    let in_newer = put(&newer, "q/videos/ccc.mp4");

    for (root, asset, file) in
        [(&older, "aaa", &in_older), (&older, "bbb", &b_older), (&newer, "bbb", &b_newer), (&newer, "ccc", &in_newer)]
    {
        workspace.register(asset, file, Some(root)).await.unwrap();
    }

    let roots = vec![newer.clone(), older.clone()];
    assert_eq!(workspace.recent_roots().await.unwrap(), vec![older.clone()]);

    let files = localrun::Files {
        references: vec!["https://signed.invalid/a.png?sig=1".into(), "local:aaa".into(), "local:bbb".into()],
        end_frame: "local:ccc".into(),
        videos: vec![],
        audios: vec!["local:AAA".into()],
    };
    let resolved = local_files(&workspace, &files, &roots).await.ok().unwrap();
    let url = |file: &Path| Url::from_file_path(crate::fsutil::normalize(file)).unwrap().to_string();

    assert_eq!(resolved.references, vec!["https://signed.invalid/a.png?sig=1".to_owned(), url(&in_older), url(&b_newer)]);
    assert_eq!(resolved.end_frame, url(&in_newer));
    assert_eq!(resolved.audios, vec![url(&in_older)]);

    let missing = localrun::Files { videos: vec!["local:zzz".into()], ..Default::default() };
    let error = local_files(&workspace, &missing, &roots).await.err().unwrap();
    assert_eq!(error.0, "The reference file zzz isn't on this device. Locate it in the desktop app and try again");
}

/// 图片产物已写在产物目录里：执行器直接复用，不请求上游
fn write_png(file: &Path) {
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(8, 4, image::Rgb([10, 120, 200])).save(file).unwrap();
}

const TASK: &str = r#"{"tasks":[{"key":"t1","asset":"asset1","project":"My: Proj","payload":{"channel":{"key":"c1","provider":"ark","baseUrl":"https://upstream.invalid"},"kind":"image","prompt":"p"},"files":{}}]}"#;

async fn selected_workspace(name: &str) -> (Arc<Workspace>, PathBuf) {
    let workspace = Arc::new(Workspace::at(scratch(&format!("{name}-data"))));
    let root = scratch(&format!("{name}-root"));

    workspace.choose(root.clone(), false).await.unwrap();

    (workspace, root)
}

fn start(mock: &Mock, store: Arc<MemoryCredentials>, workspace: Arc<Workspace>) -> TaskLoop {
    TaskLoop::start_with(HttpCloud::new(mock), store, Arc::new(Runner::new("test")), workspace, "9.9.9", fast())
}

#[tokio::test]
async fn loop_claims_executes_and_reports() {
    let (workspace, root) = selected_workspace("tasks-loop").await;
    let output = root.join("My_ Proj/images/asset1.png");

    write_png(&output);
    std::fs::write(root.join("My_ Proj/images/.asset1.json"), r#"{"draftId":"d1","elapsed":7}"#).unwrap();

    let mock = Mock::start(|request, n| match request.path.as_str() {
        CLAIM if n == 0 => Reply::Json(200, TASK),
        CLAIM => Reply::Json(200, r#"{"tasks":null}"#),
        // 回报慢一点，期间任务在执行表里
        RESULT => Reply::Slow(Duration::from_millis(250), Box::new(Reply::Json(200, "{}"))),
        _ => Reply::Json(200, r#"{"canceled":false}"#),
    })
    .await;
    let store = MemoryCredentials::with(&[("c1", false), ("c2", true), ("c3", false)]);
    let tasks = start(&mock, store.clone(), workspace.clone());
    let mut status = tasks.subscribe();

    // 认领请求体与旧客户端一致
    let claims = mock.wait(CLAIM, 1).await;
    let body = claims[0].json();

    assert_eq!(body["device"].as_str().unwrap().len(), 24);
    assert_eq!(body["version"], "9.9.9");
    assert_eq!(body["protocol"], 3);
    assert_eq!(body["limit"], 2);
    assert_eq!(body["channels"], json!(["c1", "c3"]));
    assert_eq!(body["rejected"], json!(["c2"]));
    assert_eq!(body["workspace"].as_str().unwrap(), workspace.id(&root).await.unwrap());

    // 执行期间 busy，状态里能看到任务
    wait_until(|| tasks.busy()).await;
    assert_eq!(tasks.status().running, vec!["t1".to_owned()]);
    status.changed().await.unwrap();
    assert_eq!(mock.wait(CLAIM, 2).await[1].json()["limit"], 1);

    let reports = mock.wait(RESULT, 1).await;
    let result: Value = serde_json::from_str(&reports[0].field("result").unwrap()).unwrap();

    assert_eq!(result["device"], body["device"]);
    assert_eq!(result["result"]["succeeded"], true);
    assert_eq!(result["result"]["width"], 8);
    assert_eq!(result["result"]["height"], 4);
    assert_eq!(result["result"]["draftId"], "d1");
    assert_eq!(reports[0].parts("preview"), 1);
    assert_eq!(reports[0].parts("frames"), 0);

    // 回报被接受后任务结束、记录文件删除，产物已登记
    wait_until(|| !tasks.busy()).await;
    assert!(!root.join("My_ Proj/images/.asset1.json").exists());
    assert_eq!(workspace.locate("asset1", None).await.unwrap(), Some(crate::fsutil::normalize(&output)));
    assert_eq!(tasks.status(), TaskStatus::default());

    // 之后的认领不再带这项任务，limit 恢复
    let seen = mock.requests(CLAIM).len();
    let claims = mock.wait(CLAIM, seen + 1).await;
    assert_eq!(claims.last().unwrap().json()["limit"], 2);
    assert_eq!(mock.requests(RESULT).len(), 1);
    assert_eq!(store.rejects.load(Ordering::SeqCst), 0);

    // 执行期间续租
    assert!(!mock.requests("/api/agent/local-tasks/t1/renew").is_empty());

    tasks.stop();
    tokio::time::sleep(Duration::from_millis(100)).await;

    let after = mock.requests(CLAIM).len();
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(mock.requests(CLAIM).len(), after);
}

#[tokio::test]
async fn resumes_staged_output_after_the_same_library_reconnects() {
    let (workspace, root) = selected_workspace("tasks-offline").await;
    let id = workspace.verify(&root).await.unwrap();
    let pending = workspace.data_dir().join("pending").join(&id).join("images/asset1.png");
    let marker = root.join(".shotpoet/workspace");
    let project = root.join("My_ Proj");
    write_png(&pending);
    std::fs::write(record_file(&pending, "asset1"), r#"{"draftId":"saved"}"#).unwrap();

    // 挂载点对应其他资源库时暂停认领
    std::fs::write(&marker, "another").unwrap();
    let mock = Mock::start(|request, n| match request.path.as_str() {
        CLAIM if n == 0 => Reply::Json(200, TASK),
        CLAIM => Reply::Json(200, r#"{"tasks":[]}"#),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let tasks = start(&mock, MemoryCredentials::with(&[("c1", false)]), workspace.clone());
    wait_until(|| matches!(tasks.status().waiting, Some(Waiting::Failed(_)))).await;
    assert!(mock.requests(CLAIM).is_empty());
    assert!(!project.exists());

    // 已认领时项目目录暂时不可写，产物留在本机并继续续租
    std::fs::write(&project, "blocked").unwrap();
    std::fs::write(&marker, id).unwrap();
    tasks.claim_now();
    mock.wait("/api/agent/local-tasks/t1/renew", 1).await;
    assert!(mock.requests(RESULT).is_empty());
    assert!(pending.exists());
    std::fs::remove_file(&project).unwrap();

    let reports = mock.wait(RESULT, 1).await;
    let result: Value = serde_json::from_str(&reports[0].field("result").unwrap()).unwrap();
    assert_eq!(result["result"]["draftId"], "saved");
    assert_eq!(result["result"]["succeeded"], true);
    wait_until(|| !tasks.busy()).await;
    assert!(!pending.exists());
    assert_eq!(workspace.locate("asset1", None).await.unwrap(), Some(crate::fsutil::normalize(&project.join("images/asset1.png"))));
    tasks.stop();
}

#[tokio::test]
async fn loop_reports_missing_references_and_missing_credentials() {
    let (workspace, root) = selected_workspace("tasks-failures").await;
    let _ = root;
    let missing = r#"{"tasks":[{"key":"t1","asset":"asset1","project":"P","payload":{"channel":{"key":"c1"},"kind":"image"},"files":{"references":["local:gone"]}}]}"#;
    let mock = Mock::start(move |request, n| match request.path.as_str() {
        CLAIM if n == 0 => Reply::Json(200, missing),
        CLAIM => Reply::Json(200, r#"{"tasks":[]}"#),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let tasks = start(&mock, MemoryCredentials::with(&[("c1", false)]), workspace.clone());
    let reports = mock.wait(RESULT, 1).await;
    let result: Value = serde_json::from_str(&reports[0].field("result").unwrap()).unwrap();

    assert_eq!(
        result["result"],
        json!({ "succeeded": false, "error": "The reference file gone isn't on this device. Locate it in the desktop app and try again", "missing": true })
    );
    tasks.stop();

    // 渠道的凭证不在本机
    let no_key = r#"{"tasks":[{"key":"t1","asset":"asset1","project":"P","payload":{"channel":{"key":"c9"},"kind":"image"},"files":{}}]}"#;
    let mock = Mock::start(move |request, n| match request.path.as_str() {
        CLAIM if n == 0 => Reply::Json(200, no_key),
        CLAIM => Reply::Json(200, r#"{"tasks":[]}"#),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let tasks = start(&mock, MemoryCredentials::with(&[("c1", false)]), workspace);
    let reports = mock.wait(RESULT, 1).await;
    let result: Value = serde_json::from_str(&reports[0].field("result").unwrap()).unwrap();

    assert_eq!(result["result"], json!({ "succeeded": false, "error": "This channel's API key isn't saved on this device" }));
    tasks.stop();
}

#[tokio::test]
async fn loop_slows_down_for_idle_reasons() {
    // 没有选定根目录
    let mock = Mock::start(|_, _| Reply::Json(200, r#"{"tasks":null}"#)).await;
    let workspace = Arc::new(Workspace::at(scratch("tasks-idle-data")));
    let tasks = start(&mock, MemoryCredentials::with(&[]), workspace.clone());

    wait_until(|| tasks.status().waiting == Some(Waiting::NoRoot)).await;
    assert!(mock.requests(CLAIM).is_empty());
    tasks.stop();

    // 钥匙串不可用
    let root = scratch("tasks-idle-root");
    workspace.choose(root, false).await.unwrap();

    let unavailable = Arc::new(MemoryCredentials { available: false, ..Default::default() });
    let tasks = start(&mock, unavailable, workspace.clone());

    wait_until(|| tasks.status().waiting == Some(Waiting::CredentialsUnavailable)).await;
    assert!(mock.requests(CLAIM).is_empty());
    tasks.stop();

    // 客户端过旧：按 outdated 间隔，只认领一次
    let mock = Mock::start(|_, _| Reply::Json(400, r#"{"message":"Update the app"}"#)).await;
    let tasks = start(&mock, MemoryCredentials::with(&[]), workspace.clone());

    wait_until(|| tasks.status().waiting == Some(Waiting::Outdated)).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(mock.requests(CLAIM).len(), 1);
    tasks.stop();

    // 未登录：按 idle 间隔
    let mock = Mock::start(|_, _| Reply::Json(401, r#"{"message":"Sign in"}"#)).await;
    let tasks = start(&mock, MemoryCredentials::with(&[]), workspace.clone());

    wait_until(|| matches!(tasks.status().waiting, Some(Waiting::Cloud { status: 401, .. }))).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(mock.requests(CLAIM).len(), 1);

    // 立即认领不等间隔
    tasks.claim_now();
    mock.wait(CLAIM, 2).await;
    tasks.stop();
}

#[tokio::test]
async fn rejected_credentials_are_marked_when_the_upstream_refuses() {
    // 渠道的地址与保存凭证时不一致：执行器直接回报失败并标出 rejected，本机把渠道标为失效
    let (workspace, _) = selected_workspace("tasks-rejected").await;
    let moved = r#"{"tasks":[{"key":"t1","asset":"asset1","project":"P","payload":{"channel":{"key":"c1","provider":"ark","baseUrl":"https://other.invalid"},"kind":"image"},"files":{}}]}"#;
    let mock = Mock::start(move |request, n| match request.path.as_str() {
        CLAIM if n == 0 => Reply::Json(200, moved),
        CLAIM => Reply::Json(200, r#"{"tasks":[]}"#),
        _ => Reply::Json(200, "{}"),
    })
    .await;
    let store = MemoryCredentials::with(&[("c1", false)]);
    let tasks = start(&mock, store.clone(), workspace);
    let reports = mock.wait(RESULT, 1).await;
    let result: Value = serde_json::from_str(&reports[0].field("result").unwrap()).unwrap();

    assert_eq!(result["result"]["error"], shotpoet_runner::runner::CHANNEL_MOVED);
    wait_until(|| store.rejects.load(Ordering::SeqCst) == 1).await;
    assert!(store.entries.lock().unwrap()["c1"].0.rejected);

    // 之后的认领把它放进 rejected 而不是 channels
    let claims = mock.wait(CLAIM, 2).await;
    assert_eq!(claims[1].json()["channels"], json!([]));
    assert_eq!(claims[1].json()["rejected"], json!(["c1"]));
    tasks.stop();
}
