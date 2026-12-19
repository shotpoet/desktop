mod common;

use common::*;
use shotpoet_player::{AudioReader, Decoder, Error, Source, filmstrip, waveform};

fn read_all(reader: &mut AudioReader, channels: usize) -> Vec<f32> {
    let mut out = Vec::new();

    while reader.read(4800, &mut out).unwrap() > 0 {}

    assert_eq!(out.len() % channels, 0);

    out
}

fn rms(samples: &[f32]) -> f64 {
    (samples.iter().map(|sample| f64::from(*sample).powi(2)).sum::<f64>() / samples.len().max(1) as f64).sqrt()
}

/// 正弦、静音、正弦分段的音轨：每格峰值应分别接近 0.5 与 0
#[test]
fn waveform_peaks() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    // 静音 1 秒、0.5 振幅的正弦 1 秒、静音 1 秒
    let path = tmp.make(
        "segments.wav",
        &[
            "-filter_complex",
            "anullsrc=r=44100:cl=mono:d=1[a];sine=f=440:d=1:r=44100,volume=4[b];anullsrc=r=44100:cl=mono:d=1[c];[a][b][c]concat=n=3:v=0:a=1",
        ],
    );
    let peaks = waveform(&Source::path(&path), 3).unwrap();

    assert_eq!(peaks.len(), 3);
    assert!(peaks[0] < 0.02, "{peaks:?}");
    assert!((peaks[1] - 0.5).abs() < 0.05, "{peaks:?}");
    assert!(peaks[2] < 0.02, "{peaks:?}");

    // 格数多于窗口数、少于段数都能给出结果，且都在 0 到 1 内
    for bins in [1, 7, 300, 5000] {
        let peaks = waveform(&Source::path(&path), bins).unwrap();

        assert_eq!(peaks.len(), bins);
        assert!(peaks.iter().all(|peak| (0.0..=1.0).contains(peak)));
        assert!(peaks.iter().cloned().fold(0.0, f32::max) > 0.4);
    }

    // 视频文件取音轨；没有音轨时报错
    let av = make_av(&tmp);

    assert_eq!(waveform(&Source::path(&av), 10).unwrap().len(), 10);

    let silent = make_video_only(&tmp, "silent.mp4", "320x180", 25, 1);

    assert!(matches!(waveform(&Source::path(&silent), 10), Err(Error::NoAudio)));
}

/// 重采样到 48 kHz 立体声：样本数与时长一致，幅度保持
#[test]
fn audio_reader_resamples_to_device_format() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = tmp.make("sine.wav", &["-f", "lavfi", "-i", "sine=frequency=440:duration=2:sample_rate=44100"]);
    let mut reader = AudioReader::open(&Source::path(&path), 48000, 2, 1.0).unwrap();
    let samples = read_all(&mut reader, 2);
    let frames = samples.len() / 2;

    assert!((frames as i64 - 96000).abs() < 400, "帧数 {frames}");
    // `sine` 的振幅为 1/8，正弦有效值约 0.0884；两个声道相同
    assert!((rms(&samples[4800..]) - 0.0884).abs() < 0.005, "rms {}", rms(&samples));
    assert!(samples.chunks(2).skip(100).take(1000).all(|pair| (pair[0] - pair[1]).abs() < 1e-6));

    // 2 倍速：帧数减半
    let mut fast = AudioReader::open(&Source::path(&path), 48000, 2, 2.0).unwrap();
    let frames = read_all(&mut fast, 2).len() / 2;

    assert!((frames as i64 - 48000).abs() < 400, "2 倍速帧数 {frames}");
}

/// 定位后从目标时间读起：seek 到 1.5 秒再读，得到剩余 0.5 秒
#[test]
fn audio_reader_seek() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = tmp.make("sine.wav", &["-f", "lavfi", "-i", "sine=frequency=440:duration=2:sample_rate=44100"]);
    let mut reader = AudioReader::open(&Source::path(&path), 44100, 1, 1.0).unwrap();
    let mut head = Vec::new();

    reader.read(1000, &mut head).unwrap();
    reader.seek(1.5).unwrap();

    let rest = read_all(&mut reader, 1);

    assert!((rest.len() as i64 - 22050).abs() < 200, "seek 后剩余 {}", rest.len());

    // 往回定位到开头仍然完整
    reader.seek(0.0).unwrap();

    assert!((read_all(&mut reader, 1).len() as i64 - 88200).abs() < 400);

    // 带音轨的 mp4（AAC 有编码器延迟）：整体时长一致
    let av = make_av(&tmp);
    let mut reader = AudioReader::open(&Source::path(&av), 48000, 2, 1.0).unwrap();

    assert!((read_all(&mut reader, 2).len() as i64 / 2 - 4 * 48000).abs() < 2400);
}

#[test]
fn filmstrip_frames() {
    require_ffmpeg!();

    let tmp = Tmp::new();
    let path = make_av(&tmp);
    let strip = filmstrip(&Source::path(&path), 8, 90).unwrap();

    assert_eq!(strip.len(), 8);
    assert!(strip.iter().all(|frame| (frame.width, frame.height) == (160, 90)));

    // 每格取格子中点：时间递增，与 ffmpeg 同一时刻的画面一致，相邻格画面不同
    for (index, frame) in strip.iter().enumerate() {
        let time = (index as f64 + 0.5) / 8.0 * 4.0;

        assert!((frame.time - time).abs() < 0.05, "第 {index} 格时间 {} 与 {time}", frame.time);
    }

    assert!(strip[0].mean_diff(&strip[1]).unwrap() > 1.0);

    let reference = cli_frame(&path, 0.24, 640, 360);
    let decoder = Decoder::open(Source::path(&path)).unwrap();
    let big = decoder.frame_at(0.24, 640).unwrap();

    assert!(big.mean_diff(&reference).unwrap() < 3.0);

    // 图片：每格都是同一画面
    let png = tmp.make("img.png", &["-f", "lavfi", "-i", "testsrc2=size=320x240", "-frames:v", "1"]);
    let strip = filmstrip(&Source::path(&png), 3, 60).unwrap();

    assert_eq!(strip.len(), 3);
    assert_eq!((strip[0].width, strip[0].height), (80, 60));
}
