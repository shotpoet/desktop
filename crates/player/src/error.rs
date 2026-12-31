//! 错误类型

use ffmpeg_the_third as ffmpeg;

#[derive(Clone, Debug, thiserror::Error)]
pub enum Error {
    #[error("ffmpeg：{0}")]
    Ffmpeg(String),
    #[error("素材没有视频流")]
    NoVideo,
    #[error("素材没有音频流")]
    NoAudio,
    #[error("音频输出：{0}")]
    Audio(String),
    #[error("{0}")]
    Invalid(String),
    #[error("后台线程已退出")]
    Closed,
}

pub type Result<T> = std::result::Result<T, Error>;

impl From<ffmpeg::Error> for Error {
    fn from(error: ffmpeg::Error) -> Self {
        Error::Ffmpeg(error.to_string())
    }
}
