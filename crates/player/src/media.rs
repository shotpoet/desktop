//! 素材探测

use ffmpeg::media::Type;
use ffmpeg_the_third as ffmpeg;

use crate::{
    error::Result,
    source::{Input, Source},
    task::{self, Pending},
};

/// 素材信息。`width`、`height` 为显示方向的尺寸（已应用旋转元数据，竖屏手机视频为竖向）；
/// `rotation` 为需要顺时针旋转多少度才是正向（0、90、180、270），解码器输出的画面已经转正
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    /// 时长（秒）；图片与读不到时长的素材为 0
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    pub has_video: bool,
    pub rotation: i32,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub audio_sample_rate: u32,
    pub audio_channels: u16,
    /// 静态图片（单帧、没有时长）
    pub is_image: bool,
}

/// 探测素材：本机文件或带请求头的 URL；会阻塞到读完流信息，URL 较慢时用 `probe_async`
pub fn probe(source: &Source) -> Result<MediaInfo> {
    Ok(info_of(&source.open()?))
}

/// 在后台线程探测，返回可 `.await` 的句柄
pub fn probe_async(source: Source) -> Pending<MediaInfo> {
    task::spawn(move || probe(&source))
}

/// 选出用于画面的视频流（排除专辑封面之类的附带图片）
pub(crate) fn video_stream_index(input: &Input) -> Option<usize> {
    let best = input.streams().best(Type::Video)?;

    if best.disposition().contains(ffmpeg::format::stream::Disposition::ATTACHED_PIC) {
        return input
            .streams()
            .filter(|stream| {
                stream.parameters().medium() == Type::Video
                    && !stream.disposition().contains(ffmpeg::format::stream::Disposition::ATTACHED_PIC)
            })
            .map(|stream| stream.index())
            .next();
    }

    Some(best.index())
}

/// 流上显示矩阵给出的旋转，换算为需要顺时针旋转的角度（0、90、180、270）
pub(crate) fn rotation_of(stream: &ffmpeg::format::stream::Stream) -> i32 {
    const LENGTH: usize = 36;

    let parameters = stream.parameters();
    let data = unsafe {
        let parameters = parameters.as_ptr();
        let side = ffmpeg::ffi::av_packet_side_data_get(
            (*parameters).coded_side_data,
            (*parameters).nb_coded_side_data,
            ffmpeg::ffi::AVPacketSideDataType::DISPLAYMATRIX,
        );

        if side.is_null() || (*side).data.is_null() || (*side).size < LENGTH {
            return 0;
        }

        std::slice::from_raw_parts((*side).data, LENGTH)
    };
    let fixed = |index: usize| {
        f64::from(i32::from_ne_bytes([data[index * 4], data[index * 4 + 1], data[index * 4 + 2], data[index * 4 + 3]])) / 65536.0
    };
    // 与 `av_display_rotation_get` 一致：矩阵给出逆时针旋转角
    let counter_clockwise = -fixed(1).atan2(fixed(0)).to_degrees();
    let clockwise = (360.0 - counter_clockwise).rem_euclid(360.0);

    ((clockwise / 90.0).round() as i32 * 90).rem_euclid(360)
}

pub(crate) fn is_image_format(input: &Input) -> bool {
    input.format().name().split(',').any(|name| name == "image2" || name.ends_with("_pipe"))
}

pub(crate) fn info_of(input: &Input) -> MediaInfo {
    let mut info = MediaInfo::default();

    if let Some(index) = video_stream_index(input) {
        let stream = input.stream(index).expect("stream");
        let parameters = stream.parameters();
        let (width, height) = unsafe { ((*parameters.as_ptr()).width.max(0) as u32, (*parameters.as_ptr()).height.max(0) as u32) };
        let rotation = rotation_of(&stream);

        info.has_video = true;
        info.rotation = rotation;
        (info.width, info.height) = if rotation % 180 == 90 { (height, width) } else { (width, height) };
        info.video_codec = Some(parameters.id().name().to_owned());
        info.is_image = is_image_format(input);

        let rate = |rational: ffmpeg::Rational| {
            let value = f64::from(rational);

            if value.is_finite() && value > 0.0 && value <= 1000.0 { value } else { 0.0 }
        };

        info.fps = [rate(stream.avg_frame_rate()), rate(stream.rate())].into_iter().find(|value| *value > 0.0).unwrap_or(0.0);

        if info.is_image {
            info.fps = 0.0;
        }
    }

    if let Some(stream) = input.streams().best(Type::Audio) {
        let parameters = stream.parameters();

        info.has_audio = true;
        info.audio_codec = Some(parameters.id().name().to_owned());
        unsafe {
            info.audio_sample_rate = (*parameters.as_ptr()).sample_rate.max(0) as u32;
            info.audio_channels = (*parameters.as_ptr()).ch_layout.nb_channels.max(0) as u16;
        }
    }

    if !info.is_image {
        let container = input.duration();
        let seconds = if container > 0 { container as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE) } else { 0.0 };

        info.duration = if seconds > 0.0 {
            seconds
        } else {
            // 容器没有时长时取各流时长的最大值
            input
                .streams()
                .filter_map(|stream| {
                    let duration = stream.duration();

                    (duration > 0).then(|| duration as f64 * f64::from(stream.time_base()))
                })
                .fold(0.0, f64::max)
        };
    }

    info
}
