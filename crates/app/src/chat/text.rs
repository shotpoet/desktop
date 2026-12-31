//! 对话文案：操作记录与事件的英文原文按界面语言改写、剧本预览、计划参数小字

use std::sync::LazyLock;

use regex::Regex;
use shotpoet_core::agent::PlanItem;
use shotpoet_core::api::models::{InputCounts, InputMode, Kind, Model};

use crate::i18n::{t, t_with};

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("valid pattern")
}

/// 操作记录的英文原文（如 `Created 2 shots, Updated 1 shot in EP01`）按界面语言改写，认不出的原样显示
pub fn operation_text(text: &str) -> String {
    static PARTS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
        vec![
            (re(r"^Created (\d+) shots?$"), "createdShots"),
            (re(r"^Updated (\d+) shots?$"), "updatedShots"),
            (re(r"^Removed (\d+) shots?$"), "removedShots"),
            (re(r"^Added (\d+) assets?$"), "addedAssets"),
            (re(r"^Updated (\d+) assets?$"), "updatedAssets"),
            (re(r"^Adopted (\d+) versions?$"), "adoptedVersions"),
        ]
    });
    static SHOTS: LazyLock<Regex> = LazyLock::new(|| re(r"^Updated shots in (EP\d+)$"));
    static SCOPED: LazyLock<Regex> = LazyLock::new(|| re(r"^(.*) in (EP\d+)$"));

    if text == "Updated script" {
        return t("agent.operations.script");
    }

    if text == "Withdrew plan" {
        return t("agent.operations.withdrewPlan");
    }

    if let Some(found) = SHOTS.captures(text) {
        return t_with("agent.operations.shotsUpdated", &[("episode", found[1].to_owned())]);
    }

    let scoped = SCOPED.captures(text);
    let body = scoped.as_ref().map_or(text, |found| found.get(1).map_or(text, |item| item.as_str()));
    let mut translated = Vec::new();

    for part in body.split(", ") {
        let Some((pattern, key)) = PARTS.iter().find(|(pattern, _)| pattern.is_match(part)) else { return text.to_owned() };
        let count = pattern.captures(part).and_then(|found| found[1].parse::<i64>().ok()).unwrap_or(0);

        translated.push(t_with(&format!("agent.operations.{key}"), &[("count", count.to_string())]));
    }

    let changes = translated.join(&t("agent.operations.separator"));

    match scoped {
        Some(found) => t_with("agent.operations.inEpisode", &[("changes", changes), ("episode", found[2].to_owned())]),
        None => changes,
    }
}

fn episode_label(number: &str) -> String {
    format!("EP {:0>2}", number)
}

fn shot_label(number: &str) -> String {
    format!("{:0>2}", number)
}

fn kind_name(kind: &str) -> String {
    t(match kind {
        "character" => "agent.assets.character",
        "scene" => "agent.assets.scene",
        _ => "agent.assets.prop",
    })
    .to_lowercase()
}

/// 剧本改动的段落标识：正文小节显示标题（开头显示为剧本），世界观小节显示为世界观，镜头字段显示为故事板，规格显示为项目设置，去重后以分隔符相连
fn section_names(list: &str) -> String {
    let mut names: Vec<String> = Vec::new();

    for id in list.split(", ") {
        let head = id.split(['.', ':']).next().unwrap_or_default();
        let key = match head {
            "shot" => Some("agent.workspace.storyboard"),
            "worldview" => Some("agent.script.worldview"),
            "spec" => Some("agent.workspace.settings"),
            "overview" | "style" | "character" | "episode" => Some("agent.script.title"),
            _ => None,
        };
        let name = match id.strip_prefix("body:") {
            Some("") => t("agent.script.title"),
            Some(title) => title.to_owned(),
            None => key.map_or_else(|| id.to_owned(), t),
        };

        if !names.contains(&name) {
            names.push(name);
        }
    }

    names.join(&t("agent.operations.separator"))
}

/// 常见事件的英文原文按界面语言改写，带用户原文的部分（原因、项名）原样保留，其余事件原样显示
pub fn event_text(text: &str) -> String {
    type Rule = (Regex, Box<dyn Fn(&regex::Captures) -> String + Send + Sync>);

    static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
        fn rule(pattern: &str, render: impl Fn(&regex::Captures) -> String + Send + Sync + 'static) -> Rule {
            (re(pattern), Box::new(render))
        }

        let plain = |pattern: &'static str, key: &'static str| rule(pattern, move |_| t(key));
        let with_count =
            |pattern: &'static str, key: &'static str| rule(pattern, move |found| t_with(key, &[("count", found[1].to_owned())]));

        vec![
            plain(r"^The user confirmed the script$", "agent.events.confirmedScript"),
            rule(r"(?s)^The user requested changes: (.+)$", |found| {
                t_with("agent.events.requestedChangesReason", &[("reason", found[1].to_owned())])
            }),
            plain(r"^The user requested changes$", "agent.events.requestedChanges"),
            plain(r"^The user stopped the agent$", "agent.events.stopped"),
            with_count(r"^The user ran plan \w+: (\d+) items$", "agent.events.ranPlan"),
            rule(r"(?s)^The user declined plan \w+, reason: (.+)$", |found| {
                t_with("agent.events.declinedPlanReason", &[("reason", found[1].to_owned())])
            }),
            plain(r"^The user declined plan \w+$", "agent.events.declinedPlan"),
            with_count(r"^The user confirmed adoption: (\d+) items$", "agent.events.confirmedAdoption"),
            rule(r"^The user added episode (\d+)$", |found| t_with("agent.events.addedEpisode", &[("episode", episode_label(&found[1]))])),
            rule(r"^The user deleted episode (\d+)$", |found| {
                t_with("agent.events.deletedEpisode", &[("episode", episode_label(&found[1]))])
            }),
            rule(r"^The user reordered the shots of episode (\d+)$", |found| {
                t_with("agent.events.reorderedShots", &[("episode", episode_label(&found[1]))])
            }),
            plain(r"^The user reordered the episodes$", "agent.events.reorderedEpisodes"),
            with_count(r"^The user generated (\d+) segment videos from the storyboard \(plan \w+\)$", "agent.events.generatedSegments"),
            rule(r"(?s)^The user edited the script: (.+)$", |found| {
                t_with("agent.events.editedScript", &[("sections", section_names(&found[1]))])
            }),
            plain(r"^The user edited the script$", "agent.events.editedScriptPlain"),
            rule(r"(?s)^The user added version (\d+) to the (character|scene|prop) \x22(.+)\x22$", |found| {
                t_with(
                    "agent.events.addedVersion",
                    &[("number", found[1].to_owned()), ("kind", kind_name(&found[2])), ("name", found[3].to_owned())],
                )
            }),
            rule(r"(?s)^The user switched the (character|scene|prop) \x22(.+)\x22 to version (\d+)$", |found| {
                t_with(
                    "agent.events.switchedVersion",
                    &[("kind", kind_name(&found[1])), ("name", found[2].to_owned()), ("number", found[3].to_owned())],
                )
            }),
            rule(r"(?s)^The user edited the (character|scene|prop) \x22(.+)\x22$", |found| {
                t_with("agent.events.editedAsset", &[("kind", kind_name(&found[1])), ("name", found[2].to_owned())])
            }),
            rule(r"(?s)^The user deleted the (character|scene|prop) \x22(.+)\x22$", |found| {
                t_with("agent.events.deletedAsset", &[("kind", kind_name(&found[1])), ("name", found[2].to_owned())])
            }),
            rule(r"(?s)^The user added the (character|scene|prop) \x22(.+)\x22$", |found| {
                t_with("agent.events.addedAsset", &[("kind", kind_name(&found[1])), ("name", found[2].to_owned())])
            }),
            rule(r"(?s)^The user generated an image for the (character|scene|prop) \x22(.+)\x22 from the assets \(plan \w+\)$", |found| {
                t_with("agent.events.generatedAsset", &[("kind", kind_name(&found[1])), ("name", found[2].to_owned())])
            }),
            rule(r"^The user added Shot (\d+) (image|video) v(\d+)$", |found| {
                t_with(
                    if &found[2] == "video" { "agent.events.addedVideo" } else { "agent.events.addedImage" },
                    &[("shot", shot_label(&found[1])), ("number", found[3].to_owned())],
                )
            }),
            rule(r"^The user adopted Shot (\d+) (image|video) v(\d+)$", |found| {
                t_with(
                    if &found[2] == "video" { "agent.events.adoptedVideo" } else { "agent.events.adoptedImage" },
                    &[("shot", shot_label(&found[1])), ("number", found[3].to_owned())],
                )
            }),
            rule(r"^The user restored shot (\d+) \(\w+\)$", |found| {
                t_with("agent.events.restoredShot", &[("shot", shot_label(&found[1]))])
            }),
            rule(r"^The user skipped shot (\d+) \(\w+\)$", |found| t_with("agent.events.skippedShot", &[("shot", shot_label(&found[1]))])),
            rule(r"^The user deleted shot (\d+) \(\w+\)$", |found| t_with("agent.events.deletedShot", &[("shot", shot_label(&found[1]))])),
            rule(r"^The user retried (.+) in plan \w+(?: with model .+)?$", |found| {
                t_with("agent.events.retried", &[("name", found[1].to_owned())])
            }),
            rule(r"^The user skipped (.+) in plan \w+$", |found| t_with("agent.events.skipped", &[("name", found[1].to_owned())])),
            rule(r"^The user cancelled (.+) in plan \w+$", |found| t_with("agent.events.cancelled", &[("name", found[1].to_owned())])),
            rule(r"^Retried (.+?)(?: with .+)? \(attempt (\d+)\)$", |found| {
                t_with("agent.events.autoRetried", &[("name", found[1].to_owned()), ("attempt", found[2].to_owned())])
            }),
            rule(r"^Plan \w+ finished: (\d+) succeeded, (\d+) failed, (\d+) skipped$", |found| {
                t_with(
                    "agent.events.planFinished",
                    &[("succeeded", found[1].to_owned()), ("failed", found[2].to_owned()), ("skipped", found[3].to_owned())],
                )
            }),
        ]
    });

    for (pattern, render) in RULES.iter() {
        if let Some(found) = pattern.captures(text) {
            return render(&found);
        }
    }

    text.to_owned()
}

/// 已由卡片的时间线行表示的事件，不再单独显示：确认剧本、要求修改、执行或拒绝计划、确认采用与计划结束，
/// 连续生成卡的开始、暂不生成与队列结束，精修卡的打开工具与暂不处理
pub fn event_covered(text: &str) -> bool {
    static COVERED: LazyLock<Vec<Regex>> = LazyLock::new(|| {
        vec![
            re(r"^The user confirmed the script$"),
            re(r"^The user requested changes"),
            re(r"^The user ran plan \w+:"),
            re(r"^The user declined plan \w+"),
            re(r"^The user confirmed adoption:"),
            re(r"^Plan \w+ finished:"),
            re(r"^The user (?:started|declined) run \w+"),
            re(r"^The user (?:opened \w+ from|declined) edit card \w+"),
            re(r"^Run \w+ (?:finished|was stopped by the user):"),
        ]
    });

    COVERED.iter().any(|pattern| pattern.is_match(text))
}

/// 剧本预览：标题、副标题、第一个 `##` 小节的标题与正文，Markdown 记号去掉，只留文字
#[derive(Default)]
pub struct ScriptPreview {
    pub title: String,
    pub subtitle: String,
    pub section: String,
    pub text: String,
}

pub fn script_preview(body: &str) -> ScriptPreview {
    static LIST: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*(?:[-*+]|\d+\.)\s+"));
    static MARKS: LazyLock<Regex> = LazyLock::new(|| re(r"[*_`~]+"));
    static LINK: LazyLock<Regex> = LazyLock::new(|| re(r"\[([^\]]*)\]\([^)]*\)"));

    let plain = |line: &str| -> String {
        let line = LIST.replace(line, "");
        let line = MARKS.replace_all(&line, "");

        LINK.replace_all(&line, "$1").trim().to_owned()
    };
    let lines: Vec<&str> = body.split('\n').collect();
    let title_index = lines.iter().position(|line| line.starts_with("# "));
    let section_index = lines.iter().position(|line| line.starts_with("## "));
    let start = title_index.map_or(0, |index| index + 1);
    let end = section_index.unwrap_or(lines.len()).max(start);
    let subtitle =
        lines[start..end].iter().map(|line| plain(line)).find(|line| !line.is_empty() && !line.starts_with('#')).unwrap_or_default();
    let rest: &[&str] = section_index.map_or(&[][..], |index| &lines[index + 1..]);
    let stop = rest.iter().position(|line| line.starts_with("## ")).unwrap_or(rest.len());
    let text = rest[..stop]
        .iter()
        .filter(|line| !line.starts_with('#'))
        .map(|line| plain(line))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    ScriptPreview {
        title: title_index.map(|index| plain(lines[index].trim_start_matches('#').trim_start())).unwrap_or_default(),
        subtitle,
        section: section_index.map(|index| plain(lines[index].trim_start_matches('#').trim_start())).unwrap_or_default(),
        text,
    }
}

/// 把文字切成可以换行的片段：中日文逐字，英文与数字连同其后的空白为一段；换行符单独成段
pub fn wrap_units(text: &str) -> Vec<String> {
    let mut units: Vec<String> = Vec::new();
    let mut word = String::new();

    for ch in text.chars() {
        if ch == '\n' {
            if !word.is_empty() {
                units.push(std::mem::take(&mut word));
            }
            units.push("\n".into());
        } else if ch.is_ascii_alphanumeric() || (!ch.is_ascii() && ch.is_alphanumeric() && !is_wide(ch)) {
            // 一个词里已经出现空白后，再遇到字母说明是下一个词
            if word.ends_with(' ') {
                units.push(std::mem::take(&mut word));
            }
            word.push(ch);
        } else if ch == ' ' {
            word.push(ch);
        } else if is_wide(ch) || !ch.is_ascii() {
            if !word.is_empty() {
                units.push(std::mem::take(&mut word));
            }
            units.push(ch.to_string());
        } else {
            if word.ends_with(' ') {
                units.push(std::mem::take(&mut word));
            }
            word.push(ch);
        }
    }

    if !word.is_empty() {
        units.push(word);
    }

    units
}

fn is_wide(ch: char) -> bool {
    matches!(ch as u32, 0x2E80..=0x9FFF | 0xA960..=0xA97F | 0xAC00..=0xD7FF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFFEF)
}

/// 参数小字：比例 · 分辨率[ · 时长][ · 参考音频][ · 无声]，`silent` 为假时不标无声（旁边另有声音开关）
pub fn plan_params(item: &PlanItem, silent: bool) -> String {
    let video = item.kind == "video";
    let mut parts = vec![item.ratio.clone(), item.resolution.clone()];

    if video {
        if let Some(duration) = item.duration.filter(|duration| *duration > 0.0) {
            parts.push(format!("{}s", number(duration)));
        }
        if !item.audios.is_empty() {
            parts.push(t("composer.tags.audioRef"));
        }
        if silent && item.sound == Some(false) {
            parts.push(t("agent.cards.silent"));
        }
    }

    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

/// 去掉多余的小数：`5.0` 为 `5`
pub fn number(value: f64) -> String {
    if value.fract() == 0.0 { format!("{}", value as i64) } else { format!("{value}") }
}

/// 千分位的整数
pub fn format_number(value: i64) -> String {
    let digits = value.abs().to_string();
    let mut out = String::new();

    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }

    if value < 0 { format!("-{out}") } else { out }
}

fn item_mode(model: &Model, item: &PlanItem) -> InputMode {
    match item.mode.as_deref() {
        Some("text") => InputMode::Text,
        Some("image") => InputMode::Image,
        Some("reference") => InputMode::Reference,
        Some("frames") => InputMode::Frames,
        Some("video") => InputMode::Video,
        _ => {
            let references = if item.refs.is_empty() { u32::from(item.start_frame.is_some()) } else { item.refs.len() as u32 };

            InputMode::of(model.kind, InputCounts { references, audios: item.audios.len() as u32, ..InputCounts::default() })
        }
    }
}

/// 模型能否以计划项的生成方式承接它的比例、分辨率、时长、参考图与参考音频数量，规则同后端的 `upstream.Capabilities.Validate`
pub fn fits_item(model: &Model, item: &PlanItem) -> bool {
    let mode = item_mode(model, item);
    let capabilities = model.capabilities_of(Some(mode));
    let references = if item.refs.is_empty() { i64::from(item.start_frame.is_some()) } else { item.refs.len() as i64 };
    let audios = item.audios.len() as i64;

    if references > capabilities.max_references || references < capabilities.min_references || audios > capabilities.max_audios {
        return false;
    }

    let ratios = capabilities.ratios_by_resolution.get(&item.resolution).map(Vec::as_slice).unwrap_or_default();

    if !capabilities.resolutions.contains(&item.resolution)
        || !capabilities.ratios.contains(&item.ratio)
        || (!ratios.is_empty() && !ratios.contains(&item.ratio))
    {
        return false;
    }

    if model.kind != Kind::Video {
        return true;
    }

    let duration = item.duration.unwrap_or(0.0) as i64;
    let durations = capabilities.duration_by_resolution.get(&item.resolution).map(Vec::as_slice).unwrap_or_default();

    capabilities.durations.contains(&duration) && (durations.is_empty() || durations.contains(&duration))
}

/// 模型以计划项的生成方式能否出声
pub fn silent_model(model: &Model, item: &PlanItem) -> bool {
    model.capabilities_of(Some(item_mode(model, item))).sound == "off"
}

/// 不同模型与参数的项各取一行模型小字
pub fn model_lines(items: &[PlanItem]) -> Vec<&PlanItem> {
    let mut seen = std::collections::HashSet::new();

    items.iter().filter(|item| seen.insert(format!("{}|{}", item.model, plan_params(item, true)))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operations_and_events() {
        assert_eq!(
            operation_text("Created 2 shots, Updated 1 shot in EP01"),
            t_with(
                "agent.operations.inEpisode",
                &[
                    (
                        "changes",
                        format!(
                            "{}{}{}",
                            t_with("agent.operations.createdShots", &[("count", "2".into())]),
                            t("agent.operations.separator"),
                            t_with("agent.operations.updatedShots", &[("count", "1".into())])
                        )
                    ),
                    ("episode", "EP01".into())
                ]
            )
        );
        assert_eq!(operation_text("unknown thing"), "unknown thing");
        assert!(event_covered("The user ran plan ab: 3 items"));
        assert_eq!(event_text("custom"), "custom");
        assert_ne!(event_text("The user stopped the agent"), "The user stopped the agent");
    }

    #[test]
    fn preview() {
        let preview = script_preview("# 夜景短片\n\n一个关于**雨夜**的故事。\n\n## 开场\n\n- 林夏出场\n- 下雨\n\n## 第二幕\n\n无");
        assert_eq!(preview.title, "夜景短片");
        assert_eq!(preview.subtitle, "一个关于雨夜的故事。");
        assert_eq!(preview.section, "开场");
        assert_eq!(preview.text, "林夏出场\n下雨");
    }

    #[test]
    fn models_fit_plan_items_by_capabilities() {
        let model = |value: serde_json::Value| -> Model { serde_json::from_value(value).unwrap() };
        let item = |value: serde_json::Value| -> PlanItem { serde_json::from_value(value).unwrap() };
        let video = model(
            serde_json::json!({ "id": "v", "kind": "video", "capabilities": { "ratios": ["16:9"], "resolutions": ["1080p"], "durations": [5, 10], "maxReferences": 2, "sound": "off" } }),
        );
        let plan = item(serde_json::json!({ "kind": "video", "ratio": "16:9", "resolution": "1080p", "duration": 5, "refs": ["a"] }));

        assert!(fits_item(&video, &plan));
        assert!(silent_model(&video, &plan));
        // 比例、时长、参考图数量超出时承接不了
        assert!(!fits_item(&video, &item(serde_json::json!({ "kind": "video", "ratio": "9:16", "resolution": "1080p", "duration": 5 }))));
        assert!(!fits_item(&video, &item(serde_json::json!({ "kind": "video", "ratio": "16:9", "resolution": "1080p", "duration": 7 }))));
        assert!(!fits_item(
            &video,
            &item(serde_json::json!({ "kind": "video", "ratio": "16:9", "resolution": "1080p", "duration": 5, "refs": ["a", "b", "c"] }))
        ));
    }

    #[test]
    fn wrapping_units() {
        assert_eq!(wrap_units("你好，ab cd\nef"), ["你", "好", "，", "ab ", "cd", "\n", "ef"]);
        assert_eq!(wrap_units("hello world"), ["hello ", "world"]);
        assert!(wrap_units("").is_empty());
    }

    #[test]
    fn numbers() {
        assert_eq!(format_number(1234567), "1,234,567");
        assert_eq!(number(5.0), "5");
        assert_eq!(number(2.5), "2.5");
    }
}
