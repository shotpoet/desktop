//! 把产物缩成预览图与抽帧回报云端：图片缩成长边 `PREVIEW_EDGE` 的 JPEG；视频读出尺寸、帧率与时长，取第一帧作封面，
//! 再从第一帧起每 `FRAME_INTERVAL` 秒抽一帧、至多 `MAX_FRAMES` 帧、长边 `FRAME_EDGE`

use std::{io::Cursor, path::Path};

use image::{DynamicImage, ImageFormat, ImageReader, RgbImage, imageops::FilterType};

use crate::localrun::{FRAME_EDGE, FRAME_INTERVAL, MAX_FRAMES, PREVIEW_EDGE};

/// 可以缩放的原图像素上限，与云端资源库上传图片的上限一致
const MAX_PIXELS: u64 = 50_000_000;

/// 上传到云端的预览图与封面的 JPEG 质量
pub const PREVIEW_QUALITY: u8 = 85;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("识别图片失败：{0}")]
    Detect(String),
    #[error("图片为 {width} x {height}，超过像素上限")]
    TooLarge { width: u32, height: u32 },
    #[error("解码图片失败：{0}")]
    Decode(String),
    #[error("{0}")]
    Encode(String),
    #[error("{0}")]
    Video(String),
}

/// 图片的格式名与尺寸，不解码像素；格式名与 Go 的 `image.DecodeConfig` 一致：`png`、`jpeg`、`webp`、`gif`
pub fn image_config(data: &[u8]) -> Result<(&'static str, u32, u32), String> {
    let reader = ImageReader::new(Cursor::new(data)).with_guessed_format().map_err(|error| error.to_string())?;

    let name = match reader.format() {
        Some(ImageFormat::Png) => "png",
        Some(ImageFormat::Jpeg) => "jpeg",
        Some(ImageFormat::WebP) => "webp",
        Some(ImageFormat::Gif) => "gif",
        _ => return Err("image: unknown format".to_owned()),
    };

    let (width, height) = reader.into_dimensions().map_err(|error| error.to_string())?;

    Ok((name, width, height))
}

/// 把图片等比缩小到长边不超过 `edge`，铺在白底上编码为 JPEG，透明区域显示为白色
pub fn scale(data: &[u8], edge: u32, quality: u8) -> Result<Vec<u8>, Error> {
    let source = decode(data)?;

    encode_jpeg(&resize(&source, edge), quality)
}

/// 识别图片并校验像素上限，防止解码占用过多内存
fn decode(data: &[u8]) -> Result<DynamicImage, Error> {
    let (_, width, height) = image_config(data).map_err(Error::Detect)?;

    if u64::from(width) * u64::from(height) > MAX_PIXELS {
        return Err(Error::TooLarge { width, height });
    }

    image::load_from_memory(data).map_err(|error| Error::Decode(error.to_string()))
}

/// 缩到长边不超过 `edge`，不放大；宽高按四舍五入取整且至少为 1
fn fitted(width: u32, height: u32, edge: u32) -> (u32, u32) {
    let scale = (f64::from(edge) / f64::from(width.max(height))).min(1.0);

    (((f64::from(width) * scale + 0.5) as u32).max(1), ((f64::from(height) * scale + 0.5) as u32).max(1))
}

/// 等比缩小图片，透明区域铺白底
fn resize(source: &DynamicImage, edge: u32) -> RgbImage {
    let (width, height) = fitted(source.width(), source.height(), edge);
    let scaled = image::imageops::resize(&source.to_rgba8(), width, height, FilterType::CatmullRom);
    let mut canvas = RgbImage::from_pixel(width, height, image::Rgb([255, 255, 255]));

    for (x, y, pixel) in scaled.enumerate_pixels() {
        let alpha = u32::from(pixel[3]);
        let target = canvas.get_pixel_mut(x, y);

        for channel in 0..3 {
            target[channel] = ((u32::from(pixel[channel]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
    }

    canvas
}

fn encode_jpeg(image: &RgbImage, quality: u8) -> Result<Vec<u8>, Error> {
    let mut buffer = Vec::new();

    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buffer, quality)
        .encode_image(image)
        .map_err(|error| Error::Encode(error.to_string()))?;

    Ok(buffer)
}

/// 视频产物的解析结果：封面与抽帧为 JPEG；`fps` 超过 240 或读不到时为 0
#[derive(Clone, Debug, Default)]
pub struct VideoDescription {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub seconds: f64,
    pub preview: Vec<u8>,
    pub frames: Vec<Vec<u8>>,
}

/// 解析本机的一个视频文件：读出尺寸、帧率与时长，截取封面与抽帧；读不出画面时报错
pub fn describe_video(path: &Path) -> Result<VideoDescription, Error> {
    use ffmpeg::{format::Pixel, media::Type, software::scaling};
    use ffmpeg_the_third as ffmpeg;

    let video = |error: ffmpeg::Error| Error::Video(error.to_string());
    let no_picture = || Error::Video("The video has no picture".to_owned());

    ffmpeg::init().map_err(video)?;

    let mut input = ffmpeg::format::input(path).map_err(video)?;
    let stream = input.streams().best(Type::Video).ok_or_else(no_picture)?;
    let index = stream.index();
    let time_base = f64::from(stream.time_base());

    let rate = f64::from(stream.avg_frame_rate());
    let fps = if rate.is_finite() && rate > 0.0 && rate <= 240.0 { (rate * 1000.0).round() / 1000.0 } else { 0.0 };

    let container_seconds = input.duration() as f64 / f64::from(ffmpeg::ffi::AV_TIME_BASE);
    let stream_seconds = stream.duration() as f64 * time_base;
    let seconds = if container_seconds > 0.0 { container_seconds } else { stream_seconds.max(0.0) };

    let context = ffmpeg::codec::context::Context::from_parameters(stream.parameters()).map_err(video)?;
    let mut decoder = context.decoder().video().map_err(|error| Error::Video(format!("This device can't decode this video: {error}")))?;
    let (width, height) = (decoder.width(), decoder.height());

    if width == 0 || height == 0 {
        return Err(no_picture());
    }

    // 按封面的尺寸解码，抽帧再从中缩小
    let (sink_width, sink_height) = fitted(width, height, PREVIEW_EDGE);
    let mut scaler = scaling::Context::get(decoder.format(), width, height, Pixel::RGB24, sink_width, sink_height, scaling::Flags::BICUBIC)
        .map_err(video)?;

    // 目标时间：第一帧的时间戳起每 `FRAME_INTERVAL` 秒一帧，除第一帧外须在视频时长之内
    let mut first: Option<f64> = None;
    let mut targets: Vec<f64> = Vec::new();
    let mut taken: Vec<RgbImage> = Vec::new();
    let mut previous: Option<RgbImage> = None;
    let mut decoded = ffmpeg::frame::Video::empty();
    let mut rgb = ffmpeg::frame::Video::empty();

    let mut finished = false;

    // 取 `pts` 之前（含）的最后一帧作目标时间点的画面
    let mut consume =
        |decoded: &ffmpeg::frame::Video, scaler: &mut scaling::Context, rgb: &mut ffmpeg::frame::Video| -> Result<bool, Error> {
            let pts = decoded.timestamp().or(decoded.pts()).unwrap_or(0) as f64 * time_base;
            let start = *first.get_or_insert(pts);

            if targets.is_empty() {
                targets = (0..MAX_FRAMES)
                    .map(|step| start + (step as u32 * FRAME_INTERVAL) as f64)
                    .enumerate()
                    .filter(|(step, target)| *step == 0 || *target < seconds)
                    .map(|(_, target)| target)
                    .collect();
            }

            scaler.run(decoded, rgb).map_err(video)?;
            let current = copy_rgb(rgb, sink_width, sink_height);

            // 当前帧已晚于下一个目标时间点：上一帧就是该时间点的画面
            while taken.len() < targets.len() && pts > targets[taken.len()] + 1e-6 {
                match previous.clone() {
                    Some(frame) => taken.push(frame),
                    None => taken.push(current.clone()),
                }
            }

            previous = Some(current);

            Ok(taken.len() >= targets.len())
        };

    'packets: for (packet_stream, packet) in input.packets().flatten() {
        if packet_stream.index() != index {
            continue;
        }

        decoder.send_packet(&packet).map_err(video)?;

        while decoder.receive_frame(&mut decoded).is_ok() {
            if consume(&decoded, &mut scaler, &mut rgb)? {
                finished = true;
                break 'packets;
            }
        }
    }

    if !finished {
        decoder.send_eof().map_err(video)?;

        while decoder.receive_frame(&mut decoded).is_ok() {
            if consume(&decoded, &mut scaler, &mut rgb)? {
                break;
            }
        }
    }

    // 视频比最后一个目标时间点短时，其余目标取最后一帧
    if let Some(last) = previous {
        while taken.len() < targets.len() {
            taken.push(last.clone());
        }
    }

    let Some(cover) = taken.first() else { return Err(no_picture()) };

    let preview = encode_jpeg(cover, PREVIEW_QUALITY)?;
    let mut frames = Vec::with_capacity(taken.len());

    for frame in &taken {
        let (frame_width, frame_height) = fitted(frame.width(), frame.height(), FRAME_EDGE);
        let small = image::imageops::resize(frame, frame_width, frame_height, FilterType::CatmullRom);

        frames.push(encode_jpeg(&small, PREVIEW_QUALITY)?);
    }

    Ok(VideoDescription { width, height, fps, seconds, preview, frames })
}

/// 把解码后的 RGB24 帧按行复制成连续的图像，去掉行尾的对齐填充
fn copy_rgb(frame: &ffmpeg_the_third::frame::Video, width: u32, height: u32) -> RgbImage {
    let stride = frame.stride(0);
    let data = frame.data(0);
    let row = width as usize * 3;
    let mut pixels = Vec::with_capacity(row * height as usize);

    for line in 0..height as usize {
        pixels.extend_from_slice(&data[line * stride..line * stride + row]);
    }

    RgbImage::from_raw(width, height, pixels).expect("pixel buffer matches the frame size")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn png(width: u32, height: u32, alpha: u8) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(width, height, image::Rgba([200, 0, 0, alpha]));
        let mut buffer = Cursor::new(Vec::new());

        DynamicImage::ImageRgba8(image).write_to(&mut buffer, ImageFormat::Png).unwrap();

        buffer.into_inner()
    }

    #[test]
    fn config_reports_format_and_size() {
        assert_eq!(image_config(&png(40, 30, 255)).unwrap(), ("png", 40, 30));
        assert_eq!(image_config(b"not an image").unwrap_err(), "image: unknown format");
    }

    #[test]
    fn scales_down_to_the_long_edge() {
        let scaled = scale(&png(400, 200, 255), 100, 85).unwrap();
        let (name, width, height) = image_config(&scaled).unwrap();

        assert_eq!((name, width, height), ("jpeg", 100, 50));
    }

    #[test]
    fn never_scales_up() {
        let scaled = scale(&png(30, 20, 255), 2048, 85).unwrap();

        assert_eq!(image_config(&scaled).unwrap(), ("jpeg", 30, 20));
    }

    #[test]
    fn transparent_pixels_become_white() {
        let scaled = scale(&png(8, 8, 0), 8, 95).unwrap();
        let decoded = image::load_from_memory(&scaled).unwrap().to_rgb8();

        assert!(decoded.pixels().all(|pixel| pixel.0.iter().all(|channel| *channel >= 250)));
    }

    #[test]
    fn fitted_rounds_like_go() {
        assert_eq!(fitted(1920, 1080, 1024), (1024, 576));
        assert_eq!(fitted(100, 1, 10), (10, 1));
        assert_eq!(fitted(10, 10, 100), (10, 10));
    }

    #[test]
    fn rejects_garbage() {
        assert!(matches!(scale(b"junk", 100, 85), Err(Error::Detect(_))));
    }

    /// 用 `ffmpeg` 命令行生成一个 `seconds` 秒、25 帧每秒的测试视频，没有 `ffmpeg` 时返回 `None`
    pub(crate) fn sample_video(name: &str, width: u32, height: u32, seconds: u32) -> Option<std::path::PathBuf> {
        let file = std::env::temp_dir().join(format!("shotpoet-thumbnail-{}-{name}.mp4", std::process::id()));
        let status = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y", "-f", "lavfi", "-i"])
            .arg(format!("testsrc=size={width}x{height}:rate=25:duration={seconds}"))
            .args(["-pix_fmt", "yuv420p"])
            .arg(&file)
            .status()
            .ok()?;

        status.success().then_some(file)
    }

    #[test]
    fn describes_a_video_with_a_cover_and_sampled_frames() {
        let Some(file) = sample_video("long", 1280, 720, 14) else { return };
        let video = describe_video(&file).unwrap();
        let _ = std::fs::remove_file(&file);

        assert_eq!((video.width, video.height), (1280, 720));
        assert_eq!(video.fps, 25.0);
        assert!((video.seconds - 14.0).abs() < 0.1, "{}", video.seconds);
        assert_eq!(image_config(&video.preview).unwrap(), ("jpeg", 1280, 720));
        // 第 0、3、6、9、12 秒各一帧，长边 1024
        assert_eq!(video.frames.len(), 5);
        assert!(video.frames.iter().all(|frame| image_config(frame).unwrap() == ("jpeg", 1024, 576)));
        assert_ne!(video.frames[0], video.frames[4]);
    }

    #[test]
    fn a_short_video_gets_fewer_frames_and_a_large_cover_is_scaled() {
        let Some(file) = sample_video("short", 2560, 1440, 4) else { return };
        let video = describe_video(&file).unwrap();
        let _ = std::fs::remove_file(&file);

        assert_eq!(image_config(&video.preview).unwrap(), ("jpeg", 2048, 1152));
        // 第 0、3 秒各一帧，第 6 秒起超出时长
        assert_eq!(video.frames.len(), 2);
    }

    #[test]
    fn rejects_files_that_are_not_videos() {
        let file = std::env::temp_dir().join(format!("shotpoet-thumbnail-{}-bad.mp4", std::process::id()));

        std::fs::write(&file, b"definitely not a video").unwrap();
        let error = describe_video(&file);
        let _ = std::fs::remove_file(&file);

        assert!(matches!(error, Err(Error::Video(_))));
    }
}
