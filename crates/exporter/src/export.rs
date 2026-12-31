//! 导出入口：解析素材、算画面尺寸与码率，引擎渲染画面与声音，ffmpeg 统一响度并封装

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use shotpoet_editor::Timeline;
use shotpoet_engine::{Scene, Source, Step};
use tokio_util::sync::CancellationToken;

use crate::error::ExportError;
use crate::options::{AUDIO_BITRATE, ExportOptions, Progress, export_bitrate, frame_size};
use crate::run::run;
use crate::source::{SourceResolver, source_id};
use crate::tools::Toolchain;

#[derive(Clone, Debug)]
pub struct ExportReport {
    pub output: PathBuf,
    /// 成片时长（秒）
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// 视频码率（比特每秒）
    pub video_bitrate: u64,
    /// 成片大小（字节）
    pub size: u64,
    pub elapsed: Duration,
}

/// 解析时间线用到的全部素材，键为片段的 `key`；解析不到或文件不存在时报 `Missing`
fn resolve_sources(timeline: &Timeline, resolver: &dyn SourceResolver) -> Result<HashMap<String, Source>, ExportError> {
    let mut sources = HashMap::new();

    for item in timeline.tracks.iter().flat_map(|track| &track.items).filter(|item| item.has_source()) {
        let id = source_id(item).unwrap_or_default();
        let source = resolver.resolve(item).ok_or_else(|| ExportError::Missing(id.to_owned()))?;

        if !source.path.is_file() {
            return Err(ExportError::Missing(format!("{id} ({})", source.path.display())));
        }

        sources.insert(item.key.clone(), source);
    }

    Ok(sources)
}

pub(crate) fn encoder_args(encoder: &str, bitrate: u64, fps: u32) -> Vec<String> {
    let rate = bitrate.to_string();
    let mut args: Vec<String> =
        vec!["-c:v".into(), encoder.into(), "-b:v".into(), rate, "-pix_fmt".into(), "yuv420p".into(), "-g".into(), (fps * 2).to_string()];
    let extra: &[&str] = match encoder {
        "libx264" => &["-preset", "fast", "-profile:v", "high"],
        "h264_videotoolbox" => &["-profile:v", "high", "-allow_sw", "1"],
        _ => &[],
    };

    args.extend(extra.iter().map(|value| (*value).to_owned()));

    if encoder == "libx264" {
        args.extend(["-maxrate".to_owned(), (bitrate * 3 / 2).to_string(), "-bufsize".to_owned(), (bitrate * 2).to_string()]);
    }

    args
}

/// 响度统一的目标：-14 LUFS，真峰值 -1 dBFS
const LOUDNORM: &str = "loudnorm=I=-14:TP=-1:LRA=11";
/// 分析素材占进度的比例
const PREPARE: f64 = 0.3;
/// 统一响度时先把混音压低，避免多条声音叠加后削顶
const HEADROOM: f64 = 0.25;

fn quiet(level: &str) -> Vec<OsString> {
    ["-hide_banner", "-nostdin", "-nostats", "-loglevel", level, "-y", "-progress", "pipe:1"].map(OsString::from).into()
}

/// 先测一遍整条声音，再按测得的值做线性增益；静音时不处理
fn measure_loudness(tools: &Toolchain, sound: &Path, cancel: &CancellationToken) -> Result<Option<String>, ExportError> {
    let mut args = quiet("info");

    args.extend(["-i".into(), sound.into(), "-af".into(), format!("{LOUDNORM}:print_format=json").into()]);
    args.extend(["-f", "null", "-"].map(OsString::from));

    let log = run(&tools.ffmpeg, &args, &mut |_| {}, cancel)?;
    let Some(json) = log.rfind('{').and_then(|start| log[start..].find('}').map(|end| &log[start..=start + end])) else { return Ok(None) };
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|error| ExportError::Ffmpeg(format!("loudness measurement: {error}")))?;
    let field = |name: &str| value[name].as_str().and_then(|text| text.parse::<f64>().ok()).filter(|number| number.is_finite());
    let (Some(input), Some(peak), Some(range), Some(threshold), Some(offset)) =
        (field("input_i"), field("input_tp"), field("input_lra"), field("input_thresh"), field("target_offset"))
    else {
        return Ok(None);
    };

    if input < -69.0 {
        return Ok(None);
    }

    Ok(Some(format!(
        "{LOUDNORM}:measured_I={input}:measured_TP={peak}:measured_LRA={range}:measured_thresh={threshold}:offset={offset}:linear=true,aresample=48000"
    )))
}

/// 混音并测响度，返回声音文件与响度统一的滤镜；没有片段发声时为 `None`
fn mix(
    scene: &Scene,
    tools: &Toolchain,
    path: PathBuf,
    normalize: bool,
    stop: &AtomicBool,
    cancel: &CancellationToken,
) -> Result<Option<(PathBuf, Option<String>)>, ExportError> {
    if !scene.mix(&path, if normalize { HEADROOM } else { 1.0 }, stop)? {
        return Ok(None);
    }

    let filter = if normalize { measure_loudness(tools, &path, cancel)? } else { None };

    Ok(Some((path, filter)))
}

/// 把时间线渲染成 MP4：`resolver` 给出各片段的本地素材，`progress` 在渲染中回调（只在调用线程里），`cancel` 取消时停止并删除半成品
pub fn export(
    timeline: &Timeline,
    resolver: &dyn SourceResolver,
    options: &ExportOptions,
    output: &Path,
    progress: impl Fn(Progress),
    cancel: CancellationToken,
) -> Result<ExportReport, ExportError> {
    let started = Instant::now();
    let timeline = timeline.clone().normalized();

    if options.fps == 0 || options.fps > 120 || !(options.ratio.is_finite() && options.ratio > 0.0) {
        return Err(ExportError::Unsupported(format!("invalid frame rate {} or ratio {}", options.fps, options.ratio)));
    }

    let sources = resolve_sources(&timeline, resolver)?;
    let (width, height) = frame_size(options.ratio, options.resolution);
    let scene = Scene::new(&timeline, &sources, (width, height), options.fps, "")?;
    let duration = scene.duration;

    if duration <= 0.0 || timeline.tracks.iter().all(|track| track.items.is_empty()) {
        return Err(ExportError::Empty);
    }

    let bitrate = export_bitrate(options.resolution, duration, options.local).ok_or(ExportError::TooLong)?;
    let tools = Toolchain::locate(options.ffmpeg.as_deref())?;
    let work = tempfile::tempdir()?;
    let picture = work.path().join("picture.mp4");
    let at = |share: f64| progress(Progress { time: duration * share, total: duration });
    let stop = AtomicBool::new(cancel.is_cancelled());

    at(0.0);

    // 抠像与防抖先分析素材，占进度的前三成
    let ready = match scene.preparation() {
        Some(preparation) => {
            preparation.run(&stop, |step| {
                if cancel.is_cancelled() {
                    stop.store(true, Ordering::Relaxed);
                }

                if let Step::Analysing(share) = step {
                    at(share.min(1.0) * PREPARE);
                }
            })?;
            PREPARE
        }
        None => 0.0,
    };

    // 画面与声音同时渲染，任何一边失败时另一边停下
    let (drawn, mixed) = std::thread::scope(|scope| {
        let sound = scope.spawn(|| {
            let mixed = mix(&scene, &tools, work.path().join("sound.wav"), options.normalize, &stop, &cancel);

            if mixed.is_err() {
                stop.store(true, Ordering::Relaxed);
            }

            mixed
        });
        let drawn = scene.render_picture(&picture, bitrate, &stop, |share| {
            if cancel.is_cancelled() {
                stop.store(true, Ordering::Relaxed);
            }

            at(ready + share.min(1.0) * (0.95 - ready));
        });

        if drawn.is_err() {
            stop.store(true, Ordering::Relaxed);
        }

        (drawn, sound.join().unwrap_or_else(|_| Err(ExportError::Engine("the sound mix stopped".into()))))
    });

    if cancel.is_cancelled() {
        return Err(ExportError::Cancelled);
    }

    // 一边失败会让另一边以取消结束，报告失败的那一边
    let sound = match (drawn, mixed) {
        (Err(shotpoet_engine::Error::Cancelled), Err(error)) => return Err(error),
        (Err(error), _) => return Err(error.into()),
        (Ok(()), mixed) => mixed?,
    };

    let partial = output.with_extension("mp4.part");
    let mut args = quiet("info");

    args.extend(["-i".into(), picture.into()]);

    match &sound {
        Some((path, _)) => args.extend(["-i".into(), path.into()]),
        None => args.extend(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"].map(OsString::from)),
    }

    args.extend(["-map", "0:v", "-map", "1:a", "-c:v", "copy"].map(OsString::from));

    if let Some((_, Some(filter))) = &sound {
        args.extend(["-af".into(), filter.into()]);
    }

    args.extend(["-t".into(), format!("{duration:.6}").into()]);
    args.extend(
        ["-c:a", "aac", "-b:a", &AUDIO_BITRATE.to_string(), "-ar", "48000", "-ac", "2", "-movflags", "+faststart", "-f", "mp4"]
            .map(OsString::from),
    );
    args.push(partial.clone().into());

    if let Some(parent) = output.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }

    if let Err(error) = run(&tools.ffmpeg, &args, &mut |time| at(0.95 + (time / duration).min(1.0) * 0.05), &cancel) {
        let _ = std::fs::remove_file(&partial);

        return Err(error);
    }

    std::fs::rename(&partial, output)?;
    at(1.0);

    Ok(ExportReport {
        output: output.to_path_buf(),
        duration,
        width,
        height,
        fps: options.fps,
        video_bitrate: bitrate,
        size: std::fs::metadata(output)?.len(),
        elapsed: started.elapsed(),
    })
}
