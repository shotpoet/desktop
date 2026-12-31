//! 导出入口：解析素材、算布局与码率、生成滤镜图并调用 ffmpeg 渲染成 MP4

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use shotpoet_editor::{Timeline, layout_timeline};
use tokio_util::sync::CancellationToken;

use crate::error::ExportError;
use crate::graph::{self, Params, Plan};
use crate::options::{AUDIO_BITRATE, ExportOptions, Progress, export_bitrate, frame_size};
use crate::run::run;
use crate::source::{Source, SourceResolver, source_id};
use crate::tools::Toolchain;

/// 导出用到的滤镜
const REQUIRED_FILTERS: [&str; 19] = [
    "scale",
    "overlay",
    "xfade",
    "concat",
    "color",
    "fade",
    "fps",
    "tpad",
    "trim",
    "setpts",
    "format",
    "gblur",
    "colorchannelmixer",
    "lut3d",
    "amix",
    "adelay",
    "atempo",
    "afade",
    "anullsrc",
];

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
    /// 用到的视频编码器
    pub encoder: String,
    /// 成片大小（字节）
    pub size: u64,
    /// 降级处理与不支持的特性
    pub warnings: Vec<String>,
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

fn input_args(plan: &Plan) -> Vec<OsString> {
    plan.inputs.iter().flatten().map(OsString::from).collect()
}

/// 响度统一的目标：-14 LUFS，真峰值 -1 dBFS
const LOUDNORM: &str = "loudnorm=I=-14:TP=-1:LRA=11";

/// 先测一遍整条声音，再按测得的值做线性增益（与旧版一次整体增益的做法一致）；静音时不处理
fn measure_loudness(
    tools: &Toolchain,
    plan: &Plan,
    on_time: &mut dyn FnMut(f64),
    cancel: &CancellationToken,
) -> Result<Option<String>, ExportError> {
    let mut args: Vec<OsString> =
        ["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info", "-progress", "pipe:1"].map(OsString::from).into();

    args.extend(input_args(plan));
    args.extend([
        "-filter_complex".into(),
        plan.audio_complex(&format!("{LOUDNORM}:print_format=json")).into(),
        "-map".into(),
        "[aout]".into(),
        "-f".into(),
        "null".into(),
        "-".into(),
    ]);

    let log = run(&tools.ffmpeg, &args, on_time, cancel)?;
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

/// 把时间线渲染成 MP4：`resolver` 给出各片段的本地素材，`progress` 在渲染中回调（只在调用线程里），`cancel` 取消时杀掉 ffmpeg 并删除半成品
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
    let layout = layout_timeline(&timeline, |item| sources.get(&item.key).map(|source| &source.info));

    if layout.duration <= 0.0 || timeline.tracks.iter().all(|track| track.items.is_empty()) {
        return Err(ExportError::Empty);
    }

    let duration = layout.duration;
    let (width, height) = frame_size(options.ratio, options.resolution);
    let bitrate = export_bitrate(options.resolution, duration, options.local).ok_or(ExportError::TooLong)?;
    let tools = Toolchain::locate(options.ffmpeg.as_deref())?;

    tools.require_filters(&REQUIRED_FILTERS)?;

    let encoder = tools.pick_encoder()?;
    let work = tempfile::tempdir()?;
    let params = Params { width, height, fps: options.fps };
    let plan = graph::build(&timeline, &layout, &sources, &params, work.path())?;
    let total = duration;

    let normalizing = options.normalize && plan.audible;
    let mut tail: Option<String> = None;

    if normalizing {
        tail = measure_loudness(&tools, &plan, &mut |time| progress(Progress { time: time.min(duration) * 0.1, total }), &cancel)?;
    }

    let base = if tail.is_some() { 0.1 } else { 0.0 };
    let partial = output.with_extension("mp4.part");
    let mut args: Vec<OsString> =
        ["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info", "-y", "-progress", "pipe:1"].map(OsString::from).into();

    args.extend(input_args(&plan));
    args.extend([
        "-filter_complex".into(),
        plan.filter_complex(tail.as_deref()).into(),
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "[aout]".into(),
        "-t".into(),
        format!("{duration:.6}").into(),
        "-r".into(),
        options.fps.to_string().into(),
    ]);
    args.extend(encoder_args(encoder, bitrate, options.fps).into_iter().map(OsString::from));
    args.extend(
        ["-c:a", "aac", "-b:a", &AUDIO_BITRATE.to_string(), "-ar", "48000", "-ac", "2", "-movflags", "+faststart", "-f", "mp4"]
            .map(OsString::from),
    );
    args.push(partial.clone().into());

    if let Some(parent) = output.parent().filter(|parent| !parent.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }

    progress(Progress { time: duration * base, total });

    let result = run(
        &tools.ffmpeg,
        &args,
        &mut |time| progress(Progress { time: (base * duration + time.min(duration) * (1.0 - base)).min(duration), total }),
        &cancel,
    );

    match result {
        Ok(_) => {
            std::fs::rename(&partial, output)?;
            progress(Progress { time: duration, total });

            Ok(ExportReport {
                output: output.to_path_buf(),
                duration,
                width,
                height,
                fps: options.fps,
                video_bitrate: bitrate,
                encoder: encoder.to_owned(),
                size: std::fs::metadata(output)?.len(),
                warnings: plan.warnings,
                elapsed: started.elapsed(),
            })
        }
        Err(error) => {
            let _ = std::fs::remove_file(&partial);

            Err(error)
        }
    }
}
