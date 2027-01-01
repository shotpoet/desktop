//! 视频编辑按实际使用的时长计费，分段分别向上取整，续写的原片部分按型号上限计费

use super::*;
use crate::ui::number::{decimal, integer};

pub(super) fn number(value: f64) -> String {
    if (value - value.round()).abs() < 1e-6 { integer(value.round() as i64) } else { decimal(value, 1) }
}

pub(super) fn tier<'a>(model: &'a Value, spec: &Value) -> Option<&'a Value> {
    array(&model["tiers"]).iter().find(|item| string(&item["key"]) == string(&spec["tier"]))
}

pub(super) fn video_cost(model: &Value, spec: &Value, length: Option<f64>) -> Option<i64> {
    let length = length?;
    let rate = tier(model, spec)?;
    let price = rate["credits"].as_f64()?;
    let whole = |v: f64| ((v - 1e-6).ceil() as i64).max(1);
    let parts = segments::read(spec)?;
    if !parts.is_empty() {
        return parts.into_iter().try_fold(0i64, |sum, part| sum.checked_add(whole(part.length() * price)));
    }
    let seconds = segments::billed(model, spec, length);
    if spec["operation"] == "extend" {
        Some(whole(spec["added"].as_f64()? * price + seconds * rate["sourceCredits"].as_f64().unwrap_or_default()))
    } else {
        Some(whole(seconds * price))
    }
}

pub(super) fn sum(model: &Value, spec: &Value, length: Option<f64>) -> Option<String> {
    let rate = tier(model, spec)?;
    let total = video_cost(model, spec, length)?;
    let parts = segments::read(spec)?;
    let (key, seconds) = if !parts.is_empty() {
        ("canvas.videoEdit.segments.sum", parts.iter().map(|s| s.length()).sum())
    } else {
        let key = if spec["operation"] == "extend" { "canvas.videoEdit.extendSum" } else { "canvas.videoEdit.sum" };
        (key, segments::billed(model, spec, length?))
    };
    Some(t_with(
        key,
        &[
            ("count", parts.len().to_string()),
            ("seconds", number(seconds)),
            ("rate", number(rate["credits"].as_f64()?)),
            ("source", number(rate["sourceCredits"].as_f64().unwrap_or_default())),
            ("added", number(spec["added"].as_f64().unwrap_or_default())),
            ("total", integer(total)),
        ],
    ))
}

// 裁剪接受的最大画面与原片体积，与服务端一致
const CUT_PIXELS: f64 = 4096. * 2304.;
const CUT_BYTES: f64 = 512. * 1048576.;

// 原片的画面、帧率或体积不合型号要求的原因。修改部分时段或从中间续写时先切出片段，长边与体积不受型号限制；另存了预览文件时记录的体积不是原片的，不判断；没有记录的项不判断
fn frame_issue(model: &Value, spec: &Value, movie: &Value) -> Option<String> {
    let read = |value: &Value| value.as_f64().filter(|n| *n > 0.);
    let cut = !array(&spec["segments"]).is_empty() || read(&spec["at"]).is_some();
    if let (Some(width), Some(height)) = (read(&movie["width"]), read(&movie["height"])) {
        if (cut || spec["operation"] == "erase") && width * height > CUT_PIXELS {
            return Some(t("errors.generation.videoPixels"));
        }
        if read(&model["minEdge"]).is_some_and(|min| width.min(height) < min)
            || (!cut && read(&model["maxEdge"]).is_some_and(|max| width.max(height) > max))
        {
            return Some(t("errors.generation.videoEditFrame"));
        }
    }
    if let Some(fps) = read(&movie["fps"])
        && (read(&model["minFps"]).is_some_and(|min| fps < min - 0.1) || read(&model["maxFps"]).is_some_and(|max| fps > max + 0.1))
    {
        return Some(t("errors.generation.videoEditFrame"));
    }
    let original = string(&movie["file"]).is_empty() || string(&movie["video"]).is_empty() || movie["file"] == movie["video"];
    let limit = if cut { Some(CUT_BYTES) } else { read(&model["maxBytes"]) }?;
    (original && read(&movie["storageBytes"]).is_some_and(|bytes| bytes > limit))
        .then(|| t_with("errors.generation.videoEditSize", &[("size", ((limit / 1048576.) as i64).to_string())]))
}

impl Canvas {
    pub(in crate::canvas::inspector) fn video_edit_model(&self, draft: &Value) -> Option<&Value> {
        self.inspector.video.as_deref()?.iter().find(|m| m["id"] == draft["model"] && m["operation"] == draft["videoEdit"]["operation"])
    }

    pub(in crate::canvas::inspector) fn video_prompt_enabled(&self, draft: &Value) -> bool {
        let spec = &draft["videoEdit"];
        if !spec.is_object() {
            return true;
        }
        self.video_edit_model(draft).and_then(|m| m["prompt"].as_bool()).unwrap_or(!matches!(string(&spec["operation"]), "swap" | "motion"))
    }

    pub(in crate::canvas::inspector) fn video_edit_issue(&self, value: &Value, members: &[String]) -> Option<String> {
        let draft = &value["draft"];
        let spec = &draft["videoEdit"];
        let op = string(&spec["operation"]);
        let model = self.video_edit_model(draft)?;
        let inputs = array(&value["inputs"]);
        if let Some(issue) = self.source_issue(inputs, members) {
            return Some(issue);
        }
        let Some(video) = ranges::input(value) else { return Some(t("canvas.audio.needsVideo")) };
        if inputs.iter().filter(|i| i["role"] == "video").count() != 1 {
            return Some(t("canvas.videoEdit.unsupportedInput"));
        }
        let person = matches!(op, "swap" | "motion");
        let pictures = inputs.iter().filter(|i| i["role"] == "ref").count();
        if person && pictures == 0 {
            return Some(t("canvas.videoEdit.needsPerson"));
        }
        let max = if person { 1 } else { model["maxImages"].as_u64().unwrap_or_default() as usize };
        if pictures > max {
            return Some(if max == 0 {
                t("canvas.videoEdit.noImages")
            } else {
                t_with("canvasRanges.images", &[("count", max.to_string())])
            });
        }
        if self.video_prompt_enabled(draft)
            && let Some(max) = model["maxText"].as_u64().filter(|n| *n > 0)
        {
            let count = self.prompt_text(value).trim().chars().count() as u64;
            if count > max {
                return Some(t_with("composer.promptCount", &[("length", count.to_string()), ("max", max.to_string())]));
            }
        }
        let limits = segments::Limits::of(model);
        if op == "extend" {
            let directions = array(&model["directions"]);
            let min = model["minAdded"].as_u64().unwrap_or(1);
            let max = model["maxAdded"].as_u64().unwrap_or(1);
            if spec["added"].as_u64().is_none_or(|n| n < min || n > max)
                || (!directions.is_empty() && !directions.contains(&spec["direction"]))
            {
                return Some(t_with("canvasRanges.added", &[("min", min.to_string()), ("max", max.to_string())]));
            }
        }
        let Some(length) = self.media_length(value) else {
            let (source, _) = self.input_source(video)?;
            if members.iter().any(|id| source["key"] == *id) {
                return None;
            }
            return Some(t(if self.awaiting_length(value) { "canvasRanges.loading" } else { "canvas.audio.unknownLength" }));
        };
        let Some(parts) = segments::read(spec) else {
            return Some(t("canvasRanges.invalid"));
        };
        if !parts.is_empty() {
            if !segments::editable(op) || parts.len() > segments::LIMIT || spec["at"].as_f64().is_some_and(|n| n > 0.) {
                return Some(t("canvasRanges.invalid"));
            }
            if length > segments::MAX_DURATION + 0.1 {
                return Some(t("canvasRanges.tooLong"));
            }
            if !limits.valid(&parts, length) {
                return Some(t_with("canvas.videoEdit.segments.outside", &[("min", number(limits.min)), ("max", number(limits.max))]));
            }
        } else {
            if let Some(at) = spec["at"].as_f64().filter(|v| *v != 0.) {
                if op != "extend"
                    || at <= 0.
                    || at >= length
                    || limits.extend(spec["direction"] == "before", length).is_none_or(|r| at < r.start - 1e-6 || at > r.end + 1e-6)
                {
                    return Some(t("canvas.videoEdit.at.outside"));
                }
            } else if let Some(movie) = self.movie(value) {
                let formats = array(&model["formats"]);
                let file = movie.file.split(['?', '#']).next().unwrap_or_default().to_ascii_lowercase();
                if !formats.is_empty() && !formats.iter().any(|e| file.ends_with(&string(e).to_ascii_lowercase())) {
                    let list =
                        formats.iter().map(|e| string(e).trim_start_matches('.').to_ascii_uppercase()).collect::<Vec<_>>().join(" / ");
                    return Some(t_with("canvas.videoEdit.formats", &[("formats", list)]));
                }
            }
            let retained = segments::retained(spec, length);
            if model["maxSeconds"].is_number() && retained > limits.max + 0.1 && segments::editable(op) && length <= segments::MAX_DURATION
            {
                return Some(t_with("canvas.videoEdit.segments.tooLong", &[("max", number(limits.max))]));
            }
            if (model["minSeconds"].is_number() && retained < limits.min - 1e-6)
                || (model["maxSeconds"].is_number() && retained > limits.max + 0.1)
            {
                return Some(t_with("canvas.audio.sourceLength", &[("min", number(limits.min)), ("max", number(limits.max))]));
            }
        }
        self.input_source(video).and_then(|(_, movie)| frame_issue(model, spec, movie))
    }
}
