//! 导出引擎：把剪辑方案的时间线翻译成 ffmpeg 的 `filter_complex` 并调用 ffmpeg 渲染成 MP4，取代旧客户端基于 WebCodecs 的导出；
//! 不链接 libav，ffmpeg 取环境变量 `SHOTPOET_FFMPEG` 或 `PATH` 里的可执行文件

mod color;
mod error;
mod expr;
mod options;
mod source;
mod text;
mod tools;

pub use error::ExportError;
pub use options::{AUDIO_BITRATE, ExportOptions, Progress, Resolution, export_bitrate, frame_size};
pub use source::{Source, SourceResolver, probe, source_id};
pub use tools::Toolchain;
