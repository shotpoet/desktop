//! 按块比较已确认的版本与当前文档，连续增删合并为一处改动

use super::super::doc::{Doc, Kind, ListKind};
use std::collections::{BTreeMap, HashSet};

#[derive(Default)]
pub(in crate::stages::script) struct Changes {
    pub added: HashSet<usize>,
    pub removed: BTreeMap<usize, Vec<String>>,
    pub stops: Vec<usize>,
}

struct Unit {
    block: usize,
    key: String,
    text: String,
}

fn units(doc: &Doc) -> Vec<Unit> {
    let mut out = Vec::new();
    let mut index = 0;
    while let Some(block) = doc.blocks.get(index) {
        let start = index;
        index += 1;
        let mut text = block.string();
        let kind = if let Kind::Cell(cell) = block.kind {
            while let Some(next) = doc.blocks.get(index)
                && matches!(next.kind, Kind::Cell(other) if other.table == cell.table)
            {
                text.push_str(&next.string());
                index += 1;
            }
            "table".to_owned()
        } else if let Some(item) = block.item {
            let node = |kind| match kind {
                ListKind::Bullet => "bullet",
                ListKind::Ordered => "ordered",
                ListKind::Task(_) => "task",
            };
            let kind = node(item.kind);
            while let Some(next) = doc.blocks.get(index)
                && next.item.is_some_and(|v| v.depth > item.depth || node(v.kind) == kind)
            {
                text.push_str(&next.string());
                index += 1;
            }
            kind.into()
        } else if block.quote {
            while let Some(next) = doc.blocks.get(index).filter(|v| v.quote) {
                text.push_str(&next.string());
                index += 1;
            }
            "quote".to_owned()
        } else {
            match block.kind {
                Kind::Heading(level) => format!("h{level}"),
                Kind::Rule => "rule".to_owned(),
                Kind::Code(_) => "code".to_owned(),
                _ if block.is_empty() && doc.blocks.len() == 1 => continue,
                _ => "p".to_owned(),
            }
        };
        let key = format!("{kind}:{}", text.split_whitespace().collect::<Vec<_>>().join(" "));
        out.push(Unit { block: start, key, text });
    }
    out
}

// 最长公共子序列只保留一行长度与路径经过中间行时的列号。等长时优先删除旧块
fn crossing(now: &[Unit], old: &[Unit], mid: usize) -> usize {
    let mut lengths = vec![0usize; old.len() + 1];
    let mut cuts = (0..=old.len()).collect::<Vec<_>>();
    for i in (0..now.len()).rev() {
        let mut diagonal = (0usize, old.len());
        for j in (0..old.len()).rev() {
            let below = (lengths[j], cuts[j]);
            if now[i].key == old[j].key {
                lengths[j] = diagonal.0 + 1;
                if i < mid {
                    cuts[j] = diagonal.1;
                }
            } else if lengths[j + 1] >= lengths[j] {
                lengths[j] = lengths[j + 1];
                if i < mid {
                    cuts[j] = cuts[j + 1];
                }
            }
            diagonal = below;
        }
    }
    cuts[0]
}

fn matches(now: &[Unit], old: &[Unit], offset: (usize, usize), pairs: &mut Vec<(usize, usize)>) {
    let prefix = now.iter().zip(old).take_while(|(a, b)| a.key == b.key).count();
    pairs.extend((0..prefix).map(|i| (offset.0 + i, offset.1 + i)));
    let (now, old) = (&now[prefix..], &old[prefix..]);
    let (i, j) = (offset.0 + prefix, offset.1 + prefix);
    if now.is_empty() || old.is_empty() {
        return;
    }
    if now.len() == 1 {
        if let Some(at) = old.iter().position(|b| b.key == now[0].key) {
            pairs.push((i, j + at));
        }
        return;
    }
    let mid = now.len() / 2;
    let split = crossing(now, old, mid);
    matches(&now[..mid], &old[..split], (i, j), pairs);
    matches(&now[mid..], &old[split..], (i + mid, j + split), pairs);
}

pub(super) fn compare(doc: &Doc, baseline: &str) -> Changes {
    let now = units(doc);
    let old = units(&Doc::from_markdown(baseline));
    let mut pairs = vec![];
    matches(&now, &old, (0, 0), &mut pairs);
    let mut changes = Changes::default();
    let (mut i, mut j) = (0, 0);
    for (u, v) in pairs.into_iter().chain([(now.len(), old.len())]) {
        if i < u || j < v {
            let pos = now.get(i).map_or(doc.blocks.len(), |b| b.block);
            changes.stops.push(pos);
            if j < v {
                changes.removed.insert(pos, old[j..v].iter().map(|item| item.text.clone()).collect());
            }
            changes.added.extend(now[i..u].iter().map(|item| item.block));
        }
        (i, j) = (u + 1, v + 1);
    }
    changes
}
