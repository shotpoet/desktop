//! 自由排版中的画框。拖动只改屏幕上的矩形，松手后一起保存画框和受影响的节点

mod history;
mod view;

use super::*;
pub(in crate::canvas) use history::{DragGuard, Guard};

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
fn frame_of(placement: &Value) -> &str {
    placement["frame"].as_str().or_else(|| placement["expectFrame"].as_str()).unwrap_or_default()
}

fn belongs(area: Rect, r: Rect) -> bool {
    let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    x > area.x && x < area.x + area.w && y > area.y && y < area.y + area.h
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
    resize: bool,
    moved: bool,
    members: HashMap<String, Origin>,
}

impl FrameDrag {
    fn new(canvas: &Canvas, frame: &Value, start: XY, resize: bool) -> Self {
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
        self.moved && !self.resize
    }

    pub(in crate::canvas) fn moving_node(&self, id: &str) -> bool {
        self.moving() && self.members.contains_key(id)
    }

    pub(in crate::canvas) fn update(&mut self, pos: XY, scale: f32, frames: &mut HashMap<String, Rect>, boxes: &mut HashMap<String, Rect>) {
        let (dx, dy) = (pos.0 - self.start.0, pos.1 - self.start.1);
        if !self.moved && dx.hypot(dy) <= if self.resize { 0. } else { 4. } {
            return;
        }
        self.moved = true;
        let r = self.initial;
        if self.resize {
            self.preview.w = (r.w + dx / scale).round().clamp(160., 1_000_000.);
            self.preview.h = (r.h + dy / scale).round().clamp(120., 1_000_000.);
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
        if !self.resize {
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
        if !self.resize && !self.moved {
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
        if self.resize {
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
        let next = if self.resize { r } else { Rect { x: r.x, y: r.y, ..bounds(frame) } };
        let guard = DragGuard::new(id, self.members.into_keys().collect(), self.resize.then_some(r), &nodes);
        canvas.flush_inspector(cx);
        let body = json!({"nodes":nodes,"frames":[geometry(frame,Some(next))],"layoutVersion":LAYOUT_VERSION});
        canvas.send_frame_drag(body, guard, cx);
    }
}

impl Canvas {
    fn frame_checks(&self, involved: &HashSet<&str>) -> Vec<Value> {
        self.frames.iter().filter(|f| involved.contains(key(f))).map(|f| geometry(&self.current_frame(f), None)).collect()
    }

    fn pick_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        let membership = self.pending_membership();
        let members = self
            .nodes
            .iter()
            .filter(|n| self.boxes.contains_key(key(n)) && member_frame(n, &membership) == Some(id))
            .map(|n| key(n).to_owned())
            .collect();
        self.select(members, cx);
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
            let frames = self.frame_checks(&involved);
            self.send_move(nodes, frames, cx);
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

    pub(super) fn tidy_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(frame) = self.frames.iter().find(|f| key(f) == id) else { return };
        if self.read_only
            || self.busy
            || self.closing
            || !self.realtime()
            || self.auto
            || frame["locked"] == true
            || frame["collapsed"] == true
        {
            return;
        }
        let members: Vec<_> = self.visible_nodes().into_iter().filter(|n| n["frame"] == id).collect();
        if members.iter().any(|n| self.in_run(key(n))) {
            return toast::error(cx, t("canvas.run.locked"));
        }
        let all: Vec<_> = self.nodes.iter().filter(|n| n["frame"] == id).collect();
        let positions = layout::frame_members(&all, &members, &mut layout::NodeSizes::new(&self.nodes));
        let Some(outer) = positions.values().copied().reduce(Rect::union).map(Rect::around) else { return };
        let current = bounds(frame);
        let mut nodes = vec![];
        let mut changed = false;
        for item in members {
            let r = positions[key(item)];
            let (x, y) = ((current.x + r.x - outer.x).round(), (current.y + r.y - outer.y).round());
            let mut node = json!({"key":key(item),"expectPosition":placed(item),"expectFrame":id});
            if !layout::positioned(item) || num(&item["x"]) != x || num(&item["y"]) != y {
                node["x"] = json!(x);
                node["y"] = json!(y);
                changed = true;
            }
            nodes.push(node);
        }
        let next = (current.w != outer.w || current.h != outer.h).then_some(Rect { w: outer.w, h: outer.h, ..current });
        let patch = geometry(frame, next);
        self.panel = None;
        self.anchor = None;
        if changed || next.is_some() {
            self.apply_tidy(json!({"nodes":nodes,"frames":[patch]}), edit::TidyScope::Frame(id.to_owned()), cx);
        }
    }

    pub(in crate::canvas) fn tidy_frames(&mut self, cx: &mut Context<Self>) {
        let running: HashSet<_> =
            self.nodes.iter().filter(|n| self.in_run(key(n))).filter_map(|n| n["frame"].as_str().filter(|id| !id.is_empty())).collect();
        let frames: Vec<_> =
            self.frames.iter().filter(|f| f["collapsed"] != true && f["locked"] != true && !running.contains(key(f))).cloned().collect();
        let visible: Vec<_> = self
            .visible_nodes()
            .into_iter()
            .filter(|n| !self.locked(n) && n["frame"].as_str().is_none_or(|f| !running.contains(f)))
            .collect();
        let (mut positions, mut rects) = layout::arrange_frames(&self.nodes, &visible, &frames, false);
        let old = visible.iter().filter_map(|n| self.boxes.get(key(n)).copied()).chain(frames.iter().map(bounds)).reduce(Rect::union);
        let new = positions.values().chain(rects.values()).copied().reduce(Rect::union);
        let (Some(old), Some(new)) = (old, new) else { return };
        // 保持左上角不变，遇到锁定框或运行中的内容时将整块排版移到固定区域下方
        let fixed: Vec<_> = self
            .frames
            .iter()
            .filter(|f| f["locked"] == true || running.contains(key(f)))
            .filter_map(|f| self.frame_boxes.get(key(f)))
            .chain(self.nodes.iter().filter(|n| frame_of(n).is_empty() && self.in_run(key(n))).filter_map(|n| self.boxes.get(key(n))))
            .copied()
            .collect();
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
        if changed {
            self.apply_tidy(json!({"nodes":nodes,"frames":patches}), edit::TidyScope::All { frames: self.frames.len() }, cx);
        }
    }
}
