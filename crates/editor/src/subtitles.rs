//! 字幕：字幕轨是带 `subtitles` 标记的文字轨，字幕片段带 `subtitle` 标记；
//! 可以由段落提示词里的台词、SRT 文件或语音识别生成，也可以导出为 SRT

use crate::layout::Layout;
use crate::model::{Item, Timeline, Track, TrackKind};
use crate::ops::{new_key, round3};
use crate::text::{subtitle_style, subtitle_transform};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cue {
    pub start: f64,
    pub end: f64,
    pub text: String,
    /// 文字由 AI 生成
    pub ai_generated: bool,
}

/// 台词最短的显示时间（秒）
const MIN_LINE: f64 = 0.8;

fn is_opening(c: char) -> bool {
    matches!(c, '“' | '「' | '『' | '"')
}

fn is_closing(c: char) -> bool {
    matches!(c, '”' | '」' | '』' | '"')
}

/// 提示词里引号中的台词：中文与日文引号、英文双引号；引号内 1 到 200 个字符
pub fn dialogue_lines(prompt: &str) -> Vec<String> {
    let chars: Vec<char> = prompt.chars().collect();
    let mut lines = Vec::new();
    let mut index = 0;

    while index < chars.len() {
        if is_opening(chars[index]) {
            let run = chars[index + 1..].iter().take_while(|c| !is_closing(**c)).count();

            if (1..=200).contains(&run) && index + 1 + run < chars.len() {
                let text: String = chars[index + 1..index + 1 + run].iter().collect();
                let text = text.trim();

                if !text.is_empty() {
                    lines.push(text.to_owned());
                }

                index += run + 2;

                continue;
            }
        }

        index += 1;
    }

    lines
}

/// 按台词长度把一个片段的时长分给各句，每句至少 0.8 秒；放不下时均分
pub fn distribute(lines: &[String], start: f64, length: f64) -> Vec<Cue> {
    if lines.is_empty() || length <= 0.0 {
        return Vec::new();
    }

    let weights: Vec<f64> = lines.iter().map(|line| line.chars().count().max(1) as f64).collect();
    let total: f64 = weights.iter().sum();
    let even = lines.len() as f64 * MIN_LINE > length;
    let mut cursor = start;

    lines
        .iter()
        .zip(&weights)
        .map(|(text, weight)| {
            let duration = if even { length / lines.len() as f64 } else { weight / total * length };
            let cue = Cue { start: cursor, end: (start + length).min(cursor + duration), text: text.clone(), ..Default::default() };

            cursor += duration;

            cue
        })
        .collect()
}

/// 字幕片段
pub fn cue_item(cue: &Cue) -> Item {
    Item {
        key: new_key(),
        text: Some(cue.text.clone()),
        subtitle: Some(true),
        ai_generated: cue.ai_generated.then_some(true),
        start: Some(round3(cue.start)),
        duration: Some(round3((cue.end - cue.start).max(0.3))),
        style: Some(subtitle_style()),
        transform: Some(subtitle_transform()),
        ..Default::default()
    }
}

/// 用这些字幕替换字幕轨的内容：已有字幕轨时换掉它的片段，没有时在最上面新建一条
pub fn with_subtitles(timeline: &Timeline, cues: &[Cue]) -> Timeline {
    let items: Vec<Item> = cues.iter().map(cue_item).collect();
    let mut next = timeline.clone();

    if let Some(track) = next.tracks.iter_mut().find(|track| track.subtitles == Some(true)) {
        track.items = items;
    } else {
        next.tracks.insert(
            0,
            Track {
                key: new_key(),
                kind: TrackKind::Text,
                main: None,
                muted: None,
                hidden: None,
                locked: None,
                subtitles: Some(true),
                intro: None,
                outro: None,
                items,
            },
        );
    }

    next
}

/// 时间线里的全部字幕，按开始时间排列
pub fn timeline_cues(timeline: &Timeline, layout: &Layout) -> Vec<Cue> {
    let mut cues: Vec<Cue> = timeline
        .tracks
        .iter()
        .filter(|track| track.subtitles == Some(true))
        .flat_map(|track| &track.items)
        .filter_map(|item| {
            let place = layout.placements.get(&item.key)?;
            let text = item.text.as_deref().filter(|text| !text.is_empty())?;

            Some(Cue {
                start: place.start,
                end: place.start + place.length,
                text: text.to_owned(),
                ai_generated: item.ai_generated == Some(true),
            })
        })
        .collect();

    cues.sort_by(|a, b| a.start.total_cmp(&b.start));

    cues
}

/// SRT 的时间：时:分:秒,毫秒
fn stamp(seconds: f64) -> String {
    let total = (seconds * 1000.0).round().max(0.0) as u64;

    format!("{:02}:{:02}:{:02},{:03}", total / 3_600_000, total / 60_000 % 60, total / 1000 % 60, total % 1000)
}

pub fn format_srt(cues: &[Cue]) -> String {
    cues.iter()
        .enumerate()
        .map(|(index, cue)| format!("{}\n{} --> {}\n{}\n", index + 1, stamp(cue.start), stamp(cue.end), cue.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// 从 `chars` 开头读 `min` 到 `max` 个数字，返回数值与读到的个数
fn digits(chars: &[char], max: usize) -> (u64, usize) {
    let count = chars.iter().take(max).take_while(|c| c.is_ascii_digit()).count();
    let value = chars[..count].iter().fold(0_u64, |value, c| value * 10 + u64::from(c.to_digit(10).unwrap_or(0)));

    (value, count)
}

/// 在 `chars` 的某个位置匹配 `分:秒,毫秒`，返回秒数与消耗的字符数
fn clock(chars: &[char]) -> Option<(f64, usize)> {
    let (minutes, a) = digits(chars, 2);

    if a == 0 || chars.get(a) != Some(&':') {
        return None;
    }

    let (seconds, b) = digits(&chars[a + 1..], 2);

    if b == 0 {
        return None;
    }

    let rest = &chars[a + 1 + b..];

    if !matches!(rest.first(), Some(',' | '.')) {
        return None;
    }

    let (_, c) = digits(&rest[1..], 3);

    if c == 0 {
        return None;
    }

    let millis: String = rest[1..1 + c].iter().collect();
    let millis: f64 = format!("{millis:0<3}").parse().ok()?;

    Some(((minutes * 60 + seconds) as f64 + millis / 1000.0, a + 1 + b + 1 + c))
}

/// 在一段文字里找第一个时间：`[时:]分:秒,毫秒`，也接受 WebVTT 的 `.` 写法
fn parse_time(value: &str) -> Option<f64> {
    let chars: Vec<char> = value.chars().collect();

    (0..chars.len()).find_map(|start| {
        let rest = &chars[start..];
        let (hours, count) = digits(rest, usize::MAX);

        if count > 0
            && rest.get(count) == Some(&':')
            && let Some((seconds, _)) = clock(&rest[count + 1..])
        {
            return Some(hours as f64 * 3600.0 + seconds);
        }

        clock(rest).map(|(seconds, _)| seconds)
    })
}

/// 去掉 `<...>` 标签
fn strip_tags(text: &str) -> String {
    let mut result = String::new();
    let mut rest = text;

    while let Some(open) = rest.find('<') {
        match rest[open + 1..].find('>') {
            Some(close) if close > 0 => {
                result.push_str(&rest[..open]);
                rest = &rest[open + 1 + close + 1..];
            }
            _ => {
                result.push_str(&rest[..=open]);
                rest = &rest[open + 1..];
            }
        }
    }

    result.push_str(rest);

    result
}

/// 解析 SRT（也接受 WebVTT 的时间写法），跳过无法解析的块
pub fn parse_srt(content: &str) -> Vec<Cue> {
    let content = content.replace('\r', "");
    let mut blocks: Vec<Vec<&str>> = vec![Vec::new()];

    for line in content.split('\n') {
        if line.is_empty() {
            if !blocks.last().is_some_and(Vec::is_empty) {
                blocks.push(Vec::new());
            }
        } else {
            blocks.last_mut().expect("至少一块").push(line);
        }
    }

    blocks
        .into_iter()
        .filter_map(|block| {
            let lines: Vec<&str> = block.into_iter().filter(|line| !line.trim().is_empty()).collect();
            let index = lines.iter().position(|line| line.contains("-->"))?;
            let mut parts = lines[index].split("-->");
            let start = parse_time(parts.next()?)?;
            let end = parse_time(parts.next()?)?;
            let text = strip_tags(&lines[index + 1..].join("\n")).trim().to_owned();

            (end > start && !text.is_empty()).then_some(Cue { start, end, text, ..Default::default() })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::layout_timeline;
    use crate::ops::empty_timeline;

    #[test]
    fn dialogue_and_distribution() {
        let lines = dialogue_lines("他说：“你好”，她答「好的」。\"hi\" 以及 “” 与 「 」");

        assert_eq!(lines, ["你好", "好的", "hi"]);

        // 按字数分配：2 个字与 6 个字共 8 秒
        let lines = vec!["你好".to_owned(), "再见了朋友们".to_owned()];
        let cues = distribute(&lines, 1.0, 8.0);

        assert_eq!((cues[0].start, cues[0].end, cues[1].end), (1.0, 3.0, 9.0));
        // 放不下每句 0.8 秒时均分
        let cues = distribute(&lines, 0.0, 1.0);

        assert_eq!((cues[0].end, cues[1].end), (0.5, 1.0));
        assert!(distribute(&lines, 0.0, 0.0).is_empty());
    }

    #[test]
    fn srt_roundtrip() {
        let cues = vec![
            Cue { start: 1.5, end: 3.25, text: "第一行\n第二行".into(), ..Default::default() },
            Cue { start: 3661.0, end: 3662.5, text: "晚".into(), ..Default::default() },
        ];
        let srt = format_srt(&cues);

        assert!(srt.starts_with("1\n00:00:01,500 --> 00:00:03,250\n第一行\n第二行\n\n2\n01:01:01,000"));
        assert_eq!(parse_srt(&srt), cues);

        let vtt = "WEBVTT\n\n00:01.500 --> 00:03.000\n<i>你好</i>\n\n\n无时间\n文字\n\n1\n00:00:05,5 --> 00:00:05,2\n倒序\n";

        assert_eq!(parse_srt(vtt), [Cue { start: 1.5, end: 3.0, text: "你好".into(), ..Default::default() }]);
        assert_eq!(
            parse_srt("1\r\n0:00:01,000 --> 0:00:02,000\r\nA\r\n"),
            [Cue { start: 1.0, end: 2.0, text: "A".into(), ..Default::default() }]
        );
    }

    #[test]
    fn subtitle_track() {
        let cues = vec![
            Cue { start: 2.0, end: 3.0, text: "后".into(), ..Default::default() },
            Cue { start: 0.0, end: 0.1, text: "前".into(), ..Default::default() },
        ];
        let timeline = with_subtitles(&empty_timeline(), &cues);

        assert_eq!((timeline.tracks.len(), timeline.tracks[0].subtitles, timeline.tracks[0].kind), (2, Some(true), TrackKind::Text));
        assert_eq!(timeline.tracks[0].items[1].duration, Some(0.3));

        // 再次替换沿用已有字幕轨
        let again = with_subtitles(&timeline, &cues[..1]);

        assert_eq!((again.tracks.len(), again.tracks[0].items.len(), again.tracks[0].key.clone()), (2, 1, timeline.tracks[0].key.clone()));

        let layout = layout_timeline(&timeline, |_| None);
        let listed = timeline_cues(&timeline, &layout);

        assert_eq!((listed[0].text.as_str(), listed[0].end, listed[1].start), ("前", 0.3, 2.0));
    }
}
