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

fn placed(node: &Value) -> Value {
    json!({"x":node["x"],"y":node["y"]})
}

fn belongs(area: Rect, r: Rect) -> bool {
    let (x, y) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
    x > area.x && x < area.x + area.w && y > area.y && y < area.y + area.h
}

struct Origin {
    key: String,
    rect: Rect,
    position: Value,
    member: bool,
}

pub(in crate::canvas) struct FrameDrag {
    start: XY,
    frame: Value,
    initial: Rect,
    preview: Rect,
    resize: bool,
    moved: bool,
    members: HashSet<String>,
    nodes: Vec<Origin>,
}

impl FrameDrag {
    fn new(canvas: &Canvas, frame: &Value, start: XY, resize: bool) -> Self {
        let initial = canvas.frame_boxes[key(frame)];
        let mut sizes = layout::NodeSizes::new(&canvas.nodes);
        let mut members = HashSet::new();
        let nodes = canvas
            .nodes
            .iter()
            .filter_map(|node| {
                let member = node["frame"] == frame["key"];
                if member {
                    members.insert(key(node).to_owned());
                }
                if resize {
                    // 缩放不能从其他画框抢走成员，也不改变尚未放置的节点
                    if !layout::positioned(node) || (!member && !node["frame"].as_str().unwrap_or_default().is_empty()) {
                        return None;
                    }
                } else if !member {
                    return None;
                }
                let rect = canvas.boxes.get(key(node)).copied().or_else(|| layout::positioned(node).then(|| sizes.rect(node)))?;
                Some(Origin { key: key(node).to_owned(), rect, position: placed(node), member })
            })
            .collect();
        Self { start, frame: frame.clone(), initial, preview: initial, resize, moved: false, members, nodes }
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
            for item in &self.nodes {
                if let Some(target) = boxes.get_mut(&item.key) {
                    target.x = item.rect.x + (self.preview.x - r.x);
                    target.y = item.rect.y + (self.preview.y - r.y);
                }
            }
        }
        frames.insert(key(&self.frame).to_owned(), self.preview);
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
        let mut nodes = vec![];
        for item in self.nodes {
            let old = if item.member { id } else { "" };
            let patch = if self.resize {
                let inside = belongs(r, item.rect);
                if inside == item.member {
                    continue;
                }
                let new = if inside { id } else { "" };
                json!({"key":item.key,"frame":new,"expectFrame":old,"expectPosition":item.position})
            } else {
                let x = item.position["x"].as_f64().unwrap_or(item.rect.x as f64) + dx as f64;
                let y = item.position["y"].as_f64().unwrap_or(item.rect.y as f64) + dy as f64;
                json!({"key":item.key,"x":x,"y":y,"expectFrame":id,"expectPosition":item.position})
            };
            nodes.push(patch);
        }
        // 折叠时只平移，实际保存的宽高仍是展开时的宽高
        let next = if self.resize { r } else { Rect { x: r.x, y: r.y, ..bounds(frame) } };
        let guard = DragGuard::new(id, self.members, self.resize.then_some(r), &nodes);
        canvas.flush_inspector(cx);
        let body = json!({"nodes":nodes,"frames":[geometry(frame,Some(next))],"layoutVersion":LAYOUT_VERSION});
        canvas.send_frame_drag(body, guard, cx);
    }
}

impl Canvas {
    fn pick_frame(&mut self, id: &str, cx: &mut Context<Self>) {
        let members =
            self.nodes.iter().filter(|node| node["frame"] == id && self.boxes.contains_key(key(node))).map(|n| key(n).to_owned()).collect();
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
                let previous = prior["frame"].as_str().or_else(|| prior["expectFrame"].as_str()).unwrap_or_default();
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
            let frames = self.frames.iter().filter(|f| involved.contains(key(f))).map(|f| geometry(f, None)).collect::<Vec<_>>();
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
        let mut extent: Option<Rect> = None;
        for id in &self.selected {
            let Some(n) = self.node(id) else { continue };
            let old = n["frame"].as_str().unwrap_or_default();
            if old == frame {
                continue;
            }
            let mut patch = json!({"key":id,"frame":frame,"expectFrame":old});
            if !frame.is_empty()
                && !self.auto
                && let Some(&rect) = self.boxes.get(id)
            {
                patch["expectPosition"] = placed(n);
                extent = Some(extent.map_or(rect, |r| r.union(rect)));
            }
            nodes.push(patch);
        }
        if nodes.is_empty() {
            return;
        }
        let mut frames = vec![];
        if !frame.is_empty() {
            let Some(f) = self.frames.iter().find(|f| key(f) == frame) else { return };
            let current = bounds(f);
            let expanded = extent
                .map(|r| current.union(r.around()))
                .filter(|r| r.x != current.x || r.y != current.y || r.w != current.w || r.h != current.h);
            frames.push(geometry(f, expanded));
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

    // 整理时把折叠框、锁定框和不可移动的节点当作占用区域。框与成员始终等距平移
    fn avoid_fixed(&self, visible: &[&Value], positions: &mut HashMap<String, Rect>, frames: &mut HashMap<String, Rect>) {
        let mut occupied: Vec<_> = self
            .frame_boxes
            .iter()
            .filter(|(id, _)| !frames.contains_key(*id))
            .chain(self.boxes.iter().filter(|(id, _)| !positions.contains_key(*id)))
            .map(|(_, r)| *r)
            .collect();
        if occupied.is_empty() {
            return;
        }
        let members: HashMap<_, _> =
            visible.iter().filter_map(|n| Some((key(n), n["frame"].as_str().filter(|id| frames.contains_key(*id))?))).collect();
        let mut units: Vec<_> = frames
            .iter_mut()
            .map(|(id, r)| (Some(id), r))
            .chain(positions.iter_mut().filter(|(id, _)| !members.contains_key(id.as_str())).map(|(_, r)| (None, r)))
            .collect();
        units.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
        let mut offsets = HashMap::new();
        for (frame, area) in units {
            let next = layout::clear_column(*area, occupied.iter().copied(), HEAD.max(36. / self.scale));
            if let Some(id) = frame {
                offsets.insert(id.as_str(), next.y - area.y);
            }
            *area = next;
            occupied.push(next);
        }
        for (id, owner) in members {
            if let Some(rect) = positions.get_mut(id) {
                rect.y += offsets[owner];
            }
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
        for r in positions.values_mut().chain(rects.values_mut()) {
            r.x = (r.x + old.x - new.x).round();
            r.y = (r.y + old.y - new.y).round();
        }
        self.avoid_fixed(&visible, &mut positions, &mut rects);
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
        let mut patches = vec![];
        for frame in &frames {
            let Some(&next) = rects.get(key(frame)) else { continue };
            let old = bounds(frame);
            if old.x != next.x || old.y != next.y || old.w != next.w || old.h != next.h {
                changed = true;
                patches.push(geometry(frame, Some(next)));
            } else {
                patches.push(geometry(frame, None));
            }
        }
        if changed {
            self.apply_tidy(json!({"nodes":nodes,"frames":patches}), edit::TidyScope::All, cx);
        }
    }
}
