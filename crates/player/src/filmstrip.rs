//! 视频抽帧缩略图条

use crate::{
    error::Result,
    frame::{Frame, Size},
    source::Source,
    task::{self, Pending},
    video::{Decoder, DecoderOptions},
};

impl Decoder {
    /// 在素材时长内等距取 `count` 帧（每格取格子中点的画面），高度为 `height`，宽度按比例；
    /// 静态图片得到 `count` 份同一画面
    pub fn filmstrip(&self, count: usize, height: u32) -> Result<Vec<Frame>> {
        let info = self.info();
        let size = Size::Height(height);

        if info.is_image || info.duration <= 0.0 {
            let frame = self.frame_sized(0.0, size)?;

            return Ok(vec![frame; count]);
        }

        // 先发出全部请求再依次收取，解码线程按时间顺序连续向前解码
        let pending: Vec<_> = (0..count).map(|index| self.request((index as f64 + 0.5) / count as f64 * info.duration, size)).collect();

        pending.into_iter().map(Pending::wait).collect()
    }
}

/// 视频抽帧缩略图条：等距取 `count` 帧，高度为 `height`
pub fn filmstrip(source: &Source, count: usize, height: u32) -> Result<Vec<Frame>> {
    Decoder::open_with(source.clone(), DecoderOptions { cache_frames: 2, ..DecoderOptions::default() })?.filmstrip(count, height)
}

/// 在后台线程抽帧
pub fn filmstrip_async(source: Source, count: usize, height: u32) -> Pending<Vec<Frame>> {
    task::spawn(move || filmstrip(&source, count, height))
}
