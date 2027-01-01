//! 分镜组：成员按宫格显示的画框。画幅、格数与序号只保存在本机，成员的位置随画布保存

mod join;

use std::cell::OnceCell;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::*;

/// 格子之间与四周的留白，画布单位
const GAP: f32 = 14.;
/// 顶边相差不到一半的成员算作一行
const ROW: f32 = 200.;
/// 格子的画幅
pub(in crate::canvas) const RATIOS: [&str; 7] = ["16:9", "21:9", "4:3", "1:1", "3:4", "9:16", "9:21"];
/// 可选的列数与行数
pub(in crate::canvas) const SHAPES: [(usize, usize); 7] = [(2, 2), (3, 2), (2, 3), (3, 3), (4, 3), (4, 4), (5, 5)];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(in crate::canvas) struct Grid {
    pub(in crate::canvas) ratio: String,
    pub(in crate::canvas) columns: usize,
    pub(in crate::canvas) rows: usize,
    pub(in crate::canvas) numbers: bool,
    /// 拼接图片长边的千像素数
    pub(in crate::canvas) size: u32,
}

impl Grid {
    pub(in crate::canvas) fn cell(&self) -> XY {
        layout::fit(layout::ratio_value(&self.ratio).unwrap_or(16. / 9.))
    }

    /// 成员超出格数时增加行数
    pub(in crate::canvas) fn rows_for(&self, count: usize) -> usize {
        self.rows.max(count.div_ceil(self.columns))
    }

    /// 从 `origin` 起放下 `count` 个成员的画框
    pub(in crate::canvas) fn area(&self, (x, y): XY, count: usize) -> Rect {
        let (w, h) = self.cell();
        let (columns, rows) = (self.columns as f32, self.rows_for(count) as f32);
        Rect { x, y, w: columns * (w + GAP) + GAP, h: rows * (h + GAP) + GAP }
    }

    pub(in crate::canvas) fn slot(&self, (x, y): XY, index: usize) -> Rect {
        let (w, h) = self.cell();
        let (column, row) = ((index % self.columns) as f32, (index / self.columns) as f32);
        Rect { x: x + GAP + column * (w + GAP), y: y + GAP + row * (h + GAP), w, h }
    }

    /// 离 `point` 最近的格子
    fn nearest(&self, (x, y): XY, point: XY) -> usize {
        let (w, h) = self.cell();
        let column = ((point.0 - x - GAP) / (w + GAP)).floor().clamp(0., self.columns as f32 - 1.);
        let row = ((point.1 - y - GAP) / (h + GAP)).floor().max(0.);
        row as usize * self.columns + column as usize
    }
}

/// 画框的分镜组设置从 `from` 换成 `to`，`None` 为普通画框
#[derive(Clone)]
pub(in crate::canvas) struct Switch {
    frame: String,
    from: Option<Grid>,
    to: Option<Grid>,
}

impl Switch {
    pub(in crate::canvas) fn reversed(&self) -> Self {
        Self { frame: self.frame.clone(), from: self.to.clone(), to: self.from.clone() }
    }
}

#[derive(Default)]
pub(in crate::canvas) struct Grids(OnceCell<HashMap<String, Grid>>);

/// 最接近的画幅
pub(in crate::canvas) fn near_ratio(aspect: f32) -> &'static str {
    let gap = |ratio: &str| (layout::ratio_value(ratio).unwrap_or(1.) / f64::from(aspect)).ln().abs();
    RATIOS.into_iter().min_by(|a, b| gap(a).total_cmp(&gap(b))).unwrap_or(RATIOS[0])
}

fn file() -> PathBuf {
    shotpoet_core::paths::data_dir().join("canvas-grids.json")
}

impl Grids {
    fn all(&self) -> &HashMap<String, Grid> {
        self.0.get_or_init(|| std::fs::read(file()).ok().and_then(|data| serde_json::from_slice(&data).ok()).unwrap_or_default())
    }

    pub(in crate::canvas) fn get(&self, frame: &str) -> Option<&Grid> {
        self.all().get(frame).filter(|grid| grid.columns > 0)
    }

    /// 撤销与重做时切换设置，序号与拼接尺寸保持当前的选择
    pub(in crate::canvas) fn switch(&mut self, switch: &Switch) {
        let mut grid = switch.to.clone();
        if let (Some(grid), Some(now)) = (&mut grid, self.get(&switch.frame)) {
            (grid.numbers, grid.size) = (now.numbers, now.size);
        }
        self.set(&switch.frame, grid);
    }

    fn set(&mut self, frame: &str, grid: Option<Grid>) {
        let mut all = self.all().clone();
        match grid {
            Some(grid) => all.insert(frame.to_owned(), grid),
            None => all.remove(frame),
        };
        let file = file();
        if let Some(parent) = file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(data) = serde_json::to_vec(&all) {
            let _ = std::fs::write(file, data);
        }
        self.0 = OnceCell::from(all);
    }
}

impl Canvas {
    /// 正在按宫格显示的画框
    pub(in crate::canvas) fn grid(&self, frame: &str) -> Option<&Grid> {
        if self.auto {
            return None;
        }
        self.manage.grids.get(frame)
    }

    /// 节点所在的分镜组与它的序号，从 0 开始
    pub(in crate::canvas) fn grid_slot(&self, node: &Value) -> Option<(&Grid, usize)> {
        let id = key(node);
        self.manage.slots.get(id).and_then(|(frame, index)| Some((self.grid(frame)?, *index)))
    }

    /// 分镜组的成员，按从左到右、从上到下的顺序
    pub(in crate::canvas) fn grid_members(&self, frame: &str) -> Vec<String> {
        let membership = self.pending_membership();
        let grid = self.grid(frame).is_some();
        let mut members: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| member_frame(node, &membership) == Some(frame))
            .filter_map(|node| {
                let rect = *self.boxes.get(key(node))?;
                // 格子的高度随画幅变化，只按顶边判断是否同一行
                Some((key(node).to_owned(), if grid { Rect { h: ROW, ..rect } } else { rect }))
            })
            .collect();
        layout::reading(&mut members, |(_, rect)| *rect);
        members.into_iter().map(|(id, _)| id).collect()
    }

    /// 重新排版后把分镜组的成员放进格子
    pub(in crate::canvas) fn lay_grids(&mut self) {
        self.manage.slots.clear();
        for index in 0..self.frames.len() {
            let id = key(&self.frames[index]).to_owned();
            let (Some(grid), Some(area)) = (self.grid(&id).cloned(), self.frame_boxes.get(&id).copied()) else { continue };
            if self.frames[index]["collapsed"] == true {
                continue;
            }
            let members = self.grid_members(&id);
            let origin = (area.x, area.y);
            self.frame_boxes.insert(id.clone(), grid.area(origin, members.len()));
            for (slot, node) in members.into_iter().enumerate() {
                self.boxes.insert(node.clone(), grid.slot(origin, slot));
                self.manage.slots.insert(node, (id.clone(), slot));
            }
        }
    }

    /// 成员都是图片或视频时可以转为分镜组
    pub(in crate::canvas) fn can_grid(&self, frame: &str) -> bool {
        let membership = self.pending_membership();
        let mut members = self.nodes.iter().filter(|node| member_frame(node, &membership) == Some(frame)).peekable();
        !self.auto && self.frame_open(frame) && members.peek().is_some() && members.all(|node| matches!(media(node), "image" | "video"))
    }

    /// 普通画框转为分镜组，画幅取成员中最多的一种
    pub(in crate::canvas) fn make_grid(&mut self, frame: &str, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() || !self.can_grid(frame) {
            return;
        }
        let members = self.grid_members(frame);
        let shapes: Vec<_> = members.iter().filter_map(|id| self.boxes.get(id)).map(|r| near_ratio(r.w / r.h)).collect();
        let votes = |ratio: &str| shapes.iter().filter(|shape| **shape == ratio).count();
        let ratio = RATIOS.into_iter().rev().max_by_key(|ratio| votes(ratio)).unwrap_or(RATIOS[0]);
        let (columns, rows) = SHAPES.into_iter().find(|(w, h)| w * h >= members.len() && *w > 2).unwrap_or((5, 5));
        let grid = Grid { ratio: ratio.to_owned(), columns, rows, numbers: true, size: 2 };
        self.set_grid(frame, grid, cx);
    }

    /// 更新分镜组的设置并重新排列成员
    pub(in crate::canvas) fn set_grid(&mut self, frame: &str, grid: Grid, cx: &mut Context<Self>) {
        let from = self.grid(frame).cloned();
        let moved = from.as_ref().is_none_or(|old| (&old.ratio, old.columns, old.rows) != (&grid.ratio, grid.columns, grid.rows));
        self.manage.grids.set(frame, Some(grid.clone()));
        if moved {
            let switch = Switch { frame: frame.to_owned(), from, to: Some(grid) };
            self.settle_frame(edit::Arrange::Cells(frame.to_owned()), switch, cx);
        }
        cx.notify();
    }

    /// 分镜组转回普通画框，保持原来的列数
    pub(in crate::canvas) fn drop_grid(&mut self, frame: &str, cx: &mut Context<Self>) {
        let Some(grid) = self.grid(frame).cloned() else { return };
        let columns = grid.columns;
        self.manage.grids.set(frame, None);
        self.manage.slots.clear();
        let switch = Switch { frame: frame.to_owned(), from: Some(grid), to: None };
        self.settle_frame(edit::Arrange::Grid(frame.to_owned(), columns), switch, cx);
        cx.notify();
    }

    /// 排列后不显示保留与取消，位置没有变化时只重新排版
    fn settle_frame(&mut self, how: edit::Arrange, switch: Switch, cx: &mut Context<Self>) {
        let before = (self.boxes.clone(), self.frame_boxes.clone());
        if !self.read_only {
            self.arrange_with(how, Some(switch), cx);
        }
        self.relayout();
        self.note_tidied(before);
        self.tidied_quietly();
    }

    /// 新建的画框直接按分镜组显示
    pub(in crate::canvas) fn start_grid(&mut self, frame: &str, ratio: &str, columns: usize, count: usize) {
        let ratio = if RATIOS.contains(&ratio) { ratio } else { RATIOS[0] };
        let columns = columns.max(1);
        let grid = Grid { ratio: ratio.to_owned(), columns, rows: count.div_ceil(columns), numbers: true, size: 2 };
        self.manage.grids.set(frame, Some(grid));
    }

    /// 落在分镜组里的节点插入所在的格子，其余成员依次后移
    pub(in crate::canvas) fn drop_in_grids(&self, nodes: &mut Vec<Value>, frames: &mut [Value]) {
        for frame in &self.frames {
            let id = key(frame);
            let (Some(grid), Some(area)) = (self.grid(id), self.frame_boxes.get(id)) else { continue };
            let origin = (area.x, area.y);
            let target = |patch: &Value| patch["frame"].as_str().or_else(|| patch["expectFrame"].as_str()) == Some(id);
            let mut landed: Vec<_> = nodes
                .iter()
                .filter(|patch| target(patch))
                .filter_map(|patch| Some((key(patch).to_owned(), *self.boxes.get(key(patch))?)))
                .collect();
            if landed.is_empty() {
                continue;
            }
            layout::reading(&mut landed, |(_, rect)| *rect);
            let first = landed[0].1;
            let mut order = self.grid_members(id);
            order.retain(|member| !landed.iter().any(|(key, _)| key == member));
            let at = grid.nearest(origin, (first.x + first.w / 2., first.y + first.h / 2.)).min(order.len());
            order.splice(at..at, landed.into_iter().map(|(key, _)| key));
            for (index, member) in order.iter().enumerate() {
                let slot = grid.slot(origin, index);
                if let Some(patch) = nodes.iter_mut().find(|patch| key(patch) == member) {
                    patch["x"] = json!(slot.x);
                    patch["y"] = json!(slot.y);
                    continue;
                }
                let Some(node) = self.node(member) else { continue };
                let prior = self.pending_move(member).unwrap_or(node);
                let point = frames::point_of(prior);
                if num(&point["x"]) != slot.x || num(&point["y"]) != slot.y {
                    nodes.push(json!({"key":member,"x":slot.x,"y":slot.y,"expectFrame":id,
                        "expectPosition":{"x":point["x"],"y":point["y"]}}));
                }
            }
            let next = grid.area(origin, order.len());
            if let Some(patch) = frames.iter_mut().find(|patch| key(patch) == id) {
                *patch = frames::geometry(&self.current_frame(frame), Some(next));
            }
        }
    }

    /// 在分镜组的空格里新建图片草稿
    pub(in crate::canvas) fn fill_cell(&mut self, frame: &str, index: usize, cx: &mut Context<Self>) {
        if !self.owner() || !self.realtime() || self.closing || !self.frame_open(frame) {
            return;
        }
        // 成员先放进格子，新节点按坐标排在最后
        self.arrange(edit::Arrange::Cells(frame.to_owned()), cx);
        self.tidied_quietly();
        let (Some(grid), Some(area)) = (self.grid(frame), self.frame_boxes.get(frame)) else { return };
        let slot = grid.slot((area.x, area.y), index);
        let mut draft = self.default_draft("image", cx);
        draft["ratio"] = json!(grid.ratio);
        let order = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        let mut node = json!({"key":new_key(),"kind":"draft","draft":draft,"inputs":[],"order":order.saturating_add(1),
            "frame":frame,"x":slot.x,"y":slot.y});
        self.normalize_draft(&mut node, cx);
        self.flush_inspector(cx);
        self.send_pieces(vec![node], vec![], cx);
    }
}
