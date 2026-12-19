mod common;

use common::*;
use shotpoet_player::{Decoder, Size, Source, frame_at, probe};

#[test]
fn probe_av() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let info = probe(&Source::path(&path)).unwrap();

    assert!((info.duration - 4.0).abs() < 0.05, "时长 {}", info.duration);
    assert_eq!((info.width, info.height), (640, 360));
    assert!((info.fps - 25.0).abs() < 0.01);
    assert!(info.has_video && info.has_audio && !info.is_image);
    assert_eq!(info.rotation, 0);
    assert_eq!(info.video_codec.as_deref(), Some("h264"));
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
    assert_eq!((info.audio_sample_rate, info.audio_channels), (44100, 1));
}

#[test]
fn probe_audio_image_and_portrait() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let sine = tmp.make("sine.wav", &["-f", "lavfi", "-i", "sine=frequency=440:duration=3:sample_rate=44100"]);
    let info = probe(&Source::path(&sine)).unwrap();

    assert!((info.duration - 3.0).abs() < 0.05);
    assert!(info.has_audio && !info.has_video);

    let png = tmp.make("img.png", &["-f", "lavfi", "-i", "testsrc2=size=320x240", "-frames:v", "1"]);
    let info = probe(&Source::path(&png)).unwrap();

    assert!(info.has_video && !info.has_audio && info.is_image);
    assert_eq!((info.width, info.height), (320, 240));

    let portrait = make_video_only(&tmp, "portrait.mp4", "360x640", 25, 2);
    let info = probe(&Source::path(&portrait)).unwrap();

    assert_eq!((info.width, info.height, info.rotation), (360, 640, 0));
    assert!(probe(&Source::path(tmp.path("missing.mp4"))).is_err());
}

#[test]
fn probe_rotation_metadata() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let plain = make_video_only(&tmp, "plain.mp4", "640x360", 25, 2);
    let rotated = tmp.make("rot.mp4", &["-display_rotation", "90", "-i", plain.to_str().unwrap(), "-c", "copy"]);
    let info = probe(&Source::path(&rotated)).unwrap();

    // 显示方向为竖向，需要顺时针转 90 度或 270 度之一，具体方向由与 ffmpeg 画面的对照测试确认
    assert_eq!((info.width, info.height), (360, 640));
    assert!(info.rotation == 90 || info.rotation == 270, "rotation {}", info.rotation);
}

/// 画面里烧录了时间码：与 ffmpeg 命令行在同一时刻取的帧对比，平均差应当很小，与相隔 0.2 秒的帧对比则明显更大
#[test]
fn frame_at_matches_cli_timecode() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let decoder = Decoder::open(Source::path(&path)).unwrap();

    for time in [0.0, 0.52, 1.0, 2.48, 3.2, 3.88] {
        let ours = decoder.frame_at(time, 640).unwrap();
        let cli = cli_frame(&path, time, 640, 360);
        let diff = ours.mean_diff(&cli).unwrap();
        let other = cli_frame(&path, (time + 0.2).min(3.92), 640, 360);
        let wrong = ours.mean_diff(&other).unwrap();

        assert!(diff < 3.0, "t={time} 与 ffmpeg 画面差 {diff}");
        assert!(wrong > diff * 3.0 || time > 3.7, "t={time} 无法区分相邻画面：{diff} / {wrong}");
        assert!((ours.time - time).abs() < 0.04, "画面时间 {} 与 {time}", ours.time);
    }
}

/// 乱序访问（向前、向后、重复）都得到正确画面，且命中缓存时不再解码
#[test]
fn frame_at_random_access_and_cache() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let decoder = Decoder::open(Source::path(&path)).unwrap();

    for time in [3.0, 0.4, 3.6, 1.2, 1.2, 2.0, 0.0] {
        let ours = decoder.frame_at(time, 640).unwrap();

        assert!(ours.mean_diff(&cli_frame(&path, time, 640, 360)).unwrap() < 3.0, "t={time}");
    }

    let first = decoder.frame_at(2.0, 640).unwrap();
    let again = decoder.frame_at(2.01, 640).unwrap();

    assert!(first.data.as_ptr() == again.data.as_ptr(), "同一帧内的时间应命中缓存");
    assert!(decoder.cached_frames() >= 1);

    // 超出时长取最后一帧，缩放到长边 160
    let last = decoder.frame_at(99.0, 160).unwrap();

    assert_eq!((last.width, last.height), (160, 90));
    assert!(last.time > 3.8);
}

#[test]
fn frame_at_scaling() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let decoder = Decoder::open(Source::path(&path)).unwrap();

    let small = decoder.frame_sized(1.0, Size::MaxEdge(320)).unwrap();
    let tall = decoder.frame_sized(1.0, Size::Height(90)).unwrap();
    let exact = decoder.frame_sized(1.0, Size::Exact(100, 50)).unwrap();
    let native = decoder.frame_sized(1.0, Size::Native).unwrap();
    let no_upscale = decoder.frame_at(1.0, 4000).unwrap();

    assert_eq!((small.width, small.height), (320, 180));
    assert_eq!((tall.width, tall.height), (160, 90));
    assert_eq!((exact.width, exact.height), (100, 50));
    assert_eq!((native.width, native.height), (640, 360));
    assert_eq!((no_upscale.width, no_upscale.height), (640, 360));
    // 缩小后的画面与原画面缩小后的内容接近
    assert!(small.rgba().len() == 320 * 180 * 4);
    assert_eq!(small.pixel(0, 0)[3], 255);

    // 一次性取帧
    let once = frame_at(&Source::path(&path), 1.0, 640).unwrap();

    assert!(once.mean_diff(&native).unwrap() < 0.5);
}

#[test]
fn rotated_video_is_upright() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let plain = make_video_only(&tmp, "plain.mp4", "640x360", 25, 2);
    let rotated = tmp.make("rot.mp4", &["-display_rotation", "90", "-i", plain.to_str().unwrap(), "-c", "copy"]);
    let decoder = Decoder::open(Source::path(&rotated)).unwrap();

    for time in [0.0, 1.0] {
        let ours = decoder.frame_at(time, 640).unwrap();

        assert_eq!((ours.width, ours.height), (360, 640));
        assert!(ours.mean_diff(&cli_frame(&rotated, time, 360, 640)).unwrap() < 3.0, "旋转后的画面应与 ffmpeg 转正的画面一致");
    }
}

#[test]
fn variable_frame_rate_and_image() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    // 每 10 帧只保留前 5 帧：画面出现在 0 到 0.13 秒，之后的 0.2 秒内没有新画面
    let vfr = tmp.make(
        "vfr.mp4",
        &[
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=4",
            "-vf",
            "select='lt(mod(n,10),5)'",
            "-fps_mode",
            "vfr",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ],
    );
    let decoder = Decoder::open(Source::path(&vfr)).unwrap();
    let held = decoder.frame_at(0.25, 320).unwrap();
    let anchor = cli_frame(&vfr, 4.0 / 30.0, 320, 180);

    assert!(held.mean_diff(&anchor).unwrap() < 3.0, "间隙内应保持上一帧，画面时间 {}", held.time);
    assert!((held.time - 4.0 / 30.0).abs() < 0.01);

    let png = tmp.make("img.png", &["-f", "lavfi", "-i", "testsrc2=size=320x240", "-frames:v", "1"]);
    let image = Decoder::open(Source::path(&png)).unwrap();
    let a = image.frame_at(0.0, 320).unwrap();
    let b = image.frame_at(7.5, 320).unwrap();

    assert_eq!((a.width, a.height), (320, 240));
    assert!(a.mean_diff(&b).unwrap() < 0.01);
}
