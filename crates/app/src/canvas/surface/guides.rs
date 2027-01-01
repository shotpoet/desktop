//! 拖动节点时的对齐：靠近其他节点的边或中线时吸附，并显示辅助线

use super::*;

/// 吸附距离，按屏幕像素计
const PULL: f32 = 5.;
/// 辅助线两端伸出节点的长度
const REACH: f32 = 54.;

fn marks(start: f32, side: f32) -> [f32; 3] {
    [start, start + side / 2., start + side]
}

/// 横向与纵向各自最近的修正量
pub(super) fn pull(
    rect: Rect,
    boxes: &HashMap<String, Rect>,
    moving: &HashMap<String, Rect>,
    view: Rect,
    scale: f32,
) -> (Option<f32>, Option<f32>) {
    let mut best: (Option<f32>, Option<f32>) = (None, None);
    let reach = PULL / scale;
    for (_, other) in boxes.iter().filter(|(id, other)| !moving.contains_key(*id) && other.overlaps(view)) {
        let nearer = |best: &mut Option<f32>, own: [f32; 3], theirs: [f32; 3]| {
            for a in own {
                for b in theirs {
                    let gap = b - a;
                    if gap.abs() <= reach && best.is_none_or(|old| gap.abs() < old.abs()) {
                        *best = Some(gap);
                    }
                }
            }
        };
        nearer(&mut best.0, marks(rect.x, rect.w), marks(other.x, other.w));
        nearer(&mut best.1, marks(rect.y, rect.h), marks(other.y, other.h));
    }
    best
}

impl Canvas {
    pub(super) fn world_view(&self) -> Rect {
        let (x, y) = self.world(0., 0.);
        Rect { x, y, w: self.size.0 / self.scale, h: self.size.1 / self.scale }
    }

    /// 与拖动中的节点对齐的辅助线
    pub(super) fn guides(&self, p: Palette) -> Vec<Div> {
        let Some(Drag::Move { node, offset: Some(_), original, .. }) = &self.drag else { return vec![] };
        let Some(&rect) = self.boxes.get(node) else { return vec![] };
        if !self.tools.snap {
            return vec![];
        }
        let view = self.world_view();
        let mut columns: Vec<(f32, f32, f32)> = vec![];
        let mut rows: Vec<(f32, f32, f32)> = vec![];
        let note = |lines: &mut Vec<(f32, f32, f32)>, at: f32, from: f32, to: f32| {
            if let Some(line) = lines.iter_mut().find(|line| (line.0 - at).abs() < 0.5) {
                line.1 = line.1.min(from);
                line.2 = line.2.max(to);
            } else {
                lines.push((at, from, to));
            }
        };
        for (_, other) in self.boxes.iter().filter(|(id, other)| !original.contains_key(*id) && other.overlaps(view)) {
            for a in marks(rect.x, rect.w) {
                if marks(other.x, other.w).iter().any(|b| (a - b).abs() < 0.5) {
                    note(&mut columns, a, rect.y.min(other.y), (rect.y + rect.h).max(other.y + other.h));
                }
            }
            for a in marks(rect.y, rect.h) {
                if marks(other.y, other.h).iter().any(|b| (a - b).abs() < 0.5) {
                    note(&mut rows, a, rect.x.min(other.x), (rect.x + rect.w).max(other.x + other.w));
                }
            }
        }
        let bar = || div().absolute().bg(p.accent.opacity(0.7));
        let columns = columns.into_iter().map(|(x, from, to)| {
            let ((x, from), (_, to)) = (self.screen(x, from), self.screen(x, to));
            bar().left(px(x.round())).top(px(from - REACH)).w(px(1.)).h(px(to - from + REACH * 2.))
        });
        let rows = rows.into_iter().map(|(y, from, to)| {
            let ((from, y), (to, _)) = (self.screen(from, y), self.screen(to, y));
            bar().left(px(from - REACH)).top(px(y.round())).w(px(to - from + REACH * 2.)).h(px(1.))
        });
        columns.chain(rows).collect()
    }
}
