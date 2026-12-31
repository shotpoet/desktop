//! 导出：引擎渲染画面与声音，再用 ffmpeg 统一响度并封装成 MP4；ffmpeg 取环境变量 `SHOTPOET_FFMPEG`、应用旁边或 `PATH` 里的可执行文件

mod error;
mod export;
mod mark;
mod options;
mod run;
mod source;
mod tools;

pub use error::ExportError;
pub use export::{ExportReport, export};
pub use mark::mark_generated;
pub use options::{AUDIO_BITRATE, ExportOptions, Progress, Resolution, export_bitrate, frame_size};
pub use shotpoet_engine::Source;
pub use source::{SourceResolver, probe, source_id};
pub use tokio_util::sync::CancellationToken;
pub use tools::Toolchain;
