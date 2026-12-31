//! AI 标识：给合成好的成片写入 `AIGC` 元数据，并在开头 2 秒的左上角显示「含 AI 生成内容」

use std::ffi::OsString;
use std::path::Path;

use image::{Rgba, RgbaImage, imageops};
use shotpoet_editor::TextStyle;
use shotpoet_engine::text::{FontBook, render};
use tokio_util::sync::CancellationToken;

use crate::error::ExportError;
use crate::export::encoder_args;
use crate::options::{Progress, Resolution, export_bitrate};
use crate::run::run;
use crate::source::probe;
use crate::tools::Toolchain;

const TEXT: &str = "含 AI 生成内容";

/// 角标显示的时长（秒）
const SECONDS: f64 = 2.0;

/// 角标的字号与留白按短边计算
fn badge(width: u32, height: u32) -> Result<RgbaImage, ExportError> {
    let size = (f64::from(width.min(height)) * 0.065).ceil() as u32;
    let pad = size.div_ceil(4);
    let style = TextStyle {
        font: "sans".into(),
        size: 1.0,
        weight: 700,
        italic: None,
        color: "#ffffff".into(),
        stroke: None,
        stroke_color: None,
        shadow: None,
        background: None,
        align: "left".into(),
        line_height: 1.25,
        width: 1.0,
    };
    let text = render(&mut FontBook::load(), TEXT, &style, size * TEXT.len() as u32, size)?
        .ok_or_else(|| ExportError::Unsupported("no usable system font for text".into()))?;
    let mut image = RgbaImage::from_pixel(text.width() + 2 * pad, size + 2 * pad, Rgba([0, 0, 0, 204]));
    let top = (i64::from(image.height()) - i64::from(text.height())) / 2;

    imageops::overlay(&mut image, &text, i64::from(pad), top);

    Ok(image)
}

/// 文件里的标识：`id` 是这份文件的内容编号（十六进制与短横线），不含账户或项目信息
fn metadata(id: &str) -> String {
    format!(
        r#"{{"AIGC":{{"Label":"1","ContentProducer":"ShotPoet","ProduceID":"{id}","ReservedCode1":"","ContentPropagator":"ShotPoet","PropagateID":"{id}","ReservedCode2":""}}}}"#
    )
}

/// 把 `input` 带标识的副本写到 `output`，声音原样保留；取消或失败时不留下 `output`
pub fn mark_generated(
    input: &Path,
    output: &Path,
    id: &str,
    resolution: Resolution,
    fps: u32,
    progress: impl Fn(Progress),
    cancel: &CancellationToken,
) -> Result<(), ExportError> {
    let tools = Toolchain::locate(None)?;
    let source = probe(&tools, input, "film")?.info;
    let bitrate = export_bitrate(resolution, source.duration, true).ok_or(ExportError::TooLong)?;
    let work = tempfile::tempdir()?;
    let label = work.path().join("label.png");

    badge(source.width, source.height)?.save(&label).map_err(|error| ExportError::Io(std::io::Error::other(error)))?;

    let mut args: Vec<OsString> =
        ["-hide_banner", "-nostdin", "-nostats", "-loglevel", "info", "-y", "-progress", "pipe:1", "-i"].map(OsString::from).into();

    args.push(input.into());
    args.push("-i".into());
    args.push(label.into());
    args.extend([
        "-filter_complex".into(),
        format!("[0:v][1:v]overlay=0:0:enable='lt(t,{SECONDS})'[vout]").into(),
        "-map".into(),
        "[vout]".into(),
        "-map".into(),
        "0:a?".into(),
    ]);
    args.extend(encoder_args(tools.pick_encoder()?, bitrate, fps).into_iter().map(OsString::from));
    args.extend(["-c:a", "copy", "-map_metadata", "-1", "-movflags", "+faststart+use_metadata_tags", "-metadata"].map(OsString::from));
    args.push(format!("AIGC={}", metadata(id)).into());
    args.extend(["-f", "mp4"].map(OsString::from));
    args.push(output.into());

    let total = source.duration;
    let result = run(&tools.ffmpeg, &args, &mut |time| progress(Progress { time: time.min(total), total }), cancel);

    if result.is_err() {
        let _ = std::fs::remove_file(output);
    }

    result.map(|_| ())
}
