//! 自由排版中的画框。拖动只改屏幕上的矩形，松手后一起保存画框和受影响的节点

mod history;
mod view;

use super::*;
pub(in crate::canvas) use history::{DragGuard, Guard};
pub(in crate::canvas) use view::frame_color;

pub(in crate::canvas) fn bounds(f: &Value) -> Rect {
    Rect { x: num(&f["x"]), y: num(&f["y"]), w: num(&f["w"]), h: num(&f["h"]) }
}

pub(in crate::canvas) fn geometry(frame: &Value, next: Option<Rect>) -> Value {
    let mut patch = json!({
        "key": key(frame),
        "expect": {
            "x": frame["x"], "y": frame["y"], "w": frame["w"], "h": frame["h"],
            "locked": frame["locked"] == true, "collapsed": frame["collapsed"] == true
        }
    });
    if let Some(rect) = next {
        for (field, value) in [("x", rect.x), ("y", rect.y), ("w", rect.w), ("h", rect.h)] {
            // 未改动的坐标保留服务端精度
            patch[field] = if num(&frame[field]) == value { frame[field].clone() } else { json!(value) };
        }
    }
    patch
}

/// 宫格排列时成员的水平间距、行间距，以及画框四周与顶部的留白。行间距与顶部包含节点的标题
const COLUMN: f32 = 32.;
pub(in crate::canvas) const ROW: f32 = 96.;
const SIDE: f32 = 32.;

/// 缩放时拖动的角
#[derive(Clone, Copy)]
pub(super) struct Corner {
    left: bool,
    top: bool,
}

fn same_geometry(frame: &Value, expected: &Value) -> bool {
    ["x", "y", "w", "h"].iter().all(|&field| frame[field].as_f64() == expected[field].as_f64())
        && ["locked", "collapsed"].iter().all(|&field| (frame[field] == true) == (expected[field] == true))
}

// 缩放画框只改变归属，节点的位置保存在 `expectPosition` 中
pub(in crate::canvas) fn point_of(node: &Value) -> &Value {
    if !layout::positioned(node) && node["expectPosition"].is_object() { &node["expectPosition"] } else { node }
}

fn placed(node: &Value) -> Value {
    let node = point_of(node);
    json!({"x":node["x"],"y":node["y"]})
}

// 连续拖动时，后一次操作以写入队列里的最后落点和画框归属为准
pub(in crate::canvas) fn frame_of(placement: &Value) -> &str {
    placement["frame"].as_str().or_else(|| placement["expectFrame"].as_str()).unwrap_or_default()
}

fn belongs(area: Rect, r: Rect) -> bool {
    let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    x > area.x && x < area.x + area.w && y > area.y && y < area.y + area.h
}

/// 宫格中每个成员相对画框左上角的位置，以及画框的尺寸。列宽与行高取其中最大的一项
pub(in crate::canvas) fn grid_places(sizes: &[Rect], columns: usize) -> (Vec<XY>, XY) {
    let columns = columns.max(1);
    let mut widths = vec![0_f32; columns.min(sizes.len())];
    let mut heights = vec![0_f32; sizes.len().div_ceil(columns)];
    for (index, size) in sizes.iter().enumerate() {
        let (column, row) = (index % columns, index / columns);
        widths[column] = widths[column].max(size.w);
        heights[row] = heights[row].max(size.h);
    }
    let along = |sides: &[f32], gap: f32, start: f32| {
        let mut at = start;
        let mut starts = Vec::with_capacity(sides.len());
        for side in sides {
            starts.push(at);
            at += side + gap;
        }
        (starts, at - gap + SIDE)
    };
    let (xs, w) = along(&widths, COLUMN, SIDE);
    let (ys, h) = along(&heights, ROW, ROW);
    let places = (0..sizes.len()).map(|index| (xs[index % columns], ys[index / columns])).collect();
    (places, (w, h))
}

struct Origin {
    point: Option<XY>,
    position: Value,
}

pub(in crate::canvas) struct FrameDrag {
    start: XY,
    frame: Value,
    initial: Rect,
    preview: Rect,
    resize: Option<Corner>,
    moved: bool,
    members: HashMap<String, Origin>,
}

impl FrameDrag {
    fn new(canvas: &Canvas, frame: &Value, start: XY, resize: Option<Corner>) -> Self {
        let initial = canvas.frame_boxes[key(frame)];
        let members = canvas
            .nodes
            .iter()
            .filter_map(|node| {
                let prior = canvas.pending_move(key(node)).unwrap_or(node);
                if frame_of(prior) != key(frame) {
                    return None;
                }
                let pos = point_of(prior);
                let point = canvas
                    .boxes
                    .get(key(node))
                    .map(|r| (r.x, r.y))
                    .or_else(|| layout::positioned(pos).then(|| (num(&pos["x"]), num(&pos["y"]))));
                Some((key(node).to_owned(), Origin { point, position: placed(prior) }))
            })
            .collect();
        Self { start, frame: canvas.current_frame(frame).into_owned(), initial, preview: initial, resize, moved: false, members }
    }

    pub(in crate::canvas) fn valid(&self, canvas: &Canvas) -> bool {
        let id = key(&self.frame);
        let Some(current) = canvas.frames.iter().find(|f| key(f) == id) else { return false };
        let current = canvas.current_frame(current);
        if canvas.auto || canvas.read_only || current["locked"] == true || !same_geometry(&current, &self.frame) {
            return false;
        }
        // 整框平移包含被编组筛掉和折叠后不可见的成员
        let mut members = 0;
        for node in &canvas.nodes {
            let prior = canvas.pending_move(key(node)).unwrap_or(node);
            if frame_of(prior) != id {
                continue;
            }
            let Some(item) = self.members.get(key(node)) else { return false };
            if ["x", "y"].iter().any(|&field| point_of(prior)[field].as_f64() != item.position[field].as_f64()) {
                return false;
            }
            members += 1;
        }
        members == self.members.len()
    }

    pub(in crate::canvas) fn moving(&self) -> bool {
        self.moved && self.resize.is_none()
    }

    pub(in crate::canvas) fn moving_node(&self, id: &str) -> bool {
        self.moving() && self.members.contains_key(id)
    }

    pub(in crate::canvas) fn update(&mut self, pos: XY, scale: f32, frames: &mut HashMap<String, Rect>, boxes: &mut HashMap<String, Rect>) {
        let (dx, dy) = (pos.0 - self.start.0, pos.1 - self.start.1);
        if !self.moved && dx.hypot(dy) <= if self.resize.is_some() { 0. } else { 4. } {
            return;
        }
        self.moved = true;
        let r = self.initial;
        if let Some(corner) = self.resize {
            let fit = |side: f32, moved: f32, back: bool, least: f32| {
                (side + if back { -moved } else { moved } / scale).round().clamp(least, 1_000_000.)
            };
            self.preview.w = fit(r.w, dx, corner.left, 160.);
            self.preview.h = fit(r.h, dy, corner.top, 120.);
            self.preview.x = if corner.left { r.x + r.w - self.preview.w } else { r.x };
            self.preview.y = if corner.top { r.y + r.h - self.preview.h } else { r.y };
        } else {
            self.preview.x = snap(r.x + dx / scale);
            self.preview.y = snap(r.y + dy / scale);
        }
        self.apply(frames, boxes);
    }

    pub(in crate::canvas) fn apply(&self, frames: &mut HashMap<String, Rect>, boxes: &mut HashMap<String, Rect>) {
        if !self.moved {
            return;
        }
        let Some(target) = frames.get_mut(key(&self.frame)) else { return };
        *target = self.preview;
        if self.resize.is_none() {
            for (id, item) in &self.members {
                if let (Some((x, y)), Some(target)) = (item.point, boxes.get_mut(id)) {
                    target.x = x + (self.preview.x - self.initial.x);
                    target.y = y + (self.preview.y - self.initial.y);
                }
            }
        }
    }

    pub(in crate::canvas) fn finish(self, canvas: &mut Canvas, cx: &mut Context<Canvas>) {
        let frame = &self.frame;
        let id = key(frame);
        if !self.moved {
            return canvas.pick_frame(id, cx);
        }
        let r = self.preview;
        let (dx, dy) = (r.x - self.initial.x, r.y - self.initial.y);
        if canvas.auto || canvas.read_only || !canvas.realtime() || (dx == 0. && dy == 0. && r.w == self.initial.w && r.h == self.initial.h)
        {
            return canvas.relayout();
        }
        if !self.valid(canvas) {
            canvas.relayout();
            return toast::error(cx, t("canvas.history.changed"));
        }
        let mut nodes = vec![];
        if self.resize.is_some() {
            // 松手时按最新位置和尺寸判断归属，保留其他画框的成员
            let mut sizes = layout::NodeSizes::new(&canvas.nodes);
            for node in &canvas.nodes {
                let prior = canvas.pending_move(key(node)).unwrap_or(node);
                let old = frame_of(prior);
                let pos = point_of(prior);
                if !layout::positioned(pos) || (!old.is_empty() && old != id) {
                    continue;
                }
                let rect = Rect { x: num(&pos["x"]), y: num(&pos["y"]), ..sizes.rect(node) };
                let inside = belongs(r, rect);
                if inside == (old == id) {
                    continue;
                }
                let new = if inside { id } else { "" };
                nodes.push(json!({"key":key(node),"frame":new,"expectFrame":old,"expectPosition":placed(prior)}));
            }
        } else {
            for (key, item) in &self.members {
                let Some((x, y)) = item.point else { continue };
                let x = item.position["x"].as_f64().unwrap_or(x as f64) + dx as f64;
                let y = item.position["y"].as_f64().unwrap_or(y as f64) + dy as f64;
                nodes.push(json!({"key":key,"x":x,"y":y,"expectFrame":id,"expectPosition":item.position}));
            }
        }
        // 折叠时只平移，实际保存的宽高仍是展开时的宽高
        let next = if self.resize.is_some() { r } else { Rect { x: r.x, y: r.y, ..bounds(frame) } };
        let guard = DragGuard::new(id, self.members.into_keys().collect(), self.resize.map(|_| r), &nodes);
        canvas.flush_inspector(cx);
        let body = json!({"nodes":nodes,"frames":[geometry(frame,Some(next))],"layoutVersion":LAYOUT_VERSION});
        canvas.send_frame_drag(body, guard, cx);
    }
}

impl Canvas {
    fn frame_checks(&self, involved: &HashSet<&str>) -> Vec<Value> {
        self.frames.iter().filter(|f| involved.contains(key(f))).map(|f| geometry(&self.current_frame(f), None)).collect()
    }

    /// 整组选中画框，选区为它可见的全部成员
    pub(in crate::canvas) fn pick_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        let membership = self.pending_membership();
        let members = self
            .nodes
            .iter()
            .filter(|n| self.boxes.contains_key(key(n)) && member_frame(n, &membership) == Some(id))
            .map(|n| key(n).to_owned())
            .collect();
        self.select(members, cx);
        self.manage.picked = Some(id.to_owned());
    }

    /// 画框消失，或选区包含其他节点后，不再视为整组选中
    pub(in crate::canvas) fn check_picked(&mut self) {
        let Some(id) = self.manage.picked.as_deref() else { return };
        let membership = self.pending_membership();
        let whole = self.frame_boxes.contains_key(id)
            && self.selected.iter().all(|key| self.node(key).is_some_and(|node| member_frame(node, &membership) == Some(id)));
        if !whole {
            self.manage.picked = None;
        }
    }

    pub(in crate::canvas) fn frame_picked(&self) -> bool {
        self.manage.picked.is_some()
    }

    /// `point` 处展开的画框
    pub(in crate::canvas) fn frame_under(&self, point: XY) -> Option<&str> {
        let open = self.frames.iter().rev().filter(|frame| frame["collapsed"] != true).map(key);
        open.into_iter().find(|id| self.frame_boxes.get(*id).is_some_and(|area| area.contains(point)))
    }

    pub(in crate::canvas) fn finish_node_move(&mut self, original: HashMap<String, Rect>, cx: &mut Context<Self>) {
        let mut nodes = vec![];
        let mut involved = HashSet::new();
        for (id, from) in original {
            let Some(moved) = self.boxes.get(&id) else { continue };
            if moved.x == from.x && moved.y == from.y {
                continue;
            }
            let Some(node) = self.node(&id) else { continue };
            let prior = self.pending_move(&id).unwrap_or(node);
            let mut patch = json!({"key":id,"x":moved.x,"y":moved.y,"expectPosition":placed(prior)});
            if self.realtime() {
                let previous = frame_of(prior);
                let target = self.frame_at(*moved).unwrap_or_default();
                patch["expectFrame"] = json!(previous);
                if target != previous {
                    patch["frame"] = json!(target);
                }
                involved.extend([previous, target]);
            }
            nodes.push(patch);
        }
        if !nodes.is_empty() {
            let mut frames = self.frame_checks(&involved);
            let gridded = involved.iter().any(|id| self.grid(id).is_some());
            let before = gridded.then(|| (self.boxes.clone(), self.frame_boxes.clone()));
            self.drop_in_grids(&mut nodes, &mut frames);
            self.send_move(nodes, frames, cx);
            if let Some(before) = before {
                self.relayout();
                self.note_tidied(before);
                self.tidied_quietly();
            }
        } else if !self.selected.is_empty() && self.inspector.pending_reveal.is_none() {
            self.bring_into_view();
        }
    }

    pub(in crate::canvas) fn move_to_frame(&mut self, frame: &str, cx: &mut Context<Self>) {
        self.panel = None;
        self.anchor = None;
        if self.read_only || !self.realtime() {
            return;
        }
        let mut nodes = vec![];
        let mut origins = HashSet::new();
        let mut extent: Option<Rect> = None;
        for id in &self.selected {
            let Some(n) = self.node(id) else { continue };
            let prior = self.pending_move(id).unwrap_or(n);
            let old = frame_of(prior);
            if old == frame {
                continue;
            }
            if !old.is_empty() {
                origins.insert(old);
            }
            let mut patch = json!({"key":id,"frame":frame,"expectFrame":old});
            if !frame.is_empty()
                && !self.auto
                && let Some(&rect) = self.boxes.get(id)
            {
                patch["expectPosition"] = placed(prior);
                extent = Some(extent.map_or(rect, |r| r.union(rect)));
            }
            nodes.push(patch);
        }
        if nodes.is_empty() {
            return;
        }
        let mut frames = self.frame_checks(&origins);
        if frames.len() != origins.len() {
            return toast::error(cx, t("canvas.history.changed"));
        }
        if !frame.is_empty() {
            let Some(f) = self.frames.iter().find(|f| key(f) == frame) else { return };
            let f = self.current_frame(f);
            let current = bounds(&f);
            let expanded = extent
                .map(|r| current.union(r.around()))
                .filter(|r| r.x != current.x || r.y != current.y || r.w != current.w || r.h != current.h);
            frames.push(geometry(&f, expanded));
        }
        self.flush_inspector(cx);
        self.change(json!({"nodes":nodes,"frames":frames}), cx);
    }

    pub(in crate::canvas) fn frame_open(&self, id: &str) -> bool {
        self.frames.iter().any(|f| key(f) == id && f["locked"] != true && f["collapsed"] != true)
    }

    /// 成员移到指定位置、画框改为指定尺寸时要保存的内容，没有变化时为空
    fn framed_changes(&self, frame: &Value, spots: Vec<(&Value, XY)>, (w, h): XY) -> Option<Value> {
        let current = bounds(frame);
        let mut nodes = vec![];
        let mut changed = false;
        for (item, (x, y)) in spots {
            let mut node = json!({"key":key(item),"expectPosition":placed(item),"expectFrame":key(frame)});
            if !layout::positioned(item) || num(&item["x"]) != x || num(&item["y"]) != y {
                node["x"] = json!(x);
                node["y"] = json!(y);
                changed = true;
            }
            nodes.push(node);
        }
        let next = (current.w != w || current.h != h).then_some(Rect { w, h, ..current });
        let patch = geometry(frame, next);
        (changed || next.is_some()).then(|| json!({"nodes":nodes,"frames":[patch]}))
    }

    fn open_frame(&self, id: &str) -> Option<&Value> {
        self.frames.iter().find(|f| key(f) == id).filter(|_| self.realtime() && self.frame_open(id))
    }

    pub(in crate::canvas) fn tidied_frame(&self, id: &str) -> Option<Value> {
        let frame = self.open_frame(id)?;
        let members: Vec<_> = self.visible_nodes().into_iter().filter(|n| n["frame"] == id).collect();
        let all: Vec<_> = self.nodes.iter().filter(|n| n["frame"] == id).collect();
        let positions = layout::frame_members(&all, &members, &mut layout::NodeSizes::new(&self.nodes));
        let outer = positions.values().copied().reduce(Rect::union).map(Rect::around)?;
        let current = bounds(frame);
        let spots = members
            .into_iter()
            .map(|item| {
                let r = positions[key(item)];
                (item, ((current.x + r.x - outer.x).round(), (current.y + r.y - outer.y).round()))
            })
            .collect();
        self.framed_changes(frame, spots, (outer.w, outer.h))
    }

    /// 按从左到右、从上到下的顺序排成 `columns` 列，0 为自动
    pub(in crate::canvas) fn gridded_frame(&self, id: &str, columns: usize) -> Option<Value> {
        let frame = self.open_frame(id)?;
        let order = self.grid_members(id);
        let members: Vec<_> = order.iter().filter_map(|id| self.node(id)).filter(|node| node["frame"] == id).collect();
        if members.is_empty() {
            return None;
        }
        let columns = if columns == 0 { (members.len() as f32).sqrt().ceil() as usize } else { columns }.min(members.len());
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        let sizes: Vec<_> = members.iter().map(|node| sizes.rect(node)).collect();
        let (places, size) = grid_places(&sizes, columns);
        let current = bounds(frame);
        let spots = members.into_iter().zip(places).map(|(node, (x, y))| (node, (current.x + x, current.y + y))).collect();
        self.framed_changes(frame, spots, size)
    }

    /// 分镜组的成员依次放进格子
    pub(in crate::canvas) fn celled_frame(&self, id: &str) -> Option<Value> {
        let frame = self.open_frame(id)?;
        let grid = self.grid(id)?;
        let order = self.grid_members(id);
        let members: Vec<_> = order.iter().filter_map(|id| self.node(id)).filter(|node| node["frame"] == id).collect();
        let current = bounds(frame);
        let origin = (current.x, current.y);
        let area = grid.area(origin, members.len());
        let spots = members
            .into_iter()
            .enumerate()
            .map(|(index, node)| {
                let slot = grid.slot(origin, index);
                (node, (slot.x, slot.y))
            })
            .collect();
        self.framed_changes(frame, spots, (area.w, area.h))
    }

    pub(in crate::canvas) fn tidied_frames(&self) -> Option<Value> {
        let frames: Vec<_> = self.frames.iter().filter(|f| f["collapsed"] != true && f["locked"] != true).cloned().collect();
        let visible: Vec<_> = self.visible_nodes().into_iter().filter(|n| !self.pinned(n)).collect();
        let (mut positions, mut rects) = layout::arrange_frames(&self.nodes, &visible, &frames, false);
        let old = visible.iter().filter_map(|n| self.boxes.get(key(n)).copied()).chain(frames.iter().map(bounds)).reduce(Rect::union);
        let new = positions.values().chain(rects.values()).copied().reduce(Rect::union);
        let (old, new) = (old?, new?);
        // 保持左上角不变，遇到锁定的画框时将整块排版移到它下方
        let fixed: Vec<_> =
            self.frames.iter().filter(|f| f["locked"] == true).filter_map(|f| self.frame_boxes.get(key(f))).copied().collect();
        let (dx, mut dy) = (old.x - new.x, old.y - new.y);
        if fixed.iter().any(|area| positions.values().chain(rects.values()).any(|r| area.overlaps(Rect { x: r.x + dx, y: r.y + dy, ..*r })))
        {
            dy = fixed.iter().map(|r| r.y + r.h).fold(f32::NEG_INFINITY, f32::max) + layout::ROOT_GAP - new.y;
        }
        for r in positions.values_mut().chain(rects.values_mut()) {
            r.x = (r.x + dx + 0.5).floor();
            r.y = (r.y + dy + 0.5).floor();
        }
        let mut nodes = vec![];
        let mut changed = false;
        for node in visible {
            let Some(&moved) = positions.get(key(node)) else { continue };
            let frame = node["frame"].as_str().unwrap_or_default();
            let mut patch = json!({"key":key(node),"expectFrame":frame,"expectPosition":placed(node)});
            if !layout::positioned(node) || moved.x != num(&node["x"]) || moved.y != num(&node["y"]) {
                changed = true;
                patch["x"] = json!(moved.x);
                patch["y"] = json!(moved.y);
            }
            nodes.push(patch);
        }
        // 整理也依赖固定画框的边界。只核对这些画框的位置和状态
        let mut patches = Vec::with_capacity(self.frames.len());
        for frame in &self.frames {
            let old = bounds(frame);
            let next = rects.get(key(frame)).copied().filter(|r| old.x != r.x || old.y != r.y || old.w != r.w || old.h != r.h);
            changed |= next.is_some();
            patches.push(geometry(frame, next));
        }
        changed.then(|| json!({"nodes":nodes,"frames":patches}))
    }
}
