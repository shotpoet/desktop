//! 端到端：用 `lavfi` 生成素材，导出后用 ffprobe 检查成片；没有 ffmpeg 时跳过

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::{Env, clip, env, pixel, sources, timeline, track};
use shotpoet_editor::{
    Crop, Curve, Effect, Fx, Item, Keyframe, Keyframes, Mask, Stabilize, TextAnimation, TextStyle, Track, TrackKind, Transform, Transition,
    TransitionKind, source_elapsed,
};
use shotpoet_exporter::{CancellationToken, ExportError, ExportOptions, Progress, Resolution, export, mark_generated};

fn options() -> ExportOptions {
    let mut options = ExportOptions::new(Resolution::P720, 30, 16.0 / 9.0);

    options.local = true;

    options
}

fn assert_video(env: &Env, path: &std::path::Path, duration: f64, size: (u32, u32), fps: f64) {
    let info = env.inspect(path);

    assert!((info.duration - duration).abs() < 0.1, "时长 {} 应为 {duration}", info.duration);
    assert_eq!((info.width, info.height), size);
    assert!((info.fps - fps).abs() < 0.01, "帧率 {}", info.fps);
    assert_eq!(info.video_codec, "h264");
    assert_eq!(info.audio_codec.as_deref(), Some("aac"));
}

fn style() -> TextStyle {
    TextStyle {
        font: "sans".into(),
        size: 0.08,
        weight: 700,
        italic: None,
        color: "#ff0000".into(),
        stroke: Some(0.08),
        stroke_color: Some("#000000".into()),
        shadow: Some(true),
        background: None,
        align: "center".into(),
        line_height: 1.25,
        width: 0.8,
    }
}

#[test]
fn plain_concat() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 2.0, "640x360", true)), ("b", env.video("b.mp4", 3.0, "640x360", true))]);
    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![clip("a", "a"), clip("b", "b")])]);
    let output = env.path("concat.mp4");
    let ticks = AtomicUsize::new(0);
    let last = std::cell::Cell::new(0.0);
    let report = export(
        &plan,
        &library,
        &options(),
        &output,
        |progress: Progress| {
            ticks.fetch_add(1, Ordering::Relaxed);
            assert!(progress.fraction() >= last.get() - 1e-9, "进度回退");
            last.set(progress.fraction());
        },
        CancellationToken::new(),
    )
    .unwrap();

    assert_video(&env, &output, 5.0, (1280, 720), 30.0);
    assert_eq!((report.width, report.height), (1280, 720));
    assert!(ticks.load(Ordering::Relaxed) >= 2 && (last.get() - 1.0).abs() < 1e-9);
    assert!(!env.path("concat.mp4.part").exists());
}

#[test]
fn two_clips_with_transition_speed_and_intro() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 4.0, "640x360", true)), ("b", env.video("b.mp4", 4.0, "360x640", true))]);
    let mut first = clip("a", "a");

    first.transition = Some(Transition { kind: TransitionKind::SlideLeft, duration: 1.0 });
    first.fade_in = Some(0.5);

    let mut second = clip("b", "b");

    second.speed = Some(2.0);
    second.source_in = Some(1.0);
    second.fit = Some("cover".into());

    let mut main = track("main", TrackKind::Video, true, vec![first, second]);

    main.intro = Some(Transition { kind: TransitionKind::White, duration: 0.5 });
    main.outro = Some(Transition { kind: TransitionKind::Circle, duration: 0.5 });

    // 4 秒 + 3 秒（入点 1，两倍速：3/2 = 1.5 秒）：长度 4 + 1.5 - 转场 min(1, 2, 0.75) = 4.75
    let plan = timeline(vec![main]);
    let output = env.path("transition.mp4");

    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 4.75, (1280, 720), 30.0);
}

#[test]
fn overlay_and_text() {
    let Some(env) = env() else { return };
    let library = sources(vec![
        ("a", env.video("a.mp4", 4.0, "640x360", true)),
        ("pip", env.video("pip.mp4", 2.0, "320x180", true)),
        ("pic", env.image("pic.png", "320x180")),
        ("bgm", env.sound("bgm.m4a", 4.0)),
    ]);

    let mut pip = clip("pip", "pip");

    pip.start = Some(1.0);
    pip.transform = Some(Transform { x: 0.25, y: -0.25, scale: 0.3, rotation: 15.0, flip_x: Some(true), flip_y: None });
    pip.crop = Some(Crop { left: 0.1, top: 0.1, right: 0.1, bottom: 0.1 });
    pip.enter = Some(Transition { kind: TransitionKind::Fade, duration: 0.3 });
    pip.exit = Some(Transition { kind: TransitionKind::SlideLeft, duration: 0.3 });
    pip.keyframes = Some(Keyframes::from([
        ("opacity".into(), vec![Keyframe { t: 0.0, v: 0.4, ease: None }, Keyframe { t: 1.0, v: 1.0, ease: None }]),
        ("x".into(), vec![Keyframe { t: 0.0, v: -0.3, ease: None }, Keyframe { t: 1.5, v: 0.3, ease: Some(shotpoet_editor::Ease::InOut) }]),
        ("rotation".into(), vec![Keyframe { t: 0.0, v: 0.0, ease: None }, Keyframe { t: 2.0, v: 40.0, ease: None }]),
        ("scale".into(), vec![Keyframe { t: 0.0, v: 0.2, ease: None }, Keyframe { t: 2.0, v: 0.4, ease: None }]),
    ]));

    let mut pic = clip("pic", "pic");

    pic.start = Some(2.0);
    pic.duration = Some(1.5);
    pic.zoom = Some(1.5);
    pic.transform = Some(Transform { x: -0.3, y: 0.2, scale: 0.25, rotation: 0.0, flip_x: None, flip_y: None });
    pic.opacity = Some(0.8);

    let mut text = Item {
        key: "t".into(),
        start: Some(0.5),
        duration: Some(2.5),
        text: Some("你好 ShotPoet\n第二行字幕".into()),
        style: Some(style()),
        animation: Some(TextAnimation { enter: "rise".into(), out: "fade".into(), duration: 0.4 }),
        ..Default::default()
    };

    text.transform = Some(Transform { x: 0.0, y: 0.3, scale: 1.0, rotation: 0.0, flip_x: None, flip_y: None });

    let mut bgm = clip("bgm", "bgm");

    bgm.start = Some(0.5);
    bgm.volume = Some(0.5);
    bgm.fade_out = Some(1.0);

    let mut a = clip("a", "a");

    a.color = Some(shotpoet_editor::ColorAdjust {
        brightness: Some(0.2),
        saturation: Some(0.3),
        temperature: Some(0.4),
        filter: Some("warm".into()),
        strength: Some(0.5),
        ..Default::default()
    });

    let plan = timeline(vec![
        track("t1", TrackKind::Text, false, vec![text]),
        track("v2", TrackKind::Video, false, vec![pip, pic]),
        track("main", TrackKind::Video, true, vec![a]),
        track("a1", TrackKind::Audio, false, vec![bgm]),
    ]);
    let output = env.path("overlay.mp4");
    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();

    // 背景音乐 0.5 秒起、长 4 秒，成片 4.5 秒
    assert_video(&env, &output, 4.5, (1280, 720), 30.0);

    // 文字出现在画面下方：红字像素存在于 t=1.5 秒的下三分之一
    let frame = env.frame(&output, 1.5, 320, 180);
    let reds = (0..320 * 60).filter(|index| {
        let offset = (180 - 60) * 320 * 3 + index * 3;

        frame[offset] > 200 && frame[offset + 1] < 60 && frame[offset + 2] < 60
    });

    assert!(reds.count() > 30, "没有看到红色文字");
}

#[test]
fn images_only() {
    let Some(env) = env() else { return };
    let library = sources(vec![("p", env.image("p.png", "640x480")), ("q", env.image("q.png", "480x640"))]);
    let mut first = clip("p", "p");

    first.duration = Some(2.0);
    first.zoom = Some(1.3);
    first.transition = Some(Transition { kind: TransitionKind::Fade, duration: 0.5 });

    let mut second = clip("q", "q");

    second.duration = Some(2.0);
    second.fit = Some("cover".into());
    second.zoom = Some(1.2);

    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![first, second])]);
    let output = env.path("images.mp4");
    let mut options = options();

    options.ratio = 9.0 / 16.0;
    options.fps = 24;
    export(&plan, &library, &options, &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 3.5, (720, 1280), 24.0);
}

#[test]
fn cancel_removes_partial_output() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 20.0, "1280x720", true))]);
    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![clip("a", "a"), clip("b", "a"), clip("c", "a")])]);
    let output = env.path("cancel.mp4");
    let mut options = options();

    options.resolution = Resolution::P1080;

    let token = CancellationToken::new();
    let started = std::time::Instant::now();
    let handle = token.clone();
    let canceller = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(600));
        handle.cancel();
    });
    let result = export(&plan, &library, &options, &output, |_| {}, token);

    canceller.join().unwrap();
    assert!(matches!(result, Err(ExportError::Cancelled)), "{result:?}");
    assert!(started.elapsed() < Duration::from_secs(20));
    assert!(!output.exists() && !env.path("cancel.mp4.part").exists());
}

#[test]
fn too_long_and_errors() {
    let Some(env) = env() else { return };
    let mut long = env.video("long.mp4", 1.0, "320x180", true);

    // 声明 2 小时，实际文件不读；按上传体积预算码率低于最低码率
    long.info.duration = 7200.0;

    let library = sources(vec![("long", long)]);
    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![clip("a", "long")])]);
    let mut options = ExportOptions::new(Resolution::P720, 30, 16.0 / 9.0);

    assert!(matches!(export(&plan, &library, &options, &env.path("x.mp4"), |_| {}, CancellationToken::new()), Err(ExportError::TooLong)));

    options.local = true;
    assert!(matches!(
        export(&timeline(vec![]), &library, &options, &env.path("x.mp4"), |_| {}, CancellationToken::new()),
        Err(ExportError::Empty)
    ));
    assert!(
        matches!(export(&timeline(vec![track("main", TrackKind::Video, true, vec![clip("a", "missing")])]), &library, &options, &env.path("x.mp4"), |_| {}, CancellationToken::new()), Err(ExportError::Missing(id)) if id == "missing")
    );
}

#[test]
fn normalize_and_muted() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 2.0, "640x360", true)), ("silent", env.video("s.mp4", 2.0, "640x360", false))]);
    let mut muted = clip("m", "a");

    muted.muted = Some(true);

    let mut options = options();

    options.normalize = true;

    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![clip("a", "a"), muted, clip("s", "silent")])]);
    let output = env.path("normalize.mp4");

    export(&plan, &library, &options, &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 6.0, (1280, 720), 30.0);

    // 只有无声素材时仍有音轨
    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![clip("s", "silent")])]);

    options.normalize = true;
    export(&plan, &library, &options, &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 2.0, (1280, 720), 30.0);
}

#[test]
fn hidden_and_muted_tracks_are_skipped() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 2.0, "640x360", false)), ("pic", env.image("pic.png", "320x180"))]);
    let mut overlay: Track = track(
        "v2",
        TrackKind::Video,
        false,
        vec![{
            let mut pic = clip("pic", "pic");

            pic.duration = Some(2.0);
            pic.transform = Some(Transform { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, flip_x: None, flip_y: None });
            pic
        }],
    );

    overlay.hidden = Some(true);

    let output = env.path("hidden.mp4");
    let plan = timeline(vec![overlay, track("main", TrackKind::Video, true, vec![clip("a", "a")])]);

    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();

    // 隐藏的叠加轨不画：画面中心不是彩条
    let frame = env.frame(&output, 1.0, 64, 36);

    assert_ne!(pixel(&frame, 64, 36, 0.05, 0.5), [180, 180, 180]);
}

#[test]
fn main_track_transform_and_text_animations() {
    let Some(env) = env() else { return };
    let library = sources(vec![("a", env.video("a.mp4", 3.0, "640x360", true)), ("tall", env.video("tall.mp4", 3.0, "360x640", true))]);
    let mut moved = clip("m", "a");

    moved.transform = Some(Transform { x: 0.1, y: 0.1, scale: 0.6, rotation: 20.0, flip_x: None, flip_y: Some(true) });
    moved.opacity = Some(0.6);
    moved.crop = Some(Crop { left: 0.2, top: 0.0, right: 0.0, bottom: 0.2 });

    let tall = clip("t", "tall");
    let words = |key: &str, enter: &str, out: &str, start: f64| Item {
        key: key.into(),
        start: Some(start),
        duration: Some(1.5),
        text: Some(key.into()),
        style: Some(style()),
        animation: Some(TextAnimation { enter: enter.into(), out: out.into(), duration: 0.4 }),
        ..Default::default()
    };
    let plan = timeline(vec![
        track(
            "t1",
            TrackKind::Text,
            false,
            vec![words("zoom", "zoom", "pop", 0.0), words("pop", "pop", "zoom", 1.5), words("typewriter", "typewriter", "none", 3.0)],
        ),
        track("main", TrackKind::Video, true, vec![moved, tall]),
    ]);
    let output = env.path("transform.mp4");
    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();

    assert_video(&env, &output, 6.0, (1280, 720), 30.0);
}

/// 颜色接近时为真，编码与色度取样会带来少量误差
fn near(found: [u8; 3], expected: [u8; 3]) -> bool {
    found.iter().zip(expected).all(|(a, b)| a.abs_diff(b) < 40)
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const MIXED: [u8; 3] = [128, 0, 128];

/// 11 种主轨转场在中点的画面与网站合成器一致：红色图片接蓝色图片
#[test]
fn transition_shapes() {
    use TransitionKind::*;

    let Some(env) = env() else { return };
    let library = sources(vec![("red", env.solid("red.png", "red", "640x360")), ("blue", env.solid("blue.png", "blue", "640x360"))]);
    // 转场、左、右、上、下、中心在中点的颜色
    let cases = [
        (Fade, [MIXED; 5]),
        (Black, [[0; 3]; 5]),
        (White, [[255; 3]; 5]),
        (SlideLeft, [RED, BLUE, RED, RED, RED]),
        (SlideRight, [BLUE, RED, BLUE, BLUE, BLUE]),
        (SlideUp, [RED, RED, RED, BLUE, RED]),
        (SlideDown, [BLUE, BLUE, BLUE, RED, BLUE]),
        (WipeLeft, [RED, BLUE, RED, RED, RED]),
        (WipeRight, [BLUE, RED, BLUE, BLUE, BLUE]),
        (Circle, [RED, RED, BLUE, BLUE, BLUE]),
        (Zoom, [MIXED; 5]),
    ];

    for (kind, colors) in cases {
        let still = |key: &str, id: &str| Item { duration: Some(2.0), ..clip(key, id) };
        let mut first = still("a", "red");

        first.transition = Some(Transition { kind, duration: 1.0 });

        let output = env.path(&format!("{kind:?}.mp4"));
        let plan = timeline(vec![track("main", TrackKind::Video, true, vec![first, still("b", "blue")])]);

        export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();
        assert_video(&env, &output, 3.0, (1280, 720), 30.0);

        let frame = env.frame(&output, 1.5, 320, 180);
        // 上下与中心避开正中的分界
        let points = [(0.05, 0.45), (0.95, 0.45), (0.45, 0.05), (0.45, 0.95), (0.45, 0.45)];

        for (expected, (x, y)) in colors.into_iter().zip(points) {
            let found = pixel(&frame, 320, 180, x, y);

            assert!(near(found, expected), "{kind:?} ({x}, {y}): {found:?} != {expected:?}");
        }

        for (time, expected) in [(0.9, RED), (2.1, BLUE)] {
            let found = pixel(&env.frame(&output, time, 320, 180), 320, 180, 0.45, 0.45);

            assert!(near(found, expected), "{kind:?} {time}: {found:?} != {expected:?}");
        }
    }
}

/// 叠加画面按形状进出、露出下面的主轨；打字机逐字显示后停在完整的文字
#[test]
fn overlay_edges_and_typewriter() {
    let Some(env) = env() else { return };
    let library = sources(vec![("red", env.solid("red.png", "red", "640x360")), ("blue", env.solid("blue.png", "blue", "640x360"))]);
    let mut cover = Item { start: Some(1.0), duration: Some(4.0), ..clip("cover", "blue") };

    cover.enter = Some(Transition { kind: TransitionKind::WipeLeft, duration: 1.0 });
    cover.exit = Some(Transition { kind: TransitionKind::Circle, duration: 1.0 });

    let mut letters = style();

    letters.color = "#00ff00".into();
    letters.stroke = None;
    letters.shadow = None;
    letters.background = None;

    let text = Item {
        key: "t".into(),
        start: Some(0.0),
        duration: Some(6.0),
        text: Some("MMMMMMMM".into()),
        style: Some(letters),
        animation: Some(TextAnimation { enter: "typewriter".into(), out: "none".into(), duration: 2.0 }),
        ..Default::default()
    };
    let plan = timeline(vec![
        track("t", TrackKind::Text, false, vec![text]),
        track("v", TrackKind::Video, false, vec![cover]),
        track("main", TrackKind::Video, true, vec![Item { duration: Some(6.0), ..clip("a", "red") }]),
    ]);
    let output = env.path("edges.mp4");

    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 6.0, (1280, 720), 30.0);

    let frames = [0.5, 1.5, 3.0, 4.5, 5.5].map(|time| env.frame(&output, time, 320, 180));
    let at = |index: usize, x: f64| pixel(&frames[index], 320, 180, x, 0.2);

    assert!(near(at(0, 0.5), RED) && near(at(4, 0.5), RED), "进场前与出场后");
    assert!(near(at(1, 0.3), RED) && near(at(1, 0.7), BLUE), "向左划入到一半：{:?} {:?}", at(1, 0.3), at(1, 0.7));
    assert!(near(at(2, 0.02), BLUE) && near(at(2, 0.98), BLUE), "完整显示");
    assert!(near(at(3, 0.02), RED) && near(at(3, 0.5), BLUE), "圆形收拢到一半：{:?} {:?}", at(3, 0.02), at(3, 0.5));

    let greens = |frame: &[u8]| frame.as_chunks::<3>().0.iter().filter(|p| p[1] > 150 && p[0] < 110 && p[2] < 110).count() as f64;
    let whole = greens(&frames[4]);

    assert!(whole > 50.0, "没有看到文字");
    assert!((greens(&frames[0]) / whole - 0.25).abs() < 0.1, "四分之一时显示两个字：{} / {whole}", greens(&frames[0]));
}

#[test]
fn marks_generated_films() {
    let Some(env) = env() else { return };
    let film = env.video("film.mp4", 4.0, "1280x720", true).path;
    let output = env.path("marked.mp4");

    mark_generated(&film, &output, "0123456789abcdef", Resolution::P720, 30, |_| {}, &CancellationToken::new()).unwrap();
    assert_video(&env, &output, 4.0, (1280, 720), 30.0);

    let tags = std::process::Command::new(env.tools.ffprobe.as_ref().unwrap())
        .args(["-v", "error", "-show_entries", "format_tags=AIGC", "-of", "default=nk=1:nw=1"])
        .arg(&output)
        .output()
        .unwrap();
    let label: serde_json::Value = serde_json::from_slice(&tags.stdout).unwrap();

    assert_eq!(label["AIGC"]["Label"], "1");
    assert_eq!(label["AIGC"]["ProduceID"], "0123456789abcdef");

    // 左上角的底色只在前 2 秒压暗画面
    let corner = |path, time| pixel(&env.frame(path, time, 1280, 720), 1280, 720, 0.003, 0.09).map(i32::from);
    let sum = |rgb: [i32; 3]| rgb.iter().sum::<i32>();

    assert!(sum(corner(&output, 1.0)) * 3 < sum(corner(&film, 1.0)));
    assert!((sum(corner(&output, 3.0)) - sum(corner(&film, 3.0))).abs() < 60);
}

/// 引擎的扩展效果：转场包、蒙版与混合模式、滤镜包、变速曲线、防抖与音频效果
#[test]
fn extended_effects() {
    let Some(env) = env() else { return };
    let still = |key: &str, id: &str, seconds: f64| Item { duration: Some(seconds), ..clip(key, id) };
    let with = |item: Item, fx: Fx| Item { fx: Some(fx), ..item };
    let effect = |id: &str| Effect { id: id.into(), ..Default::default() };
    let library = sources(vec![
        ("red", env.solid("red.png", "red", "640x360")),
        ("blue", env.solid("blue.png", "blue", "640x360")),
        ("green", env.solid("green.png", "lime", "640x360")),
        ("a", env.video("a.mp4", 4.0, "640x360", true)),
    ]);
    let mut first = with(still("1", "red", 2.0), Fx { transition: Some(effect("concat.linear-wipe")), ..Default::default() });

    first.transition = Some(Transition { kind: TransitionKind::Fade, duration: 1.0 });

    // 圆形蒙版露出中间，另一段叠加画面以相加混合
    let masked = with(still("3", "green", 1.0), Fx { mask: Some(Mask::new("circle")), ..Default::default() });
    let added = with(Item { start: Some(2.2), ..still("4", "green", 0.8) }, Fx { blend: Some("add".into()), ..Default::default() });
    let last = with(still("2", "blue", 3.0), Fx { effects: vec![effect("concat.mono")], ..Default::default() });
    let plan = timeline(vec![
        track("over", TrackKind::Video, false, vec![masked, added]),
        track("main", TrackKind::Video, true, vec![first, last]),
    ]);
    let output = env.path("fx.mp4");

    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 4.0, (1280, 720), 30.0);

    let at = |time: f64, x: f64| pixel(&env.frame(&output, time, 320, 180), 320, 180, x, 0.45);
    let grey = |color: [u8; 3]| color[0].abs_diff(color[2]) < 24 && color[1].abs_diff(color[2]) < 24;

    assert!(near(at(0.5, 0.45), [0, 255, 0]) && near(at(0.5, 0.05), RED), "蒙版：{:?} {:?}", at(0.5, 0.45), at(0.5, 0.05));
    assert!(near(at(1.5, 0.05), RED) != near(at(1.5, 0.95), RED), "转场包：{:?} {:?}", at(1.5, 0.05), at(1.5, 0.95));
    assert!(at(2.6, 0.45)[1] > 200 && at(2.6, 0.45)[2] > 10, "混合模式：{:?}", at(2.6, 0.45));
    assert!(grey(at(3.6, 0.45)), "滤镜包：{:?}", at(3.6, 0.45));

    let moving = with(
        clip("5", "a"),
        Fx {
            effects: vec![effect("concat.echo")],
            curve: Curve::preset("bullet"),
            stabilize: Some(Stabilize { strength: 0.0, zoom: 1.0 }),
            ..Default::default()
        },
    );
    let plan = timeline(vec![track("main", TrackKind::Video, true, vec![moving.clone()])]);
    let output = env.path("speed.mp4");

    export(&plan, &library, &options(), &output, |_| {}, CancellationToken::new()).unwrap();
    assert_video(&env, &output, 4.0, (1280, 720), 30.0);

    let source = library["a"].path.clone();
    let differ = |time: f64| {
        let (a, b) = (env.frame(&output, 1.5, 160, 90), env.frame(&source, time, 160, 90));

        a.iter().zip(&b).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / a.len() as f64
    };
    let (curved, constant) = (differ(source_elapsed(&moving, 1.5, 4.0)), differ(1.5));

    assert!(curved < 6.0 && curved * 2.0 < constant, "变速曲线：{curved} {constant}");
}
