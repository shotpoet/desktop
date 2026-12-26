use std::io;

/// 工作区操作的错误，不带本机路径之外的敏感信息
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("workspace is not selected")]
    NotSelected,
    #[error("the selected library is unavailable or has changed")]
    Unavailable,
    #[error("this library belongs to another workspace")]
    DifferentScope,
    #[error("invalid asset id")]
    InvalidAsset,
    #[error("file is outside the workspace")]
    Outside,
    #[error("the file index is locked by another device")]
    Locked,
    #[error("the export is not staged")]
    NotStaged,
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("invalid json: {0}")]
    Json(#[from] serde_json::Error),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
