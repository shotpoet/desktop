//! `--user-data-dir` 生效后，本机工作区的数据目录取指定目录（覆盖在进程内只能设置一次，所以单独一个测试文件）

use shotpoet_core::paths;
use shotpoet_local::workspace::Workspace;

#[test]
fn workspace_follows_the_data_dir() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("custom");

    paths::init_from_arguments([format!("--user-data-dir={}", dir.display())]);

    assert_eq!(Workspace::open().data_dir(), dir);
}
