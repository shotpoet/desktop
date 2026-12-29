//! 当前剪辑台生成的粗剪与原方案的主轨对照

use super::*;
use shotpoet_editor::item_length;

pub(crate) struct Compare;
impl EventEmitter<Compare> for AppStore {}

pub(crate) struct Clip {
    pub item: Item,
    pub number: usize,
    pub seconds: f64,
    pub whole: f64,
    pub moved: bool,
}

pub(crate) struct Comparison {
    pub origin: String,
    pub key: String,
    pub before: f64,
    pub after: f64,
    pub kept: Vec<Clip>,
    pub removed: Vec<Clip>,
}

impl Comparison {
    pub(super) fn new(board: &Board, original: &Edit, result: &Edit, origins: &[String]) -> Option<Self> {
        let before = &original.timeline.main_track()?.items;
        let after = &result.timeline.main_track()?.items;
        if origins.is_empty() || origins.len() != after.len() || original.key == result.key || result.key.is_empty() {
            return None;
        }

        let seconds = |item: &Item| item_length(item, board.source_of(item).as_ref());
        let mut used = vec![false; before.len()];
        let mut kept = Vec::with_capacity(after.len());
        for (item, origin) in after.iter().zip(origins) {
            let from = before.iter().position(|item| item.key == *origin)?;
            used[from] = true;
            kept.push(Clip { item: item.clone(), number: from + 1, seconds: seconds(item), whole: seconds(&before[from]), moved: true });
        }
        mark_order(&mut kept);
        let removed = before
            .iter()
            .enumerate()
            .filter(|(i, _)| !used[*i])
            .map(|(i, item)| {
                let seconds = seconds(item);
                Clip { item: item.clone(), number: i + 1, seconds, whole: seconds, moved: false }
            })
            .collect();

        Some(Self {
            origin: original.key.clone(),
            key: result.key.clone(),
            before: canvas::cut_seconds(board, &original.timeline).unwrap_or_default(),
            after: canvas::cut_seconds(board, &result.timeline).unwrap_or_default(),
            kept,
            removed,
        })
    }
}

// 同一原片段可以采用多段，最长不递减子序列中的各段保持原顺序
fn mark_order(clips: &mut [Clip]) {
    let mut best = vec![1; clips.len()];
    let mut previous = vec![None; clips.len()];
    let mut last = 0;
    for index in 0..clips.len() {
        for prior in 0..index {
            if clips[prior].number <= clips[index].number && best[prior] + 1 > best[index] {
                best[index] = best[prior] + 1;
                previous[index] = Some(prior);
            }
        }
        if best[index] > best[last] {
            last = index;
        }
    }
    loop {
        clips[last].moved = false;
        let Some(prior) = previous[last] else { break };
        last = prior;
    }
}

impl AppStore {
    pub(crate) fn rough_comparison(&self) -> Option<&Comparison> {
        if self.canvas_board.is_none()
            || !self.editing.cuts_ready
            || self.local_cuts()
            || !self.client.has_session()
            || self.client.workspace_gone()
            || self.client.is_canvas_guest()
        {
            return None;
        }
        let active = &self.current_edit_ref()?.key;
        let edits = &self.board.as_ref()?.edits;
        let present = |key: &String| {
            !self.editing.cuts.deleting.contains(key)
                && !matches!(self.editing.cuts.blocked.get(key), Some(SaveIssue::Missing))
                && edits.iter().any(|edit| &edit.key == key)
        };
        self.editing
            .comparisons
            .iter()
            .rev()
            .find(|pair| (active == &pair.origin || active == &pair.key) && present(&pair.key) && present(&pair.origin))
    }
}
