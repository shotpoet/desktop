mod common;

use common::*;
use shotpoet_editor::{Keyframe, Timeline, Transform};
use shotpoet_player::{Canvas, Clip, Compositor, Fit, Overlay, Source};

/// 纯色视频（H.264，yuv420p 解码后与标称色有少量偏差）
fn solid(tmp: &Tmp, name: &str, color: &str, size: &str) -> std::path::PathBuf {
    tmp.make(
        name,
        &[
            "-f",
            "lavfi",
            "-i",
            &format!("color=c={color}:s={size}:r=25:d=2"),
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-pix_fmt",
            "yuv420p",
        ],
    )
}

fn near(pixel: [u8; 4], expected: [u8; 3], tolerance: u8) -> bool {
    (0..3).all(|channel| pixel[channel].abs_diff(expected[channel]) <= tolerance) && pixel[3] == 255
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];

fn small_green(path: &std::path::Path) -> Clip {
    let mut clip = Clip::new(path);

    clip.layer = 1;
    clip.transform = Transform { scale: 0.5, ..Transform::IDENTITY };

    clip
}

#[test]
fn two_layers_stack() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let red = solid(&tmp, "red.mp4", "red", "320x180");
    let green = solid(&tmp, "green.mp4", "lime", "320x180");
    let mut compositor = Compositor::from_clips(vec![Clip::new(&red), small_green(&green)], 320, 180).unwrap();
    let frame = compositor.render(0.5).unwrap();

    assert_eq!((frame.width, frame.height), (320, 180));
    // 绿色层缩小到一半，居中：x 80..240、y 45..135
    assert!(near(frame.pixel(160, 90), GREEN, 8), "{:?}", frame.pixel(160, 90));
    assert!(near(frame.pixel(100, 50), GREEN, 8));
    assert!(near(frame.pixel(70, 50), RED, 8), "{:?}", frame.pixel(70, 50));
    assert!(near(frame.pixel(10, 10), RED, 8));
    assert!(near(frame.pixel(310, 170), RED, 8));
    assert!(near(frame.pixel(160, 140), RED, 8));
    assert!((frame.time - 0.5).abs() < 1e-9);

    // 层级互换：红色在上，铺满画布，看不到绿色
    let mut swapped = vec![Clip::new(&red), small_green(&green)];

    swapped[0].layer = 2;

    let frame = Compositor::from_clips(swapped, 320, 180).unwrap().render(0.5).unwrap();

    assert!(near(frame.pixel(160, 90), RED, 8));

    // 画面没有变化时不重画：同一帧内的两个时刻
    let (_, changed) = compositor.render_changed(0.51).unwrap();

    assert!(!changed);

    // 超出片段时长后画布只剩背景
    let frame = compositor.render(5.0).unwrap();

    assert!(near(frame.pixel(160, 90), GREEN, 8) || near(frame.pixel(160, 90), RED, 8), "时间超出总时长时取最后一刻");
}

#[test]
fn opacity_position_and_rotation() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let red = solid(&tmp, "red.mp4", "red", "320x180");
    let green = solid(&tmp, "green.mp4", "lime", "320x180");

    // 不透明度 0.5：红绿各占一半
    let mut half = small_green(&green);

    half.opacity = 0.5;

    let frame = Compositor::from_clips(vec![Clip::new(&red), half], 320, 180).unwrap().render(0.5).unwrap();
    let pixel = frame.pixel(160, 90);

    assert!(near(pixel, [127, 127, 0], 10), "{pixel:?}");

    // 向右平移四分之一画布宽：中心到 x=240
    let mut moved = small_green(&green);

    moved.transform.x = 0.25;

    let frame = Compositor::from_clips(vec![Clip::new(&red), moved], 320, 180).unwrap().render(0.5).unwrap();

    assert!(near(frame.pixel(240, 90), GREEN, 8));
    assert!(near(frame.pixel(100, 90), RED, 8));
    assert!(near(frame.pixel(310, 90), GREEN, 8) || near(frame.pixel(310, 90), RED, 8));
    // 绿色层 x 160..320，y 45..135
    assert!(near(frame.pixel(170, 50), GREEN, 8));
    assert!(near(frame.pixel(170, 40), RED, 8));

    // 单层等大画面向右平移四分之一，左侧露出背景
    let mut shifted = Clip::new(&green);

    shifted.transform.x = 0.25;

    let frame = Compositor::from_clips(vec![shifted], 320, 180).unwrap().render(0.5).unwrap();

    assert_eq!(frame.pixel(79, 90), [0, 0, 0, 255]);
    assert!(near(frame.pixel(80, 90), GREEN, 8));

    // 顺时针转 90 度：160x90 的矩形变成竖条，x 115..205、y 10..170
    let mut turned = small_green(&green);

    turned.transform.rotation = 90.0;

    let frame = Compositor::from_clips(vec![Clip::new(&red), turned], 320, 180).unwrap().render(0.5).unwrap();

    assert!(near(frame.pixel(160, 20), GREEN, 8), "{:?}", frame.pixel(160, 20));
    assert!(near(frame.pixel(100, 90), RED, 8), "{:?}", frame.pixel(100, 90));
    assert!(near(frame.pixel(160, 175), RED, 8));

    // 关键帧：不透明度从 0 到 1，片段时间 1 秒处为 1
    let mut fading = small_green(&green);

    fading.keyframes.insert("opacity".into(), vec![Keyframe { t: 0.0, v: 0.0, ease: None }, Keyframe { t: 1.0, v: 1.0, ease: None }]);

    let mut compositor = Compositor::from_clips(vec![Clip::new(&red), fading], 320, 180).unwrap();

    assert!(near(compositor.render(0.0).unwrap().pixel(160, 90), RED, 8));
    assert!(near(compositor.render(0.5).unwrap().pixel(160, 90), [127, 127, 0], 12));
    assert!(near(compositor.render(1.0).unwrap().pixel(160, 90), GREEN, 8));
}

#[test]
fn fit_modes_letterbox_and_cover() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let tall = solid(&tmp, "tall.mp4", "red", "90x160");
    // contain：竖屏画面放进 320x180，左右留黑边
    let frame = Compositor::from_clips(vec![Clip::new(&tall)], 320, 180).unwrap().render(0.5).unwrap();

    assert!(near(frame.pixel(160, 90), RED, 8));
    assert!(near(frame.pixel(10, 90), [0, 0, 0], 2));
    assert!(near(frame.pixel(310, 90), [0, 0, 0], 2));

    // cover：铺满，没有黑边
    let mut cover = Clip::new(&tall);

    cover.fit = Fit::Cover;

    let frame = Compositor::from_clips(vec![cover], 320, 180).unwrap().render(0.5).unwrap();

    assert!(near(frame.pixel(5, 5), RED, 8));
    assert!(near(frame.pixel(315, 175), RED, 8));
}

struct Dot;

impl Overlay for Dot {
    fn draw(&mut self, time: f64, canvas: &mut Canvas) {
        canvas.fill_rect(0, 0, 4, 4, [255, 255, 255, 255]);
        // 半透明的蓝色块，位置随时间变化
        canvas.fill_rect((time * 100.0) as i32, 100, 10, 10, [0, 0, 255, 128]);
    }
}

#[test]
fn overlay_hook() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let red = solid(&tmp, "red.mp4", "red", "320x180");
    let mut compositor = Compositor::from_clips(vec![Clip::new(&red)], 320, 180).unwrap();

    compositor.add_overlay(Box::new(Dot));

    let frame = compositor.render(0.5).unwrap();

    assert_eq!(frame.pixel(1, 1), [255, 255, 255, 255]);
    assert!(frame.pixel(55, 105)[2] > 100 && frame.pixel(55, 105)[0] > 100, "{:?}", frame.pixel(55, 105));
    assert!(near(frame.pixel(200, 50), RED, 8));
}

/// 直接接收编辑器的时间线：主轨一段红色、叠加轨在 0.5 秒起出现缩小的绿色
#[test]
fn timeline_input() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let red = solid(&tmp, "red.mp4", "red", "320x180");
    let green = solid(&tmp, "green.mp4", "lime", "320x180");
    let timeline: Timeline = serde_json::from_str(
        r#"{"tracks":[
            {"key":"v2","kind":"video","items":[{"key":"b","upload":"green.mp4","start":0.5,"transform":{"x":0,"y":0,"scale":0.5,"rotation":0},"in":0,"out":1}]},
            {"key":"main","kind":"video","main":true,"items":[{"key":"a","upload":"red.mp4"}]},
            {"key":"t","kind":"text","items":[{"key":"x","start":0,"duration":1,"text":"字幕"}]}
        ]}"#,
    )
    .unwrap();
    let resolve = |item: &shotpoet_editor::Item| match item.upload.as_deref() {
        Some("red.mp4") => Some(Source::path(&red)),
        Some("green.mp4") => Some(Source::path(&green)),
        _ => None,
    };
    let mut compositor = Compositor::from_timeline(&timeline, resolve, 320, 180).unwrap();

    assert!((compositor.duration() - 2.0).abs() < 0.1);
    assert!(near(compositor.render(0.25).unwrap().pixel(160, 90), RED, 8));
    assert!(near(compositor.render(0.75).unwrap().pixel(160, 90), GREEN, 8));
    assert!(near(compositor.render(0.75).unwrap().pixel(10, 10), RED, 8));
    // 叠加片段 0.5 到 1.5 秒，之后又只有红色
    assert!(near(compositor.render(1.75).unwrap().pixel(160, 90), RED, 8));
}
