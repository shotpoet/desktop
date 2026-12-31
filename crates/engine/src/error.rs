//! 引擎错误

use thiserror::Error;

#[derive(Debug, Error)]
pub enum Error {
    #[error("the render was cancelled")]
    Cancelled,
    /// 系统没有能用的字体
    #[error("no usable system font for text")]
    Font,
    /// 自带效果包没有装上
    #[error("effects: {0}")]
    Effects(String),
    /// 解码、合成、混音或编码失败
    #[error("engine: {0}")]
    Engine(String),
    #[error("image: {0}")]
    Image(#[from] image::ImageError),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<concat_core::Halt> for Error {
    fn from(halt: concat_core::Halt) -> Self {
        match halt {
            concat_core::Halt::Cancelled => Error::Cancelled,
            concat_core::Halt::Failed(reason) => Error::Engine(reason),
        }
    }
}
