//! 导出引擎：把剪辑方案的时间线翻译成 ffmpeg 的 `filter_complex` 并调用 ffmpeg 渲染成 MP4，取代旧客户端基于 WebCodecs 的导出；
//! 不链接 libav，ffmpeg 取环境变量 `SHOTPOET_FFMPEG` 或 `PATH` 里的可执行文件

mod color;
mod error;
mod export;
mod expr;
pub mod graph;
mod mark;
mod options;
mod run;
mod source;
pub mod text;
mod tools;
mod transition;

pub use error::ExportError;
pub use export::{ExportReport, export};
pub use mark::mark_generated;
pub use options::{AUDIO_BITRATE, ExportOptions, Progress, Resolution, export_bitrate, frame_size};
pub use source::{Source, SourceResolver, probe, source_id};
pub use tokio_util::sync::CancellationToken;
pub use tools::Toolchain;
