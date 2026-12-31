//! 将白模运镜逐帧送给 FFmpeg，保留首尾两个关键帧

use shotpoet_exporter::{CancellationToken, Resolution, Toolchain, frame_size};
use std::io::Write;
use std::process::{Command, Stdio};

use super::super::{active, aspect, motion, new_key};
use super::{Frame, Value, World};

pub(in crate::canvas::director) fn video(
    world: &World,
    scene: &Value,
    skeleton: bool,
    cancel: &CancellationToken,
    mut progress: impl FnMut(f32),
) -> anyhow::Result<Vec<u8>> {
    let camera = active(scene);
    let moving = motion::moving(scene);
    anyhow::ensure!(moving || camera["keys"][1].is_object());
    let kind = if skeleton { "skeleton" } else { "color" };
    let (w, h) = frame_size(f64::from(aspect(scene)), Resolution::P720);
    let frames = camera["seconds"].as_u64().unwrap_or(5).clamp(1, 15) * 24;
    let tools = Toolchain::locate(None)?;
    let encoder = tools.pick_encoder()?;
    let dir = shotpoet_core::paths::data_dir().join("director");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}.mp4", new_key()));
    let mut cmd = Command::new(&tools.ffmpeg);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-nostdin",
        "-f",
        "rawvideo",
        "-pixel_format",
        "rgba",
        "-video_size",
        &format!("{w}x{h}"),
        "-framerate",
        "24",
        "-i",
        "pipe:0",
        "-an",
        "-c:v",
        encoder,
        "-b:v",
        "6000000",
        "-g",
        "48",
        "-vf",
        "scale=in_range=full:out_range=tv:out_color_matrix=bt709,format=yuv420p",
        "-colorspace",
        "bt709",
        "-color_trc",
        "bt709",
        "-color_primaries",
        "bt709",
        "-movflags",
        "+faststart",
    ]);
    match encoder {
        "libx264" => {
            cmd.args(["-preset", "fast", "-profile:v", "high"]);
        }
        "h264_videotoolbox" => {
            cmd.args(["-allow_sw", "1", "-profile:v", "high"]);
        }
        _ => {}
    }
    let mut child = cmd.arg(&file).stdin(Stdio::piped()).stdout(Stdio::null()).spawn()?;
    let encoded = (|| -> anyhow::Result<()> {
        let mut input = child.stdin.take().ok_or_else(|| anyhow::anyhow!("ffmpeg stdin"))?;
        let picture = |i: u64| {
            let time = i as f32 / (frames - 1) as f32;
            let key = motion::camera_at(camera, time);
            let sampled = moving.then(|| World::new(scene, Frame::At(time)));
            sampled.as_ref().unwrap_or(world).picture(scene, &key, kind, w, h)
        };
        // 相邻几帧同时绘制，按顺序写入
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4) as u64;
        for start in (0..frames).step_by(workers as usize) {
            anyhow::ensure!(!cancel.is_cancelled());
            let images = std::thread::scope(|scope| {
                let picture = &picture;
                let tasks: Vec<_> = (start..frames.min(start + workers)).map(|i| scope.spawn(move || picture(i))).collect();
                tasks.into_iter().map(|task| task.join()).collect::<Vec<_>>()
            });
            for (i, image) in (start + 1..).zip(images) {
                input.write_all(image.map_err(|_| anyhow::anyhow!("frame"))?.data())?;
                progress(i as f32 / frames as f32);
            }
        }
        Ok(())
    })();
    if encoded.is_err() {
        let _ = child.kill();
    }
    let result = child.wait();
    let video = encoded.and_then(|_| {
        anyhow::ensure!(result?.success());
        Ok(std::fs::read(&file)?)
    });
    let _ = std::fs::remove_file(file);
    video
}
