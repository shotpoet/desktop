//! 配音文字含连线带入的正文。计费时可包含语气，文字上限单独计算

use super::*;

const MAX_DRAFT: usize = 5_000;
const MAX_STYLE: u64 = 500;

pub(in crate::canvas::inspector) fn oversized(spec: &Value) -> bool {
    ["style", "lyrics"].into_iter().any(|key| {
        let text = string(&spec[key]);
        text.len() > MAX_DRAFT && text.chars().nth(MAX_DRAFT).is_some()
    })
}

fn count_issue(text: &str, limit: u64, key: &str) -> Option<String> {
    if limit == 0 || text.len() as u64 <= limit {
        return None;
    }
    let count = text.chars().count() as u64;
    (count > limit).then(|| t_with(key, &[("length", count.to_string()), ("max", limit.to_string())]))
}

fn length_issue(model: &Value, seconds: Option<f64>, source: bool) -> Option<String> {
    let max = model["maxSeconds"].as_u64().filter(|n| *n > 0)?;
    let min = model["minSeconds"].as_u64().unwrap_or(1);
    if seconds.is_some_and(|n| n >= min as f64 && n <= max as f64) {
        return None;
    }
    let key = if source { "canvas.audio.sourceLength" } else { "canvasFixed.duration" };
    Some(t_with(key, &[("min", min.to_string()), ("max", max.to_string())]))
}

impl Canvas {
    pub(in crate::canvas::inspector) fn audio_model(&self, draft: &Value) -> Option<&Value> {
        self.inspector.audio.as_deref()?.iter().find(|m| m["id"] == draft["model"] && m["operation"] == draft["audio"]["operation"])
    }

    pub(in crate::canvas::inspector) fn audio_issue(&self, value: &Value, members: &[String]) -> Option<String> {
        let draft = &value["draft"];
        let spec = &draft["audio"];
        let model = self.audio_model(draft)?;
        let op = string(&spec["operation"]);
        if matches!(op, "separate" | "dub") {
            let Some(link) = ranges::input(value) else {
                return Some(t(if op == "dub" { "canvas.audio.needsVideo" } else { "canvas.audio.needsAudio" }));
            };
            let (source, file) = self.input_source(link)?;
            if !members.iter().any(|id| source["key"] == *id) {
                if op == "dub" && !dub_format(file) {
                    return Some(t("canvasFixed.dubFormat"));
                }
                let Some(seconds) = self.media_length(value) else {
                    return Some(t(if self.awaiting_length(value) { "canvasRanges.loading" } else { "canvas.audio.unknownLength" }));
                };
                if let Some(issue) = length_issue(model, Some(seconds), true) {
                    return Some(issue);
                }
            }
            if op == "separate" {
                return None;
            }
        }
        let prompt = self.prompt_text(value);
        if prompt.is_empty() {
            return Some(t("canvas.run.blocked.prompt"));
        }
        if let Some(issue) = count_issue(&prompt, model["maxText"].as_u64().unwrap_or(0), "composer.promptCount") {
            return Some(issue);
        }
        if model["style"] == true
            && let Some(issue) = count_issue(string(&spec["style"]).trim(), MAX_STYLE, "canvasFixed.style")
        {
            return Some(issue);
        }
        if !(model["instrumental"] == true && spec["instrumental"] == true)
            && let Some(issue) = count_issue(string(&spec["lyrics"]).trim(), model["maxLyrics"].as_u64().unwrap_or(0), "canvasFixed.lyrics")
        {
            return Some(issue);
        }
        let voices = array(&model["voices"]);
        if !voices.is_empty() && !string(&spec["voice"]).is_empty() && !voices.iter().any(|v| v["id"] == spec["voice"]) {
            return Some(t("canvasFixed.voice"));
        }
        if let Some(speed) = spec["speed"].as_f64().filter(|v| *v != 1. && *v != 0.)
            && let (Some(min), Some(max)) = (model["speed"]["min"].as_f64(), model["speed"]["max"].as_f64())
            && !(min..=max).contains(&speed)
        {
            return Some(t("canvasFixed.speed"));
        }
        if matches!(op, "music" | "effect") {
            return length_issue(model, draft["duration"].as_u64().map(|n| n as f64), false);
        }
        None
    }
}

fn dub_format(file: &Value) -> bool {
    let path = file["video"].as_str().or_else(|| file["file"].as_str()).unwrap_or_default();
    if let Some((_, extension)) = path.split(['?', '#']).next().and_then(|s| s.rsplit('/').next()).and_then(|s| s.rsplit_once('.'))
        && !extension.eq_ignore_ascii_case("mp4")
        && !extension.eq_ignore_ascii_case("mov")
    {
        return false;
    }
    let width = file["width"].as_u64().unwrap_or_default();
    let height = file["height"].as_u64().unwrap_or_default();
    width.min(height) <= 1088 && width.max(height) <= 2580
}
