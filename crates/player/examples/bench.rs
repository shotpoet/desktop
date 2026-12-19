//! 播放性能：`cargo run --release --example bench -- <素材> [秒数] [audio|silent|scrub]`；
//! 打印位置漂移、推送与丢帧情况，`scrub` 测随机定位取帧（拖动预览）的耗时。CPU 占用用 `/usr/bin/time -l` 包着运行得到

use std::{
    env,
    time::{Duration, Instant},
};

use shotpoet_player::{Decoder, Player, PlayerOptions, Sequence, Source};

fn main() {
    let mut args = env::args().skip(1);
    let path = args.next().expect("素材路径");
    let seconds: f64 = args.next().and_then(|value| value.parse().ok()).unwrap_or(10.0);
    let mode = args.next().unwrap_or_else(|| "audio".into());

    if mode == "scrub" {
        return scrub(&path);
    }

    let audio = mode != "silent";
    let sequence = Sequence::single(path.as_str()).expect("打开素材");
    let player = Player::open_sequence(sequence, PlayerOptions { audio, volume: 0.0, ..PlayerOptions::default() }).expect("创建播放器");

    println!("画布 {:?}，时长 {:.2}s，音频时钟 {}", player.canvas_size(), player.duration(), player.uses_audio_clock());

    let started = Instant::now();

    player.play();

    let mut worst: f64 = 0.0;

    while started.elapsed().as_secs_f64() < seconds {
        std::thread::sleep(Duration::from_millis(250));

        let drift = player.position() - started.elapsed().as_secs_f64();

        worst = worst.max(drift.abs());
        println!("墙钟 {:6.2}s  位置 {:6.2}s  漂移 {:+.3}s", started.elapsed().as_secs_f64(), player.position(), drift);
    }

    let stats = player.stats();

    player.pause();
    println!("{stats:#?}");
    println!("最大漂移 {worst:.3}s；丢帧率 {:.2}%", stats.frames_dropped / stats.frames_expected.max(1.0) * 100.0);
}

/// 随机定位取帧：每次长边 640，统计平均与最慢的耗时
fn scrub(path: &str) {
    let decoder = Decoder::open(Source::from(path)).expect("打开素材");
    let duration = decoder.info().duration;
    let mut state = 12345u64;
    let mut times = Vec::new();

    for _ in 0..40 {
        // 线性同余随机数，不引入额外依赖
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);

        let time = (state >> 33) as f64 / f64::from(1u32 << 31) * duration;
        let started = Instant::now();

        decoder.frame_at(time, 640).expect("取帧");
        times.push(started.elapsed().as_secs_f64() * 1000.0);
    }

    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "随机定位取帧 40 次：平均 {:.1} ms，中位 {:.1} ms，最慢 {:.1} ms",
        times.iter().sum::<f64>() / times.len() as f64,
        times[times.len() / 2],
        times[times.len() - 1]
    );
}
