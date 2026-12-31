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

const BLUE: [u8; 3] = [0, 0, 255];

/// 由 JSON 时间线合成，素材名即本机文件名
fn composed(tmp: &Tmp, json: &str) -> Compositor {
    let timeline: Timeline = serde_json::from_str(json).unwrap();

    Compositor::from_timeline(&timeline, |item| item.upload.as_ref().map(|name| Source::path(tmp.path(name))), 320, 180).unwrap()
}

fn picture(tmp: &Tmp, name: &str, color: &str, size: &str) {
    tmp.make(name, &["-f", "lavfi", "-i", &format!("color=c={color}:s={size}:d=1"), "-frames:v", "1"]);
}

/// 11 种主轨转场在中点的画面，与导出（`shotpoet-exporter` 的 `transition_shapes`）使用同一张表
#[test]
fn transition_shapes() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let mixed = [128, 0, 128];

    picture(&tmp, "red.png", "red", "640x360");
    picture(&tmp, "blue.png", "blue", "640x360");

    // 转场、左、右、上、下、中心在中点的颜色
    let cases = [
        ("fade", [mixed; 5]),
        ("black", [[0; 3]; 5]),
        ("white", [[255; 3]; 5]),
        ("slideLeft", [RED, BLUE, RED, RED, RED]),
        ("slideRight", [BLUE, RED, BLUE, BLUE, BLUE]),
        ("slideUp", [RED, RED, RED, BLUE, RED]),
        ("slideDown", [BLUE, BLUE, BLUE, RED, BLUE]),
        ("wipeLeft", [RED, BLUE, RED, RED, RED]),
        ("wipeRight", [BLUE, RED, BLUE, BLUE, BLUE]),
        ("circle", [RED, RED, BLUE, BLUE, BLUE]),
        ("zoom", [mixed; 5]),
    ];

    for (kind, colors) in cases {
        let mut compositor = composed(
            &tmp,
            &format!(
                r#"{{"tracks":[{{"key":"main","kind":"video","main":true,"items":[
                    {{"key":"a","upload":"red.png","duration":2,"transition":{{"kind":"{kind}","duration":1}}}},
                    {{"key":"b","upload":"blue.png","duration":2}}
                ]}}]}}"#
            ),
        );
        let frame = compositor.render(1.5).unwrap();

        for (expected, (x, y)) in colors.into_iter().zip([(16, 81), (304, 81), (144, 9), (144, 171), (144, 81)]) {
            assert!(near(frame.pixel(x, y), expected, 12), "{kind} ({x}, {y}): {:?} != {expected:?}", frame.pixel(x, y));
        }

        for (time, expected) in [(0.9, RED), (2.1, BLUE)] {
            assert!(near(compositor.render(time).unwrap().pixel(144, 81), expected, 12), "{kind} {time}");
        }
    }
}

/// 叠加画面按形状进出、露出下面的主轨；滑动时画布以外的部分不出现
#[test]
fn overlay_edges() {
    require_ffmpeg!();

    let tmp = Tmp::new();

    picture(&tmp, "red.png", "red", "640x360");
    picture(&tmp, "blue.png", "blue", "640x360");

    let mut render = {
        let mut compositor = composed(
            &tmp,
            r#"{"tracks":[
                {"key":"v","kind":"video","items":[
                    {"key":"a","upload":"blue.png","start":1,"duration":4,"enter":{"kind":"wipeLeft","duration":1},"exit":{"kind":"circle","duration":1}},
                    {"key":"b","upload":"blue.png","start":6,"duration":2,"transform":{"x":0,"y":0,"scale":3,"rotation":0},"enter":{"kind":"slideLeft","duration":1}}
                ]},
                {"key":"main","kind":"video","main":true,"items":[{"key":"m","upload":"red.png","duration":8}]}
            ]}"#,
        );

        move |time: f64, x: u32| compositor.render(time).unwrap().pixel(x, 36)
    };

    assert!(near(render(0.5, 160), RED, 8));
    assert!(near(render(1.5, 96), RED, 8) && near(render(1.5, 224), BLUE, 8), "向左划入到一半");
    assert!(near(render(3.0, 6), BLUE, 8) && near(render(3.0, 314), BLUE, 8));
    assert!(near(render(4.5, 6), RED, 8) && near(render(4.5, 160), BLUE, 8), "圆形收拢到一半");
    assert!(near(render(5.5, 160), RED, 8));
    assert!(near(render(6.5, 150), RED, 8) && near(render(6.5, 170), BLUE, 8), "放大的画面滑入时左边界在画布中间");
}

/// 主轨完整显示时垫模糊背景，裁剪与调色按片段生效，片头从白场渐变进入
#[test]
fn main_track_effects() {
    require_ffmpeg!();

    let tmp = Tmp::new();

    picture(&tmp, "tall.png", "red", "180x360");
    tmp.make(
        "halves.png",
        &[
            "-f",
            "lavfi",
            "-i",
            "color=c=red:s=320x360:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:s=320x360:d=1",
            "-filter_complex",
            "hstack",
            "-frames:v",
            "1",
        ],
    );

    let mut compositor = composed(
        &tmp,
        r#"{"tracks":[{"key":"main","kind":"video","main":true,"intro":{"kind":"white","duration":1},"items":[
            {"key":"a","upload":"tall.png","duration":2},
            {"key":"b","upload":"halves.png","duration":2,"fit":"cover","crop":{"left":0.5,"top":0,"right":0,"bottom":0}},
            {"key":"c","upload":"tall.png","duration":2,"color":{"filter":"mono"},"transition":{"kind":"fade","duration":1}},
            {"key":"d","upload":"tall.png","duration":2}
        ]}]}"#,
    );

    assert!(near(compositor.render(0.0).unwrap().pixel(160, 90), [255; 3], 4), "片头从白场开始");
    assert!(near(compositor.render(0.5).unwrap().pixel(160, 90), [255, 128, 128], 6));
    assert!(near(compositor.render(1.5).unwrap().pixel(10, 90), RED, 8), "两侧为模糊背景");
    assert!(near(compositor.render(3.0).unwrap().pixel(10, 90), BLUE, 8), "只留右半幅");

    let gray = compositor.render(4.5).unwrap().pixel(160, 90);

    assert!(gray[0] == gray[1] && gray[1] == gray[2] && gray[0].abs_diff(54) <= 2, "{gray:?}");
}

/// 高度超过 720 的图片在预览里保持原来的颜色
#[test]
fn tall_picture_keeps_its_color() {
    require_ffmpeg!();

    let tmp = Tmp::new();

    picture(&tmp, "orange.png", "0xd9583b", "1024x1024");

    let mut compositor = composed(
        &tmp,
        r#"{"tracks":[{"key":"main","kind":"video","main":true,"items":[{"key":"a","upload":"orange.png","duration":2}]}]}"#,
    );

    assert!(near(compositor.render(0.5).unwrap().pixel(160, 90), [0xd9, 0x58, 0x3b], 2));
}
