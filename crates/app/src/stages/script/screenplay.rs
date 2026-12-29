//! 分场剧本与台词本共用对白解析和估时，按集内出现顺序区分重复台词

use std::sync::LazyLock;

use regex::Regex;
use shotpoet_core::agent::Episode;

static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(#{1,6})\s+(.*?)\s*#*\s*$").unwrap());
static MARKER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\\?\[([^\]\\]{1,24})\\?\]\s*").unwrap());
static LINE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"^([^\s\[\]：:（）()，,。！？!?；;“”"「」][^\[\]：:（）()，,。！？!?；;“”"「」]*?)\s*([（(][^）)]*[）)])?\s*[：:]\s*(\S.*)$"#,
    )
    .unwrap()
});
static INLINE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[（(][^）)]*[）)]").unwrap());
static CJK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Hangul}]").unwrap());
const LABELS: &[&str] = &[
    "cast",
    "characters",
    "time",
    "location",
    "place",
    "scene",
    "setting",
    "date",
    "人物",
    "出场人物",
    "登场人物",
    "出演",
    "时间",
    "地点",
    "场景",
    "日期",
    "出場人物",
    "登場人物",
    "時間",
    "地點",
    "場景",
    "場所",
];

#[derive(Clone, Default)]
pub(super) struct Line {
    pub episode: String,
    pub scene: String,
    pub name: String,
    pub tag: &'static str,
    pub note: String,
    pub text: String,
    pub occurrence: usize,
}

impl Line {
    pub fn said(&self) -> String {
        let mut out = if self.tag.is_empty() { String::new() } else { format!("[{}] ", self.tag) };
        if !self.note.is_empty() {
            out.push_str(&self.note);
            if !self.note.ends_with('）') {
                out.push(' ');
            }
        }
        out.push_str(&self.text);
        out
    }
}

#[derive(Default)]
pub(super) struct Role {
    pub name: String,
    pub seconds: f64,
    pub voice_over: usize,
    pub lines: Vec<Line>,
}

#[derive(Default)]
pub(super) struct Scene {
    pub heading: String,
    pub seconds: f64,
}

#[derive(Default)]
pub(super) struct Analysis {
    pub seconds: f64,
    pub lines: usize,
    pub scenes: Vec<Scene>,
    pub roles: Vec<Role>,
}

pub(super) enum Parsed {
    Dialogue(Line),
    Action,
    Other,
}

pub(super) fn parse(text: &str) -> Parsed {
    let marker = MARKER.captures(text);
    let (tag, rest) = if let Some(marker) = marker {
        let tag = match marker[1].trim().to_ascii_uppercase().as_str() {
            "V.O." | "VO" => "VO",
            "O.S." | "OS" => "OS",
            _ => return Parsed::Other,
        };
        (tag, &text[marker[0].len()..])
    } else {
        ("", text)
    };
    if let Some(parts) = LINE.captures(rest) {
        let name = parts[1].trim();
        let clock = name.ends_with(|c: char| c.is_ascii_digit()) && parts[3].starts_with(|c: char| c.is_ascii_digit());
        if !clock && name.encode_utf16().count() <= 24 && name.split_whitespace().count() <= 3 {
            if tag.is_empty() && LABELS.iter().any(|label| label.eq_ignore_ascii_case(name)) {
                return Parsed::Other;
            }
            return Parsed::Dialogue(Line {
                tag,
                name: name.into(),
                note: parts.get(2).map_or("", |part| part.as_str()).into(),
                text: parts[3].into(),
                ..Default::default()
            });
        }
    }
    if tag.is_empty() { Parsed::Action } else { Parsed::Dialogue(Line { tag, text: rest.trim().to_owned(), ..Default::default() }) }
}

pub(super) fn units(text: &str) -> (usize, usize) {
    let plain = INLINE.replace_all(text, "");
    let mut cjk = 0;
    let mut words = 0;
    let mut word = false;
    for ch in plain.chars() {
        if CJK.is_match(ch.encode_utf8(&mut [0; 4])) {
            cjk += 1;
            word = false;
        } else if ch.is_alphanumeric() {
            if !word {
                words += 1;
            }
            word = true;
        } else {
            word = false;
        }
    }
    (cjk, words)
}

fn speech(text: &str) -> f64 {
    let (cjk, words) = units(text);
    cjk as f64 / 4. + words as f64 / 2.5
}

pub(super) fn analyze<'a>(episodes: impl IntoIterator<Item = &'a Episode>) -> Analysis {
    let mut data = Analysis::default();
    for episode in episodes {
        let mut counts = std::collections::HashMap::<(String, String), usize>::new();
        let mut comment = false;
        let mut action = false;
        let first_scene = data.scenes.len();
        for text in episode.screenplay.lines().map(str::trim) {
            if comment || text.starts_with("<!--") {
                comment = !text.contains("-->");
                action = false;
                continue;
            }
            if text.is_empty() {
                action = false;
                continue;
            }
            if let Some(parts) = HEADING.captures(text) {
                action = false;
                if parts[1].len() > 1 {
                    data.scenes.push(Scene { heading: parts[2].into(), seconds: 0. });
                }
                continue;
            }
            let scene = data.scenes[first_scene..].last_mut();
            let seconds = match parse(text) {
                Parsed::Dialogue(mut line) => {
                    action = false;
                    if line.text.is_empty() {
                        continue;
                    }
                    line.episode.clone_from(&episode.key);
                    if let Some(scene) = &scene {
                        line.scene.clone_from(&scene.heading);
                    }
                    let count = counts.entry((line.name.clone(), line.text.clone())).or_default();
                    line.occurrence = *count;
                    *count += 1;
                    let spoken = speech(&line.text);
                    let i = data.roles.iter().position(|role| role.name == line.name).unwrap_or_else(|| {
                        data.roles.push(Role { name: line.name.clone(), ..Default::default() });
                        data.roles.len() - 1
                    });
                    let role = &mut data.roles[i];
                    role.seconds += spoken;
                    role.voice_over += usize::from(line.tag == "VO");
                    role.lines.push(line);
                    data.lines += 1;
                    spoken
                }
                Parsed::Other => {
                    action = false;
                    continue;
                }
                Parsed::Action if action => continue,
                Parsed::Action => {
                    action = true;
                    2.5
                }
            };
            data.seconds += seconds;
            if let Some(scene) = scene {
                scene.seconds += seconds;
            }
        }
    }
    data.roles.sort_by_key(|role| (role.name.is_empty(), std::cmp::Reverse(role.lines.len())));
    data
}

pub(super) fn parse_duration(input: &str) -> Option<i64> {
    let raw = input.trim();
    if raw.is_empty() {
        return Some(0);
    }
    let (min, sec) = raw.split_once([':', '：']).unwrap_or(("0", raw));
    if ![min, sec].iter().all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())) {
        return None;
    }
    min.parse::<i64>().ok()?.checked_mul(60)?.checked_add(sec.parse::<i64>().ok()?)
}

/// 段落按标题与同名标题的出现次序区分，开头没有标题的内容单列
fn sections(text: &str) -> Vec<((&str, usize), &str)> {
    let mut counts = std::collections::HashMap::<&str, usize>::new();
    let mut sections = Vec::new();
    let mut current = None;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let title = HEADING.captures(line.trim_end()).and_then(|caps| caps.get(2)).map(|m| m.as_str().trim());
        if title.is_some() || current.is_none() && !line.trim().is_empty() {
            if let Some((id, start)) = current.take() {
                sections.push((id, &text[start..offset]));
            }
            let name = title.unwrap_or_default();
            let number = counts.entry(name).or_default();
            *number += 1;
            current = Some(((name, *number), offset));
        }
        offset += line.len();
    }
    if let Some((id, start)) = current {
        sections.push((id, &text[start..]));
    }
    sections
}

/// 编辑器会规整列表与转义方式。没有修改的段落沿用载入时的原文
pub(super) fn restore_sections(original: &str, initial: &str, current: &str) -> String {
    let source = sections(original);
    let before = sections(initial);
    if source.len() != before.len() {
        return current.to_owned();
    }
    let unchanged = before
        .iter()
        .zip(source.iter())
        .map(|((key, text), (_, source))| (*key, (text.trim(), *source)))
        .collect::<std::collections::HashMap<_, _>>();
    sections(current)
        .into_iter()
        .map(|(id, text)| {
            unchanged.get(&id).filter(|(old, _)| *old == text.trim()).map_or(text, |(_, value)| *value).trim_end_matches('\n')
        })
        .collect::<Vec<_>>()
        .join("\n\n")
        .trim_end()
        .to_owned()
}
