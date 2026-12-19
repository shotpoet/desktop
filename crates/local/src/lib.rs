//! 桌面客户端的本机目录与本地任务：根目录与资产登记（`workspace`）、云端产物下载（`saving`）、本地任务的认领与回报（`tasks`）；
//! 移植自旧客户端的 `workspace.ts`、`saving.ts` 与 `tasks.ts`，在进程内与 `shotpoet-runner` 对接

pub mod cloud;
pub mod device;
pub mod error;
mod fsutil;
pub mod workspace;

pub use cloud::{Cloud, CloudError, Credentials, FormParts};
pub use error::{Error, Result};
pub use workspace::{Chosen, Committed, FileKind, LockTiming, Workspace};
