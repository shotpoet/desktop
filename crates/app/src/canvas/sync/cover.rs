//! 自由排版中，成员变大时扩大画框，右侧与下方的画框连同成员一起避让

use super::*;
use manage::frames::{bounds, geometry};

#[derive(Default)]
pub(in crate::canvas) struct Coverage {
    sizes: HashMap<String, XY>,
    pending: HashSet<String>,
    pub(super) retry: Option<(HashSet<String>, Value)>,
    before_agent: Option<HashSet<String>>,
    timer: Option<Task<()>>,
}

fn occupied(frame: &Value, rect: Rect) -> Rect {
    if frame["collapsed"] == true { Rect { w: 350., h: 96., ..rect } } else { rect }
}

// 所有归框成员都参与计算，包括折叠或编组隐藏的节点。没有坐标的成员留给自动落位处理
pub(super) fn changes(frames: &[Value], nodes: &[Value], pending: &HashSet<String>) -> Option<Value> {
    let mut sizes = layout::NodeSizes::new(nodes);
    let mut areas = HashMap::<&str, Rect>::new();
    for node in nodes {
        let Some(id) = node["frame"].as_str().filter(|id| pending.contains(*id)) else { continue };
        if layout::positioned(node) {
            let rect = sizes.rect(node);
            areas.entry(id).and_modify(|area| *area = area.union(rect)).or_insert(rect);
        }
    }

    let mut queue = VecDeque::new();
    let mut rects = HashMap::new();
    let mut shifts = HashMap::<&str, XY>::new();
    for frame in frames {
        let Some(area) = areas.get(key(frame)).filter(|_| frame["locked"] != true) else { continue };
        let old = bounds(frame);
        let next = old.union(area.around());
        if next.x < old.x || next.y < old.y || next.w > old.w || next.h > old.h {
            rects.insert(key(frame), next);
            queue.push_back((frame, occupied(frame, old)));
        }
    }

    // 保留原来就相交的画框。只向下或向右推开，间距限制在 72 到 120 之间
    for _ in 0..frames.len() * 4 {
        let Some((frame, from)) = queue.pop_front() else { break };
        let to = occupied(frame, rects[key(frame)]);
        for other in frames {
            let id = key(other);
            if id == key(frame) || other["locked"] == true {
                continue;
            }
            let rect = rects.get(id).copied().unwrap_or_else(|| bounds(other));
            let area = occupied(other, rect);
            if from.overlaps(area) || !to.overlaps(area) {
                continue;
            }
            let (dx, dy) = if area.y >= from.y + from.h {
                (0., snap(to.y + to.h + (area.y - from.y - from.h).clamp(72., 120.) - area.y))
            } else if area.x >= from.x + from.w {
                (snap(to.x + to.w + (area.x - from.x - from.w).clamp(72., 120.) - area.x), 0.)
            } else {
                continue;
            };
            queue.push_back((other, area));
            rects.insert(id, Rect { x: rect.x + dx, y: rect.y + dy, ..rect });
            let shift = shifts.entry(id).or_default();
            shift.0 += dx;
            shift.1 += dy;
        }
    }
    if rects.is_empty() {
        return None;
    }

    // 同一请求中核对成员归属和坐标。只有让开的画框需要平移成员
    let mut members = Vec::new();
    for node in nodes {
        let Some(id) = node["frame"].as_str().filter(|id| rects.contains_key(*id)) else { continue };
        let Some((x, y)) = node["x"].as_f64().zip(node["y"].as_f64()) else { continue };
        let mut patch = json!({"key":key(node),"expectFrame":id,"expectPosition":{"x":node["x"],"y":node["y"]}});
        if let Some(&(dx, dy)) = shifts.get(id) {
            patch["x"] = json!(x + f64::from(dx));
            patch["y"] = json!(y + f64::from(dy));
        }
        members.push(patch);
    }
    members.sort_unstable_by(|a, b| key(a).cmp(key(b)));
    let patches: Vec<_> = frames.iter().filter_map(|f| rects.get(key(f)).map(|r| geometry(f, Some(*r)))).collect();
    Some(json!({"nodes":members,"frames":patches,"layoutVersion":LAYOUT_VERSION}))
}

// 冲突后允许按扩大框内的新落点重算一次，不再移动队友已经调整过的框和成员
fn can_retry(previous: &Value, next: &Value) -> bool {
    for field in ["frames", "nodes"] {
        let before: HashMap<_, _> = array(&previous[field]).iter().map(|patch| (key(patch), patch)).collect();
        for patch in array(&next[field]).iter().filter(|p| layout::positioned(p)) {
            let Some(old) = before.get(key(patch)) else { return false };
            if !layout::positioned(old) || ["expect", "expectPosition", "expectFrame"].iter().any(|&k| old[k] != patch[k]) {
                return false;
            }
        }
    }
    true
}

// 只取本机成功写入的几何差值。撤销和重做的目标与校验值一起平移，队友的移动仍由服务端核对
pub(in crate::canvas) struct Offsets<'a> {
    pub(in crate::canvas) nodes: HashMap<&'a str, [f64; 2]>,
    pub(in crate::canvas) frames: HashMap<&'a str, [f64; 4]>,
}

fn translate(item: &mut Value, offsets: &[f64]) {
    for ((index, field), &delta) in ["x", "y", "w", "h"].into_iter().enumerate().zip(offsets) {
        let value = if item.is_array() { item.get_mut(index) } else { item.get_mut(field) };
        if delta != 0.
            && let Some(value) = value
            && let Some(n) = value.as_f64()
        {
            *value = json!(n + delta);
        }
    }
}

impl<'a> Offsets<'a> {
    fn new(body: &'a Value) -> Self {
        fn delta(patch: &Value, prior: &str, field: &str) -> f64 {
            patch[field].as_f64().zip(patch[prior][field].as_f64()).map_or(0., |(to, from)| to - from)
        }
        let nodes = array(&body["nodes"])
            .iter()
            .filter(|n| layout::positioned(n))
            .map(|n| (key(n), ["x", "y"].map(|f| delta(n, "expectPosition", f))))
            .collect();
        let frames = array(&body["frames"]).iter().map(|p| (key(p), ["x", "y", "w", "h"].map(|f| delta(p, "expect", f)))).collect();
        Self { nodes, frames }
    }

    pub(in crate::canvas) fn frame(&self, frame: &mut Value) {
        if let Some(delta) = self.frames.get(key(frame)) {
            translate(frame, delta);
            if let Some(expected) = frame.get_mut("expect") {
                translate(expected, delta);
            }
        }
    }

    fn adjust(&self, command: &mut Command) {
        let body = &mut command.body;
        if command.path.ends_with("/nodes") && command.method == Method::PATCH {
            if let Some(nodes) = body.get_mut("nodes").and_then(Value::as_array_mut) {
                for node in nodes {
                    if let Some(delta) = self.nodes.get(key(node)) {
                        translate(node, delta);
                        if let Some(expected) = node.get_mut("expectPosition") {
                            translate(expected, delta);
                        }
                    }
                }
            }
            if let Some(frames) = body.get_mut("frames").and_then(Value::as_array_mut) {
                for frame in frames {
                    self.frame(frame);
                }
            }
        } else if command.path.ends_with("/removals") {
            self.positions(&mut body["expect"]["nodes"]);
        }
        match command.guard.as_deref_mut() {
            Some(Guard::FrameDrag(guard)) => guard.adjust(self),
            Some(Guard::Frame(guard)) => {
                guard.adjust(self);
                if command.method == Method::POST {
                    self.frame(body);
                }
            }
            Some(Guard::Batch(group)) => group.adjust(self),
            _ => {}
        }
    }

    fn positions(&self, positions: &mut Value) {
        for (id, delta) in &self.nodes {
            if let Some(point) = positions.get_mut(*id) {
                translate(point, delta);
            }
        }
    }
}

impl Command {
    // 切回自动排版前补上期间新增的节点。已有坐标仍按历史值校验，重做时恢复同一组落点
    pub(super) fn include_new_positions(&mut self, canvas: &Canvas) {
        let Some(positions) = self.body["expectPositions"].as_object_mut() else { return };
        positions.retain(|id, _| canvas.node_index.contains_key(id));
        for node in canvas.nodes.iter().filter(|n| layout::positioned(n)) {
            positions.entry(key(node)).or_insert_with(|| json!([node["x"], node["y"]]));
        }
    }
}

impl Canvas {
    pub(super) fn adjust_frame_history(&mut self, body: &Value) {
        let offsets = Offsets::new(body);
        for stack in [&mut self.undo, &mut self.redo] {
            for command in stack.iter_mut().rev() {
                // 自动排版会清空坐标，更早的自由排版有自己的一组位置
                if command.path.ends_with("/layout") {
                    offsets.positions(&mut command.body["expectPositions"]);
                    break;
                }
                offsets.adjust(command);
            }
        }
    }

    pub(in crate::canvas) fn inherit_frame_size(&mut self, source: &str, target: &str) {
        if let Some(&size) = self.manage.cover.sizes.get(source) {
            self.manage.cover.sizes.insert(target.to_owned(), size);
        }
    }

    pub(in crate::canvas) fn agent_frame_writes(&mut self, keys: Vec<String>) {
        if self.auto || self.read_only || !self.realtime() {
            return;
        }
        self.manage.cover.before_agent.get_or_insert_with(|| self.frames.iter().map(|f| key(f).to_owned()).collect());
        self.manage.cover.pending.extend(keys);
    }

    pub(super) fn grow_frames(&mut self, cx: &mut Context<Self>) {
        if self.auto || self.read_only || !self.realtime() || self.closing {
            self.manage.cover = Coverage::default();
            return;
        }
        let cover = &mut self.manage.cover;
        if !self.loading
            && !self.refresh_pending
            && let Some(before) = cover.before_agent.take()
        {
            cover.pending.extend(self.frames.iter().map(key).filter(|id| !before.contains(*id)).map(str::to_owned));
        }
        // 自动比例会随其他节点的结果变化，按完整画布的尺寸比较
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        let mut current = HashMap::new();
        for node in &self.nodes {
            let Some(frame) = node["frame"].as_str().filter(|id| !id.is_empty()) else { continue };
            let r = sizes.rect(node);
            if cover.sizes.get(key(node)).is_some_and(|&(w, h)| r.w > w || r.h > h) {
                cover.pending.insert(frame.to_owned());
            }
            current.insert(key(node).to_owned(), (r.w, r.h));
        }
        cover.sizes = current;
        if cover.timer.is_some() || (cover.pending.is_empty() && cover.retry.is_none()) {
            return;
        }
        cover.timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(400)).await;
                if !matches!(this.update(cx, |this, cx| this.cover_frames(cx)), Ok(false)) {
                    break;
                }
            }
        }));
    }

    // 等待拖动和写入完成，按最后确认的落点排版
    fn cover_frames(&mut self, cx: &mut Context<Self>) -> bool {
        if self.auto || self.read_only || !self.realtime() || self.closing || self.failed {
            self.manage.cover.timer = None;
            return true;
        }
        if self.drag.is_some()
            || self.busy
            || self.loading
            || self.refresh_pending
            || self.pending_history.is_some()
            || !self.writes.is_empty()
        {
            return false;
        }
        self.manage.cover.timer = None;
        let pending = std::mem::take(&mut self.manage.cover.pending);
        let retry = self.manage.cover.retry.take().and_then(|(mut keys, before)| {
            keys.extend(pending.iter().cloned());
            let body = changes(&self.frames, &self.nodes, &keys)?;
            can_retry(&before, &body).then_some((keys, body, true))
        });
        let next = retry.or_else(|| {
            if pending.is_empty() {
                return None;
            }
            changes(&self.frames, &self.nodes, &pending).map(|body| (pending, body, false))
        });
        if let Some((keys, body, retried)) = next {
            let command = Command::new(Method::PATCH, self.endpoint("nodes"), body).guarded(Guard::Cover { keys, retried });
            self.enqueue(command, Direction::Normal, cx);
            self.relayout();
        }
        true
    }
}
