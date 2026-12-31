//! 导出错误

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExportError {
    /// 时间线没有可导出的内容
    #[error("the timeline has nothing to export")]
    Empty,
    /// 缺少 ffmpeg、需要的滤镜或编码器，或参数不受支持
    #[error("unsupported: {0}")]
    Unsupported(String),
    /// 时长太长，按上传体积上限算出的码率低于最低码率
    #[error("the timeline is too long for the upload size budget")]
    TooLong,
    /// 素材解析不到或本地文件不存在
    #[error("missing source: {0}")]
    Missing(String),
    /// ffmpeg 失败，内容为它输出的尾部日志
    #[error("ffmpeg failed: {0}")]
    Ffmpeg(String),
    /// 引擎渲染失败
    #[error("{0}")]
    Engine(String),
    /// 调用方取消
    #[error("the export was cancelled")]
    Cancelled,
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

impl From<shotpoet_engine::Error> for ExportError {
    fn from(error: shotpoet_engine::Error) -> Self {
        match error {
            shotpoet_engine::Error::Cancelled => ExportError::Cancelled,
            shotpoet_engine::Error::Font => ExportError::Unsupported(error.to_string()),
            other => ExportError::Engine(other.to_string()),
        }
    }
}
