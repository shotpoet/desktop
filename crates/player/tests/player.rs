mod common;

use std::{
    future::Future,
    pin::pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::{Context, Poll, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

use common::*;
use shotpoet_player::{Clip, Decoder, Player, PlayerOptions, PlayerState, Sequence, Size, Source};

fn options(audio: bool) -> PlayerOptions {
    PlayerOptions { audio, volume: 0.0, ..PlayerOptions::default() }
}

/// 等到条件成立，最多 `timeout`
fn wait_for(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;

    while Instant::now() < deadline {
        if condition() {
            return true;
        }

        thread::sleep(Duration::from_millis(10));
    }

    condition()
}

fn count_frames(player: &Player) -> Arc<AtomicUsize> {
    let counter = Arc::new(AtomicUsize::new(0));
    let handle = counter.clone();

    player.on_frame(move |_| {
        handle.fetch_add(1, Ordering::Relaxed);
    });

    counter
}

fn play_one_second(audio: bool) {
    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let player = Player::open_sequence(Sequence::single(&path).unwrap(), options(audio)).unwrap();

    assert_eq!(player.canvas_size(), (640, 360));
    assert!((player.duration() - 4.0).abs() < 0.05);
    assert_eq!(player.state(), PlayerState::Paused);
    // 打开后有一帧封面画面
    assert!(wait_for(Duration::from_secs(2), || player.frame().is_some()));

    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();

    player.on_state(move |state| log.lock().unwrap().push(state.clone()));

    player.play();

    // 音频时钟推进后再开始统计一秒内的播放进度和帧数
    if audio {
        assert!(wait_for(Duration::from_secs(3), || player.position() >= 0.2), "音频时钟未启动，统计为 {:?}", player.stats());
    }

    let frames = count_frames(&player);
    let sample = || (player.stats(), frames.load(Ordering::Relaxed), player.position(), Instant::now());
    let (mut before, mut initial, mut start, mut clock) = sample();
    let mut last_poll = clock;
    let mut longest_gap = Duration::ZERO;

    // 素材每秒 25 帧。仅当采样线程自身停顿超过 3 帧时重新计时，播放掉帧不重置窗口
    let measured = wait_for(Duration::from_secs(3), || {
        let gap = last_poll.elapsed();
        longest_gap = longest_gap.max(gap);
        if gap > Duration::from_millis(120) {
            (before, initial, start, clock) = sample();
        }
        let done = player.position() - start >= 1.;
        last_poll = Instant::now();
        done
    });
    assert!(measured, "未能连续测量一秒，最长采样间隔 {longest_gap:?}，统计为 {:?}", player.stats());
    let progress = player.position() - start;
    let elapsed = clock.elapsed().as_secs_f64();
    let received = frames.load(Ordering::Relaxed) - initial;
    let stats = player.stats();

    assert!((0.8..=1.3).contains(&(progress / elapsed)), "播放 {elapsed} 秒后前进了 {progress} 秒");
    assert!(received >= 22, "播放 1 秒收到 {received} 帧，最长采样间隔 {longest_gap:?}，统计为 {stats:?}");
    assert!(stats.frames_shown - before.frames_shown >= 22 && stats.played_seconds - before.played_seconds >= 1., "{stats:?}");
    assert_eq!(player.uses_audio_clock(), audio, "时钟来源");

    player.pause();

    let paused_at = player.position();

    thread::sleep(Duration::from_millis(300));

    assert!((player.position() - paused_at).abs() < 0.02, "暂停后位置不应前进");
    assert_eq!(*events.lock().unwrap(), vec![PlayerState::Playing, PlayerState::Paused]);

    assert!((player.stats().played_seconds - paused_at).abs() < 0.02, "暂停后的累计播放时长与位置不符");
}

#[test]
fn play_one_second_with_wall_clock() {
    require_ffmpeg!();
    play_one_second(false);
}

#[test]
fn play_one_second_with_audio_clock() {
    require_ffmpeg!();

    if !has_audio_device() {
        eprintln!("跳过：没有音频输出设备");

        return;
    }

    play_one_second(true);
}

#[test]
fn seek_shows_the_right_frame() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let player = Player::open_sequence(Sequence::single(&path).unwrap(), options(false)).unwrap();

    for time in [2.0, 0.8, 3.4, 0.0] {
        player.seek(time);

        assert!(
            wait_for(Duration::from_secs(3), || player.frame().is_some_and(|frame| (frame.time - time).abs() < 0.01)),
            "定位到 {time} 后没有收到对应的画面"
        );
        assert!((player.position() - time).abs() < 0.01);

        let frame = player.frame().unwrap();

        assert!(frame.mean_diff(&cli_frame(&path, time, 640, 360)).unwrap() < 3.0, "定位到 {time} 的画面与 ffmpeg 不一致");
    }

    // 播放中定位：从新位置继续走
    player.seek(1.0);
    player.play();
    player.seek(2.0);
    thread::sleep(Duration::from_millis(500));

    let position = player.position();

    assert!((2.3..=2.8).contains(&position), "播放中定位后位置 {position}");
    assert!(player.frame().unwrap().mean_diff(&cli_frame(&path, 2.0, 640, 360)).unwrap() > 0.0);
}

#[test]
fn ends_and_replays() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_video_only(&tmp, "short.mp4", "320x180", 25, 1);
    let player = Player::open_sequence(Sequence::single(&path).unwrap(), options(false)).unwrap();
    let states = Arc::new(Mutex::new(Vec::new()));
    let log = states.clone();

    player.on_state(move |state| log.lock().unwrap().push(state.clone()));
    player.seek(0.6);
    player.play();

    assert!(wait_for(Duration::from_secs(3), || states.lock().unwrap().last() == Some(&PlayerState::Ended)), "未收到播放结束回调");
    assert_eq!(player.state(), PlayerState::Ended);
    assert!((player.position() - player.duration()).abs() < 0.01);
    assert!(!player.is_playing());
    assert_eq!(*states.lock().unwrap(), vec![PlayerState::Playing, PlayerState::Ended]);

    // 播完后再播放从头开始
    player.play();
    thread::sleep(Duration::from_millis(200));

    assert!(player.position() < 0.5, "重播位置 {}", player.position());
    assert!(player.is_playing() || player.state() == PlayerState::Ended);
}

#[test]
fn rate_changes_speed() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let player = Player::open_sequence(Sequence::single(&path).unwrap(), options(false)).unwrap();

    player.set_rate(2.0);
    player.play();
    let start = Instant::now();
    let origin = player.position();
    thread::sleep(Duration::from_millis(600));

    let progress = player.position() - origin;
    let elapsed = start.elapsed().as_secs_f64();

    assert!((progress - elapsed * 2.0).abs() < 0.1, "2 倍速播放 {elapsed} 秒后前进了 {progress} 秒");
    assert_eq!(player.rate(), 2.0);
}

/// 两个片段首尾相接：前一段红色，后一段（从 0.5 秒起截取、2 倍速）绿色
#[test]
fn multi_clip_playback_and_seek() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let solid = |name: &str, color: &str| {
        tmp.make(
            name,
            &[
                "-f",
                "lavfi",
                "-i",
                &format!("color=c={color}:s=320x180:r=25:d=2"),
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
            ],
        )
    };
    let red = solid("red.mp4", "red");
    let green = solid("green.mp4", "lime");
    let mut second = Clip::new(&green);

    second.in_point = 0.5;
    second.out_point = 2.0;
    second.speed = 2.0;
    second.start_on_timeline = 2.0;

    let player = Player::open_clips(vec![Clip::new(&red), second], options(false)).unwrap();

    assert!((player.duration() - 2.75).abs() < 0.1, "总时长 {}", player.duration());
    assert!(wait_for(Duration::from_secs(2), || player.frame().is_some()));

    for (time, red_expected) in [(0.5, true), (2.3, false), (1.9, true), (2.7, false)] {
        player.seek(time);

        assert!(wait_for(Duration::from_secs(3), || player.frame().is_some_and(|frame| (frame.time - time).abs() < 0.01)));

        let pixel = player.frame().unwrap().pixel(160, 90);

        if red_expected {
            assert!(pixel[0] > 240 && pixel[1] < 20, "t={time} {pixel:?}");
        } else {
            assert!(pixel[1] > 240 && pixel[0] < 20, "t={time} {pixel:?}");
        }
    }

    // 连续播放越过片段边界
    player.seek(1.7);
    player.play();

    assert!(wait_for(Duration::from_secs(3), || player.state() == PlayerState::Ended));
}

#[test]
fn state_changes_and_watch_channel() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let player = Player::open_sequence(Sequence::single(&path).unwrap(), options(false)).unwrap();
    let mut frames = player.frames();
    let mut states = player.state_changes();

    player.play();

    assert!(wait_for(Duration::from_secs(2), || states.has_changed().unwrap_or(false)));
    assert_eq!(*states.borrow_and_update(), PlayerState::Playing);
    assert!(wait_for(Duration::from_secs(2), || frames.has_changed().unwrap_or(false)));
    assert!(frames.borrow_and_update().is_some());

    // 退出时线程能及时回收
    let started = Instant::now();

    drop(player);

    assert!(started.elapsed() < Duration::from_secs(2), "退出耗时 {:?}", started.elapsed());
}

#[test]
fn open_errors() {
    assert!(Player::open(std::env::temp_dir().join("shotpoet-player-missing.mp4")).is_err());
}

/// 不依赖运行时：用最简单的执行器 `.await` 句柄
fn block_on<T>(future: impl Future<Output = T>) -> T {
    struct Unpark(thread::Thread);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }

    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut context = Context::from_waker(&waker);
    let mut future = pin!(future);

    loop {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return value;
        }

        thread::park_timeout(Duration::from_secs(5));
    }
}

#[test]
fn handles_are_futures() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let source = Source::path(&path);
    let info = block_on(shotpoet_player::probe_async(source.clone())).unwrap();

    assert!((info.duration - 4.0).abs() < 0.05);

    let decoder = Decoder::open(source.clone()).unwrap();
    let frame = block_on(decoder.request(1.0, Size::MaxEdge(320))).unwrap();

    assert_eq!((frame.width, frame.height), (320, 180));

    let peaks = block_on(shotpoet_player::waveform_async(source.clone(), 20)).unwrap();

    assert_eq!(peaks.len(), 20);

    let strip = block_on(shotpoet_player::filmstrip_async(source, 4, 45)).unwrap();

    assert_eq!(strip.len(), 4);

    // 取消：丢弃句柄不会让解码线程卡住
    drop(decoder.request(3.0, Size::Native));
    assert!(decoder.frame_at(0.5, 320).is_ok());
}
