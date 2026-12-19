//! 桌面客户端的本机目录与本地任务：根目录与资产登记（`workspace`）、云端产物下载（`saving`）、本地任务的认领与回报（`tasks`）；
//! 移植自旧客户端的 `workspace.ts`、`saving.ts` 与 `tasks.ts`，在进程内与 `shotpoet-runner` 对接

pub mod cloud;
pub mod device;
pub mod error;
mod fsutil;
pub mod saving;
pub mod tasks;
pub mod workspace;

#[cfg(test)]
mod testing;

pub use cloud::{Cloud, CloudError, Credentials, FormParts};
pub use error::{Error, Result};
pub use saving::{Saver, SaverStatus, SaverTiming};
pub use tasks::{TaskLoop, TaskStatus, TaskTiming, Waiting};
pub use workspace::{Chosen, Committed, FileKind, LockTiming, Workspace};

/// 在当前的异步运行时里执行后台任务，没有运行时（界面线程）时用客户端自己的运行时
pub(crate) fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    match tokio::runtime::Handle::try_current() {
        Ok(handle) => handle.spawn(future),
        Err(_) => shotpoet_core::spawn(future),
    }
}
