//! `--user-data-dir` 生效后，会话与渠道凭证都落在指定目录（覆盖在进程内只能设置一次，所以单独一个测试文件）

use shotpoet_core::{credentials::Store, paths, session_file};

#[test]
fn session_and_credentials_follow_the_data_dir() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("custom");

    assert_eq!(paths::init_from_arguments(["shotpoet", "--user-data-dir", dir.to_str().unwrap()]), Some(dir.clone()));
    assert_eq!(paths::data_dir(), dir);

    session_file::set("token-1").unwrap();
    assert_eq!(std::fs::read_to_string(dir.join("session")).unwrap(), "token-1");
    assert_eq!(session_file::get().as_deref(), Some("token-1"));
    session_file::remove().unwrap();
    assert!(!dir.join("session").exists());

    std::fs::write(dir.join("credentials.json"), r#"{"ch1":{"provider":"comfyui","baseUrl":"http://127.0.0.1:8188"}}"#).unwrap();
    let entries = Store::open().list().unwrap();
    assert_eq!(entries["ch1"].provider, "comfyui");
}
