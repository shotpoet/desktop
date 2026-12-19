//! ShotPoet 桌面客户端的核心逻辑：站点配置、交接登录、会话与本机凭据

pub mod agent;
pub mod api;
pub mod auth;
pub mod config;
pub mod paths;
pub mod credentials;
pub mod session_file;
pub mod update;
pub mod update_install;
pub mod vault;

use std::sync::LazyLock;

use tokio::runtime::Runtime;

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("shotpoet-io")
        .build()
        .expect("failed to start the async runtime")
});

/// 在客户端的异步运行时里执行任务，返回的句柄可在任意执行器中等待
pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    RUNTIME.spawn(future)
}
