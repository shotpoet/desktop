//! 剧本批注按原文与文档位置定位，台词按说话人和同句出现次序定位

use std::ops::Range;

use shotpoet_core::agent::ProjectNote;

use super::doc::{Doc, Kind, Pos};
use super::screenplay::{Line, Parsed, parse};

pub(super) enum Jump {
    Note(String),
    Line(Line),
    Scene(String),
}

#[derive(PartialEq)]
pub(super) struct Mark {
    pub range: Range<Pos>,
    pub note: bool,
}

/// 普通段落的起始位置计入节点边界，文字按 UTF-16 单元计
pub(super) fn position(doc: &Doc, at: Pos) -> i64 {
    let previous = doc.blocks[..at.block].iter().map(|block| block.string().encode_utf16().count() + 2).sum::<usize>();
    (previous + 1 + doc.blocks[at.block].slice(0, at.off).encode_utf16().count()) as i64
}

struct Index {
    text: String,
    points: Vec<(usize, Pos, i64)>,
}

impl Index {
    fn new(doc: &Doc) -> Self {
        let mut text = String::new();
        let mut points = Vec::new();
        let mut offset = 1;
        for (block, part) in doc.blocks.iter().enumerate() {
            if block > 0 && !text.ends_with(' ') {
                let prev = Pos { block: block - 1, off: doc.blocks[block - 1].len() };
                points.push((text.len(), prev, offset - 2));
                text.push(' ');
            }
            for (off, ch) in part.text.iter().enumerate() {
                let normalized = if ch.c.is_whitespace() { ' ' } else { ch.c };
                if normalized != ' ' || !text.ends_with(' ') {
                    points.push((text.len(), Pos { block, off }, offset));
                    text.push(normalized);
                }
                offset += ch.c.len_utf16() as i64;
            }
            offset += 2;
        }
        if let Some(last) = doc.blocks.last() {
            points.push((text.len(), Pos { block: doc.blocks.len() - 1, off: last.len() }, offset - 2));
        }
        Self { text, points }
    }

    fn find(&self, note: &ProjectNote) -> Option<Range<Pos>> {
        let needle = note.quote.split_whitespace().collect::<Vec<_>>().join(" ");
        if needle.is_empty() {
            return None;
        }
        let point = |pos| self.points.get(self.points.binary_search_by_key(&pos, |item| item.0).ok()?);
        self.text
            .match_indices(needle.chars().next()?)
            .filter(|(byte, _)| self.text[*byte..].starts_with(&needle))
            .filter_map(|(byte, _)| {
                let (_, from, pos) = *point(byte)?;
                let (_, to, _) = *point(byte + needle.len())?;
                Some((pos.abs_diff(note.position.unwrap_or(0)), from..to))
            })
            .min_by_key(|(distance, _)| *distance)
            .map(|(_, range)| range)
    }
}

pub(super) fn locate(doc: &Doc, notes: &[&ProjectNote], highlight: Option<&str>, jump: Option<&Jump>) -> (Vec<Mark>, Option<Pos>) {
    let mut marks = vec![];
    let mut target = None;
    if !notes.is_empty() {
        let index = Index::new(doc);
        for note in notes {
            if let Some(range) = index.find(note) {
                if matches!(jump, Some(Jump::Note(key)) if *key == note.key) {
                    target = Some(range.start);
                }
                marks.push(Mark { range, note: true });
            }
        }
    }
    let wanted = match jump {
        Some(Jump::Line(line)) => Some(line),
        _ => None,
    };
    let scene = match jump {
        Some(Jump::Scene(heading)) => Some(heading.as_str()),
        _ => wanted.map(|line| line.scene.as_str()),
    };
    if highlight.is_some() || scene.is_some() {
        let mut occurrence = 0;
        for (block, part) in doc.blocks.iter().enumerate() {
            let plain = part.string();
            if matches!(part.kind, Kind::Heading(_)) {
                if scene == Some(plain.trim()) && target.is_none() {
                    target = Some(Pos { block, off: 0 });
                }
                continue;
            }
            let mut off = 0;
            for row in plain.split('\n') {
                let next = off + row.chars().count();
                if let Parsed::Dialogue(line) = parse(row.trim()) {
                    let start = Pos { block, off };
                    let mut chosen = false;
                    if let Some(wanted) = wanted
                        && wanted.name == line.name
                        && wanted.text == line.text
                    {
                        if occurrence == wanted.occurrence {
                            target = Some(start);
                            chosen = true;
                        }
                        occurrence += 1;
                    }
                    if chosen || highlight == Some(line.name.as_str()) {
                        marks.push(Mark { range: start..Pos { block, off: next }, note: false });
                    }
                }
                off = next + 1;
            }
        }
    }
    (marks, target)
}
