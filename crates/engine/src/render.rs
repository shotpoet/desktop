//! 渲染：画面写成不带声音的 MP4，声音混成 WAV，由调用方合到一起

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use concat_export::{ColorSpace, ExportRequest, audio_pieces};
use concat_host::export::run;
use concat_media::{ColorRange, RateMode, VideoCodec, audio::mix_to_file_until};

use crate::error::{Error, Result};
use crate::scene::{Scene, sounds};

impl Scene {
    /// 渲染画面，`bitrate` 为平均码率（比特每秒），`progress` 收到已完成的比例
    pub fn render_picture(&self, output: &Path, bitrate: u64, cancel: &AtomicBool, mut progress: impl FnMut(f64)) -> Result<()> {
        let mut clips = self.list(None);

        for clip in &mut clips {
            clip.muted = true;
            clip.has_audio = Some(false);
        }

        let request = ExportRequest {
            output: output.to_string_lossy().into_owned(),
            width: self.width,
            height: self.height,
            rate_num: i64::from(self.fps),
            rate_den: 1,
            crf: 18,
            preset: "fast".to_owned(),
            codec: VideoCodec::H264,
            ten_bit: false,
            rate_mode: RateMode::Average,
            bitrate_kbps: (bitrate / 1000) as u32,
            color_range: ColorRange::Limited,
            color_space: ColorSpace::Sdr,
            hdr: false,
            canvas: [0, 0, 0, 255],
            clips,
            effect_time_offset: 0.0,
            resume: None,
        };

        run(&request, cancel, |step| progress(step.frame as f64 / step.total.max(1) as f64))?;

        Ok(())
    }

    /// 把声音混成 48 kHz 立体声的 WAV，`gain` 乘在每个片段的音量上；没有片段发声时不写文件，返回 `false`
    pub fn mix(&self, output: &Path, gain: f64, cancel: &AtomicBool) -> Result<bool> {
        let mut clips: Vec<_> = self.clips().filter(|clip| sounds(clip)).cloned().collect();

        if clips.is_empty() {
            return Ok(false);
        }

        for clip in &mut clips {
            clip.volume *= gain;

            for key in clip.animation.iter_mut().filter(|key| key.property == "volume") {
                key.value *= gain;
            }
        }

        let pieces: Vec<_> = clips.iter().flat_map(audio_pieces).collect();

        match mix_to_file_until(&pieces, &[], self.duration, output, &|| cancel.load(Ordering::Relaxed)) {
            Ok(()) => Ok(true),
            Err(concat_media::Error::Cancelled) => Err(Error::Cancelled),
            Err(error) => Err(Error::Engine(error.to_string())),
        }
    }
}
