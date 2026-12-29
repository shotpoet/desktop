//! Concat 通过无界面的 MCP 创建独立工程，关闭工程锁后由桌面窗口接手

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use shotpoet_editor::{
    ColorAdjust, Ease, Item, Placement, SourceKind, Track, TrackKind, Transform, TransitionKind, default_text_style, source_span, speed_of,
    text_motion,
};
use tokio::fs;

use super::{Mcp, Progress, Project};
use crate::i18n::{t, t_with};

pub(super) const TOOLS: &[&str] = &[
    "concat_version",
    "project_create",
    "media_import",
    "clip_add",
    "title_add",
    "track_add",
    "edit_apply",
    "timeline_read",
    "project_save",
    "project_close",
];

fn created(reply: &Value) -> Result<&str> {
    reply["createdId"].as_str().filter(|s| !s.is_empty()).context(t("editors.protocol"))
}

fn project_name(name: &str) -> String {
    let title: String = name.chars().filter(|c| !c.is_control() && !"\\/:*?\"<>|".contains(*c)).take(40).collect();
    let title = title.trim_matches([' ', '.']);
    format!("{}-", if title.is_empty() { "ShotPoet" } else { title })
}

pub(super) async fn create(client: &mut Mcp, project: &Project, progress: &Progress) -> Result<PathBuf> {
    let dirs = directories::UserDirs::new().context(t("editors.noDirectory"))?;
    let root = dirs.video_dir().unwrap_or_else(|| dirs.home_dir()).join("ShotPoet/Concat");
    fs::create_dir_all(&root).await?;
    let folder = tempfile::Builder::new().prefix(&project_name(&project.name)).tempdir_in(&root)?;
    let path = folder.path();
    let name = path.file_name().and_then(|s| s.to_str()).context(t("editors.noDirectory"))?;
    let (width, height) = project.size;
    let summary = client
        .call(
            "project_create",
            json!({
                "location":root, "name":name, "video":{"width":width,"height":height,"rateNum":30,"rateDen":1}
            }),
        )
        .await?;
    let result = populate(client, project, path, summary, progress).await;
    let close = client.call("project_close", json!({"path":path})).await;
    result?;
    close?;
    ensure!(path.join("project.concat").is_file(), "{}", t("editors.protocol"));
    Ok(folder.keep())
}

async fn populate(client: &mut Mcp, project: &Project, path: &Path, summary: Value, progress: &Progress) -> Result<()> {
    let mut tracks: Vec<String> = summary["timeline"]["tracks"]
        .as_array()
        .context(t("editors.protocol"))?
        .iter()
        .filter_map(|lane| lane["id"].as_str().map(str::to_owned))
        .collect();
    while tracks.len() < project.timeline.tracks.len() {
        tracks.push(created(&client.call("track_add", json!({"path":path,"bottom":true})).await?)?.to_owned());
    }

    // 工程引用自己的素材，清理下载缓存不影响后续剪辑
    let folder = path.join("Media");
    fs::create_dir_all(&folder).await?;
    let total = project.count() + project.media.len();
    let mut done = 0;
    let report = |done: usize| {
        progress.send_replace(t_with("editors.writing", &[("ready", done.to_string()), ("total", total.to_string())]));
    };
    report(done);
    let mut media = Vec::new();
    for (index, file) in project.media.iter().enumerate() {
        let target = folder.join(file.name(index));
        fs::copy(&file.path, &target).await?;
        let imported = client.call("media_import", json!({"path":path,"file":target})).await?;
        media.push(created(&imported)?.to_owned());
        done += 1;
        report(done);
    }

    let mut expected = Vec::new();
    for (track, lane) in project.timeline.tracks.iter().zip(tracks) {
        let mut incoming = 0.;
        for item in &track.items {
            // Concat 的转场以相邻片段的切点为中心，两侧各留出半段重叠区
            let mut place = project.layout.placements[&item.key];
            let head = incoming / 2.;
            let tail = place.overlap / 2.;
            place.start += head;
            place.length -= head + tail;
            incoming = place.overlap;
            let index = project.index(item);
            let added = if let Some(index) = index {
                client.call("clip_add", json!({"path":path,"mediaId":media[index],"trackId":lane,"start":place.start})).await?
            } else {
                client
                    .call(
                        "title_add",
                        json!({"path":path,"trackId":lane,"start":place.start,"duration":place.length,"style":text_style(item)}),
                    )
                    .await?
            };
            let id = created(&added)?;
            let mut commands = Vec::new();
            if let Some(index) = index {
                let length = find_clip(&added, id)?["duration"].as_f64().context(t("editors.protocol"))?;
                let source = &project.media[index].source;
                let (start, end) = if source.kind == SourceKind::Image {
                    (0., place.length * speed_of(item))
                } else {
                    let (start, end) = source_span(item, Some(source));
                    (start + head * speed_of(item), end - tail * speed_of(item))
                };
                if (end - length).abs() > 1e-5 {
                    commands.push(json!({"op":"trimClip","clipId":id,"edge":"end","delta":end-length}));
                }
                if start > 0. {
                    commands.push(json!({"op":"trimClip","clipId":id,"edge":"start","delta":start}));
                    commands.push(json!({"op":"moveClips","moves":[{"clipId":id,"start":place.start}]}));
                }
                if speed_of(item) != 1. {
                    commands.push(json!({"op":"setClipSpeed","clipId":id,"speed":speed_of(item)}));
                }
            }
            appearance(&mut commands, project, track, item, place, id);
            client.call("edit_apply", json!({"path":path,"command":{"op":"batch","commands":commands}})).await?;
            expected.push((id.to_owned(), place));
            done += 1;
            report(done);
        }
    }

    let result = client.call("timeline_read", json!({"path":path})).await?;
    for (id, place) in expected {
        let actual = find_clip(&result, &id)?;
        ensure!(
            ["start", "duration"]
                .into_iter()
                .zip([place.start, place.length])
                .all(|(key, time)| { actual[key].as_f64().is_some_and(|value| (value - time).abs() < 0.04) }),
            "{}",
            t("editors.invalidTime")
        );
    }
    client.call("project_save", json!({"path":path})).await?;
    Ok(())
}

fn find_clip<'a>(summary: &'a Value, id: &str) -> Result<&'a Value> {
    summary["timeline"]["clips"].as_array().and_then(|clips| clips.iter().find(|clip| clip["id"] == id)).context(t("editors.protocol"))
}

fn text_style(item: &Item) -> Value {
    let style = item.style.clone().unwrap_or_else(default_text_style);
    let mut value = json!({
        "content":item.text.as_deref().unwrap_or_default(), "fontSize":style.size, "fontWeight":style.weight,
        "italic":style.italic.unwrap_or_default(), "color":style.color, "align":style.align,
        "strokeWidth":style.stroke.unwrap_or_default() * style.size, "shadow":style.shadow.unwrap_or_default(),
        "lineHeight":style.line_height, "maxWidth":style.width
    });
    if !style.font.is_empty() && style.font != "sans" {
        value["fontFamily"] = json!(style.font);
    }
    if let Some(color) = style.background {
        value["background"] = json!(color);
    }
    if let Some(color) = style.stroke_color {
        value["strokeColor"] = json!(color);
    }
    value
}

fn transition(kind: TransitionKind, duration: f64) -> Value {
    let (name, direction) = match kind {
        TransitionKind::Fade => ("dissolve", None),
        TransitionKind::Black => ("fade-black", None),
        TransitionKind::White => ("fade-white", None),
        TransitionKind::SlideLeft => ("push", Some(0)),
        TransitionKind::SlideRight => ("push", Some(1)),
        TransitionKind::SlideUp => ("push", Some(2)),
        TransitionKind::SlideDown => ("push", Some(3)),
        TransitionKind::WipeLeft => ("linear-wipe", Some(1)),
        TransitionKind::WipeRight => ("linear-wipe", Some(0)),
        TransitionKind::Circle => ("iris", None),
        TransitionKind::Zoom => ("zoom-transition", None),
    };
    let mut spec = json!({"id":format!("concat.{name}"),"duration":duration});
    if let Some(dir) = direction {
        spec["params"] = json!({"direction":dir});
    }
    spec
}

fn color_effects(color: &ColorAdjust) -> Vec<Value> {
    let mut effects = Vec::new();
    let saturation = color.saturation.unwrap_or_default().clamp(-1., 1.);
    let mut params = json!({});
    // Concat 的色温用开尔文值，色调正向偏品红，饱和度负半轴为平方曲线
    for (key, value) in [
        ("brightness", color.brightness.unwrap_or_default() * 60.),
        ("contrast", color.contrast.unwrap_or_default() * 100.),
        ("saturation", if saturation >= 0. { saturation * 50. } else { ((1. + saturation).sqrt() - 1.) * 100. }),
        ("tint", -color.tint.unwrap_or_default() * 100.),
        ("highlights", color.highlights.unwrap_or_default() * 100.),
        ("shadows", color.shadows.unwrap_or_default() * 100.),
    ] {
        if value != 0. {
            params[key] = json!(value.clamp(-100., 100.));
        }
    }
    if let Some(temperature) = color.temperature.filter(|v| *v != 0.) {
        params["temperature"] = json!(6500. - 2000. * temperature.clamp(-1., 1.));
    }
    if params != json!({}) {
        effects.push(json!({"id":"concat.adjust","params":params}));
    }
    if let Some(name @ ("vivid" | "warm" | "cool" | "mono" | "noir" | "vintage" | "film")) = color.filter.as_deref()
        && color.strength.unwrap_or(1.) >= 0.999
    {
        effects.push(json!({"id":format!("concat.{name}")}));
    }
    effects
}

/// 文字动画按剪辑台的曲线写成可编辑的关键帧，保留手动设置的同名参数
fn text_keys(item: &Item, length: f64, mut key: impl FnMut(&str, f64, f64, bool)) {
    let Some(animation) = &item.animation else { return };
    let transform = item.transform.unwrap_or(Transform::IDENTITY);
    let automatic = |name: &str| item.keyframes.as_ref().is_none_or(|frames| !frames.contains_key(name));
    let duration = if animation.duration > 0. { animation.duration } else { 0.4 }.min(length / 2.);
    for (name, entering) in [(animation.enter.as_str(), true), (animation.out.as_str(), false)] {
        if name.is_empty() || name == "none" {
            continue;
        }
        for time in [0., duration / 3., duration * 0.7, duration] {
            let local = if entering { time } else { length - time };
            let motion = text_motion(item, local, length);
            let at = local / length;
            if automatic("opacity") {
                key("opacity", at, motion.opacity * motion.reveal * item.opacity.unwrap_or(1.), false);
            }
            if name == "rise" && automatic("y") {
                key("offsetY", at, transform.y + motion.dy, false);
            }
            if matches!(name, "zoom" | "pop") && automatic("scale") {
                key("scale", at, transform.scale * motion.scale, false);
            }
        }
    }
}

fn appearance(commands: &mut Vec<Value>, project: &Project, track: &Track, item: &Item, place: Placement, id: &str) {
    let transform = item.transform.unwrap_or(Transform::IDENTITY);
    let hidden = track.hidden == Some(true) || track.kind == TrackKind::Audio;
    let mut patch = json!({
        "volume": item.volume.unwrap_or(1.), "muted":track.muted == Some(true) || item.muted == Some(true),
        "fadeIn":item.fade_in.unwrap_or_default(), "fadeOut":item.fade_out.unwrap_or_default(),
        "opacity":if hidden { 0. } else { item.opacity.unwrap_or(1.) },
        "flipH":transform.flip_x.unwrap_or_default(), "flipV":transform.flip_y.unwrap_or_default()
    });
    if let Some(crop) = item.crop {
        patch["crop"] = json!(crop);
    }
    let head = place.start - project.layout.placements[&item.key].start;
    if head > 0.
        && let Some(join) = track.items[place.index - 1].transition
    {
        patch["transitionIn"] = transition(join.kind, head * 2.);
    }
    let mut fit = 1.;
    if let Some(index) = project.index(item) {
        let source = &project.media[index].source;
        if source.kind != SourceKind::Audio && source.width > 0 && source.height > 0 {
            let ratio = (project.size.0 as f64 * source.height as f64) / (project.size.1 as f64 * source.width as f64);
            if item.fit.as_deref() == Some("cover") {
                fit = ratio.max(1. / ratio);
            } else if track.is_main() && ((ratio - 1.).abs() > 0.002 || transform != Transform::IDENTITY || item.crop.is_some()) {
                patch["background"] = json!({"kind":"blur","amount":0.5});
            }
            if let Some(color) = item.color.as_ref() {
                patch["videoEffects"] = json!(color_effects(color));
            }
        }
    }
    commands.push(json!({"op":"updateClip","clipId":id,"patch":patch}));
    if !hidden && (transform != Transform::IDENTITY || fit != 1.) {
        commands.push(json!({"op":"setClipTransform","clipId":id,"offsetX":transform.x,"offsetY":transform.y,
            "scale":transform.scale * fit, "rotation":transform.rotation}));
    }
    let mut key = |property: &str, at: f64, value: f64, ease: bool| {
        let mut cmd = json!({"op":"setClipKey","clipId":id,"property":property,"at":at.clamp(0.,1.),"value":value});
        if ease {
            cmd["ease"] = json!([0.42, 0., 0.58, 1.]);
        }
        commands.push(cmd);
    };
    for (name, frames) in item.keyframes.iter().flatten() {
        let property = match name.as_str() {
            "x" => "offsetX",
            "y" => "offsetY",
            "scale" | "rotation" | "opacity" | "volume" => name.as_str(),
            _ => continue,
        };
        if hidden && property != "volume" {
            continue;
        }
        for (i, frame) in frames.iter().enumerate() {
            let ease = i > 0 && frames[i - 1].ease == Some(Ease::InOut);
            key(property, (frame.t - head) / place.length, if property == "scale" { frame.v * fit } else { frame.v }, ease);
        }
    }
    if !hidden && track.kind == TrackKind::Text {
        text_keys(item, place.length, &mut key);
    }
    if !hidden && item.keyframes.as_ref().is_none_or(|frames| !frames.contains_key("opacity")) {
        let opacity = item.opacity.unwrap_or(1.);
        let enter = if track.is_main() && place.index == 0 { track.intro } else { item.enter };
        let exit = if track.is_main() && place.index + 1 == track.items.len() { track.outro } else { item.exit };
        if let Some(fade) = enter.filter(|e| e.duration > 0. && matches!(e.kind, TransitionKind::Fade | TransitionKind::Black)) {
            key("opacity", 0., 0., false);
            key("opacity", (fade.duration / place.length).min(0.5), opacity, false);
        }
        if let Some(fade) = exit.filter(|e| e.duration > 0. && matches!(e.kind, TransitionKind::Fade | TransitionKind::Black)) {
            key("opacity", 1. - (fade.duration / place.length).min(0.5), opacity, false);
            key("opacity", 1., 0., false);
        }
    }
    if !hidden && item.keyframes.as_ref().is_none_or(|frames| !frames.contains_key("scale")) {
        let (from, to) = item.zoom_range();
        if (from, to) != (1., 1.) {
            key("scale", 0., from * transform.scale * fit, false);
            key("scale", 1., to * transform.scale * fit, false);
        }
    }
}
