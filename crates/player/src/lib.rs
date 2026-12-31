//! ShotPoet 桌面客户端的媒体解码与播放引擎，与界面框架无关：画面用 RGBA 字节与宽高表达，
//! 所有解码都在专用线程里完成，接口是 `Send + Sync` 的同步句柄加通道，不依赖特定的异步运行时

pub mod audio;
pub mod compositor;
mod effects;
pub mod error;
pub mod filmstrip;
pub mod frame;
pub mod media;
pub mod player;
pub mod sequence;
pub mod source;
pub mod task;
pub mod video;

pub use audio::{AudioReader, waveform, waveform_async};
pub use compositor::{Canvas, Compositor, Overlay};
pub use error::{Error, Result};
pub use filmstrip::{filmstrip, filmstrip_async};
pub use frame::{Frame, Size};
pub use media::{MediaInfo, probe, probe_async};
pub use player::{Player, PlayerOptions, PlayerState, PlayerStats, silence};
pub use sequence::{Clip, Fit, Sequence};
pub use source::Source;
pub use task::{Pending, spawn};
pub use video::{Decoder, DecoderOptions, frame_at};
