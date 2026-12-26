use super::*;
use crate::testing::{HttpCloud, Mock, Reply, scratch, wait_until};

const LIST: &str = "/api/generations";

fn fast() -> SaverTiming {
    SaverTiming { poll: Duration::from_millis(30), idle: Duration::from_millis(300), retry: Duration::from_millis(150) }
}

async fn selected(name: &str) -> (Arc<Workspace>, PathBuf) {
    let workspace = Arc::new(Workspace::at(scratch(&format!("{name}-data"))));
    let root = scratch(&format!("{name}-root"));

    workspace.choose(root.clone(), false).await.unwrap();

    (workspace, root)
}

#[test]
fn direct_path_only_accepts_site_paths() {
    assert_eq!(direct_path("/api/files/a.png").as_deref(), Some("/api/files/a.png?direct=1"));
    assert_eq!(direct_path("/api/files/a.png?x=1&direct=0").as_deref(), Some("/api/files/a.png?x=1&direct=1"));
    assert_eq!(direct_path("https://evil.invalid/a.png"), None);
    assert_eq!(direct_path("//evil.invalid/a.png"), None);
    assert_eq!(direct_path("a.png"), None);
}

#[test]
fn creation_time_is_compared_in_milliseconds() {
    assert_eq!(parse_millis("1970-01-01T00:00:01.500Z"), Some(1500));
    assert_eq!(parse_millis("2026-01-01T02:00:00+02:00"), parse_millis("2026-01-01T00:00:00Z"));
    assert_eq!(parse_millis("yesterday"), None);
}

const GENERATIONS: &str = r#"[
  {"kind":"image","createdAt":"2099-01-01T00:00:00Z","agent":{"key":"a","name":"Proj: One"},"outputs":[
    {"id":"img1","status":"succeeded","file":"/api/files/img1.PNG?x=1"},
    {"id":"vid1","kind":"video","status":"succeeded","file":"/api/files/vid1.mp4"},
    {"id":"aud1","kind":"audio","status":"succeeded","file":"/api/files/aud1"},
    {"id":"gone","status":"succeeded","file":"/api/files/gone.png","deletedAt":"2099-01-02T00:00:00Z"},
    {"id":"pending","status":"running","file":"/api/files/pending.png"},
    {"id":"local","status":"succeeded"}
  ]},
  {"kind":"image","createdAt":"2099-01-01T00:00:00Z","outputs":[{"id":"noagent","status":"succeeded","file":"/api/files/noagent.png"}]},
  {"kind":"image","createdAt":"2000-01-01T00:00:00Z","agent":{"key":"a","name":"Proj: One"},"outputs":[{"id":"older","status":"succeeded","file":"/api/files/older.png"}]}
]"#;

#[tokio::test]
async fn downloads_new_agent_outputs_two_at_a_time_and_registers_them() {
    let (workspace, root) = selected("saving-flow").await;
    let mock = Mock::start(|request, _| {
        if request.path.starts_with(LIST) {
            Reply::Json(200, GENERATIONS)
        } else {
            Reply::Slow(Duration::from_millis(150), Box::new(Reply::Bytes(200, request.path.as_bytes().to_vec())))
        }
    })
    .await;
    let saver = Saver::start_with(HttpCloud::new(&mock), workspace.clone(), fast());

    wait_until(|| ["img1", "vid1", "aud1"].iter().all(|asset| root.join(".shotpoet/assets").join(asset).exists())).await;

    let folder = root.join("Proj_ One");
    assert_eq!(std::fs::read(folder.join("images/img1.png")).unwrap(), b"/api/files/img1.PNG?x=1&direct=1");
    assert_eq!(std::fs::read(folder.join("videos/vid1.mp4")).unwrap(), b"/api/files/vid1.mp4?direct=1");
    assert_eq!(std::fs::read(folder.join("audio/aud1.mp3")).unwrap(), b"/api/files/aud1?direct=1");
    assert_eq!(workspace.locate("img1", None).await.unwrap(), Some(crate::fsutil::normalize(&folder.join("images/img1.png"))));
    assert_eq!(mock.max_concurrent("/api/files"), 2);

    // 已删除、未完成、原文件不在云端、不属于 Agent 项目与起点之前的产物都不下载，下载过的不再下载
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert_eq!(mock.requests("/api/files").len(), 3);
    assert!(
        std::fs::read_dir(folder.join("images")).unwrap().all(|entry| !entry.unwrap().file_name().to_string_lossy().ends_with(".part"))
    );
    assert_eq!(saver.status(), SaverStatus::default());
    assert!(mock.requests(LIST)[0].path.contains("limit=100"));

    saver.stop();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_downloads_are_retried_later_without_leftovers() {
    let (workspace, root) = selected("saving-retry").await;
    let one = r#"[{"kind":"image","createdAt":"2099-01-01T00:00:00Z","agent":{"key":"a","name":"P"},"outputs":[{"id":"img1","status":"succeeded","file":"/api/files/img1.png"}]}]"#;
    let mock = Mock::start(move |request, n| {
        if request.path.starts_with(LIST) {
            Reply::Json(200, one)
        } else if n == 0 {
            Reply::Json(500, r#"{"message":"storage down"}"#)
        } else {
            Reply::Bytes(200, b"png".to_vec())
        }
    })
    .await;
    let saver = Saver::start_with(HttpCloud::new(&mock), workspace.clone(), fast());

    // 第一次失败后记下重试时刻，期间不重复请求
    wait_until(|| saver.status().failed == 1).await;
    assert_eq!(mock.requests("/api/files").len(), 1);
    assert!(!root.join("P/images/img1.png").exists());
    assert!(!root.join("P/images/img1.png.part").exists());

    wait_until(|| root.join("P/images/img1.png").exists() && root.join(".shotpoet/assets/img1").exists()).await;
    assert_eq!(std::fs::read(root.join("P/images/img1.png")).unwrap(), b"png");
    assert_eq!(mock.requests("/api/files").len(), 2);
    wait_until(|| saver.status() == SaverStatus::default()).await;

    saver.stop();
}

#[tokio::test]
async fn rate_limit_pauses_the_whole_download_queue() {
    let (workspace, _) = selected("saving-limited").await;
    let mock =
        Mock::start(|request, _| if request.path.starts_with(LIST) { Reply::Json(200, GENERATIONS) } else { Reply::Json(429, "{}") }).await;
    let saver = Saver::start_with(HttpCloud::new(&mock), workspace, fast());

    wait_until(|| saver.status().failed > 0 && saver.status().pending > 0).await;
    tokio::time::sleep(fast().retry * 2).await;
    assert!(mock.requests("/api/files").len() <= MAX_DOWNLOADS);
    assert!(saver.status().pending > 0);
    saver.stop();
}

#[tokio::test]
async fn existing_local_files_are_not_downloaded_and_foreign_addresses_are_refused() {
    let (workspace, root) = selected("saving-skip").await;
    let list = r#"[{"kind":"image","createdAt":"2099-01-01T00:00:00Z","agent":{"key":"a","name":"P"},"outputs":[
        {"id":"have","status":"succeeded","file":"/api/files/have.png"},
        {"id":"evil","status":"succeeded","file":"https://evil.invalid/evil.png"}]}]"#;
    let have = root.join("P/images/have.png");

    std::fs::create_dir_all(have.parent().unwrap()).unwrap();
    std::fs::write(&have, b"mine").unwrap();
    workspace.register("have", &have, None).await.unwrap();

    let mock = Mock::start(move |_, _| Reply::Json(200, list)).await;
    let saver = Saver::start_with(HttpCloud::new(&mock), workspace, fast());

    wait_until(|| saver.status().failed == 1).await;
    assert!(mock.requests("/api/files").is_empty());
    assert_eq!(std::fs::read(&have).unwrap(), b"mine");

    saver.stop();
}

#[tokio::test]
async fn polling_slows_down_without_a_root_or_a_session() {
    let workspace = Arc::new(Workspace::at(scratch("saving-idle-data")));
    let mock = Mock::start(|_, _| Reply::Json(401, r#"{"message":"Sign in"}"#)).await;
    let saver = Saver::start_with(HttpCloud::new(&mock), workspace.clone(), fast());

    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(mock.requests(LIST).is_empty());

    // 选定根目录后立即读取一次，被拒绝后放慢到 idle 间隔
    workspace.choose(scratch("saving-idle-root"), false).await.unwrap();
    saver.now();
    mock.wait(LIST, 1).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(mock.requests(LIST).len(), 1);

    saver.stop();
}

#[tokio::test]
async fn team_sync_resumes_after_reconnect_and_finds_older_canvas_versions() {
    let (workspace, root) = selected("sync-team").await;
    let offline = root.with_extension("offline");
    tokio::fs::rename(&root, &offline).await.unwrap();
    let latest: Vec<_> =
        (0..RECENT_LIMIT).map(|i| serde_json::json!({"key": format!("g{i}"), "createdAt":"2099-01-02T00:00:00Z","outputs":[]})).collect();
    let mock = Mock::start(move |request, _| match request.path.as_str() {
        "/api/workspace" => Reply::Json(200, r#"{"key":"team1"}"#),
        "/api/generations?limit=100" => Reply::Bytes(200, serde_json::to_vec(&latest).unwrap()),
        "/api/generations?limit=100&before=g0" => Reply::Json(
            200,
            r#"[
            {"key":"old","member":{"self":false},"kind":"audio","createdAt":"2099-01-01T00:00:00Z","outputs":[
                {"id":"sound","status":"succeeded","file":"/api/files/sound.mp3"},
                {"id":"../escape","status":"succeeded","file":"/api/files/invalid.png"}
            ]}
        ]"#,
        ),
        "/api/canvas/projects" => Reply::Json(200, r#"[{"slug":"board","name":"Film","updatedAt":4070908800000}]"#),
        "/api/canvas/projects/board?team=team1" => Reply::Json(200, r#"{"nodes":[{"kind":"generation","versions":["old","new"]}]}"#),
        "/api/files/sound.mp3?direct=1" => Reply::Bytes(200, b"audio".to_vec()),
        _ => Reply::Json(404, "{}"),
    })
    .await;
    let cloud = HttpCloud::new(&mock);
    let saver = Saver::start_scoped(cloud.clone(), workspace.clone(), fast(), Some("team1".to_owned()));
    wait_until(|| saver.status().offline).await;
    assert!(!root.exists());
    tokio::fs::rename(&offline, &root).await.unwrap();
    wait_until(|| root.join(".shotpoet/assets/sound").exists()).await;
    assert_eq!(tokio::fs::read(root.join("Film/audio/sound.mp3")).await.unwrap(), b"audio");
    assert_eq!(mock.requests("/api/files/").len(), 1);
    saver.stop();

    let other = Saver::start_scoped(cloud, workspace, fast(), Some("team2".to_owned()));
    wait_until(|| other.status().unavailable).await;
    assert_eq!(mock.requests("/api/files/").len(), 1);
    other.stop();
}
