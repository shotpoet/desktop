//! 导出参数：分辨率档位、成片宽高与码率规则，与旧客户端 `exporter.ts` 的 `frameSize`、`exportBitrate` 一致

use std::path::PathBuf;

/// 上传请求须在 95 MB 以内，按 90 MB 留出余量算码率
const SIZE_BUDGET: u64 = 90 * 1024 * 1024;

/// 音频码率（比特每秒）
pub const AUDIO_BITRATE: u64 = 160_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    P720,
    P1080,
    K2,
    K4,
}

impl Resolution {
    /// 短边像素：2K 为 1440，4K 为 2160
    pub fn short_side(self) -> u32 {
        match self {
            Resolution::P720 => 720,
            Resolution::P1080 => 1080,
            Resolution::K2 => 1440,
            Resolution::K4 => 2160,
        }
    }

    /// 目标码率与最低码率（比特每秒）
    fn bitrates(self) -> (u64, u64) {
        match self {
            Resolution::P720 => (4_000_000, 900_000),
            Resolution::P1080 => (6_000_000, 1_500_000),
            Resolution::K2 => (10_000_000, 2_500_000),
            Resolution::K4 => (16_000_000, 5_000_000),
        }
    }

    /// 按界面上的档位名解析：`720p`、`1080p`、`2K`、`4K`
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "720p" => Some(Resolution::P720),
            "1080p" => Some(Resolution::P1080),
            "2K" => Some(Resolution::K2),
            "4K" => Some(Resolution::K4),
            _ => None,
        }
    }
}

/// 成片的宽高：短边等于分辨率档位，长边按画幅（宽高比）取偶数
pub fn frame_size(ratio: f64, resolution: Resolution) -> (u32, u32) {
    let short = f64::from(resolution.short_side());
    let even = |value: f64| ((value / 2.0).round() * 2.0) as u32;

    if ratio >= 1.0 { (even(short * ratio), short as u32) } else { (short as u32, even(short / ratio)) }
}

/// 视频码率：档位的目标码率，时长较长时压到总体积在上限以内；低于最低码率时为 `None`；`local` 为真时成片写在本机，按目标码率编码
pub fn export_bitrate(resolution: Resolution, seconds: f64, local: bool) -> Option<u64> {
    let (target, floor) = resolution.bitrates();

    if local {
        return Some(target);
    }

    let budget = (SIZE_BUDGET * 8) as f64 / seconds.max(1.0);
    let budget = (budget.floor() as i64 - AUDIO_BITRATE as i64).max(0) as u64;

    (budget >= floor).then_some(target.min(budget))
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub resolution: Resolution,
    /// 帧率：24、30 或 60
    pub fps: u32,
    /// 画幅：宽除以高
    pub ratio: f64,
    /// 成片写在本机，不受上传大小的限制
    pub local: bool,
    /// 混音后统一响度到 -14 LUFS，峰值不超过 -1 dBFS
    pub normalize: bool,
    /// ffmpeg 可执行文件；为空时取环境变量 `SHOTPOET_FFMPEG`，再取 `PATH` 里的 `ffmpeg`
    pub ffmpeg: Option<PathBuf>,
}

impl ExportOptions {
    pub fn new(resolution: Resolution, fps: u32, ratio: f64) -> Self {
        Self { resolution, fps, ratio, local: false, normalize: false, ffmpeg: None }
    }
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self::new(Resolution::P1080, 30, 16.0 / 9.0)
    }
}

/// 导出进度：`time` 为已编码的成片时间（秒），`total` 为成片总时长
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub time: f64,
    pub total: f64,
}

impl Progress {
    /// 0 到 1
    pub fn fraction(&self) -> f64 {
        if self.total > 0.0 { (self.time / self.total).clamp(0.0, 1.0) } else { 0.0 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(frame_size(16.0 / 9.0, Resolution::P1080), (1920, 1080));
        assert_eq!(frame_size(9.0 / 16.0, Resolution::P1080), (1080, 1920));
        assert_eq!(frame_size(16.0 / 9.0, Resolution::K2), (2560, 1440));
        assert_eq!(frame_size(1.0, Resolution::K4), (2160, 2160));
        assert_eq!(frame_size(4.0 / 3.0, Resolution::P720), (960, 720));
    }

    #[test]
    fn bitrates() {
        assert_eq!(export_bitrate(Resolution::P1080, 60.0, false), Some(6_000_000));
        assert_eq!(export_bitrate(Resolution::P1080, 10_000.0, true), Some(6_000_000));
        // 900 秒时预算约 0.84 Mbps，低于 720p 的最低码率
        assert_eq!(export_bitrate(Resolution::P720, 900.0, false), None);
        assert!(export_bitrate(Resolution::P720, 600.0, false).is_some_and(|rate| rate < 4_000_000));
        assert_eq!(export_bitrate(Resolution::P1080, 100_000.0, false), None);
    }
}
