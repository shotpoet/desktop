//! 整理与对齐在提交时按最新画布计算坐标，排队期间先显示按当前落点算出的位置

use super::*;

#[derive(Clone)]
pub(super) struct Arrangement {
    layout: edit::Arrange,
    /// 排队期间被队友移动的节点和画框
    moved: HashSet<String>,
    synced: bool,
}

impl Canvas {
    pub(in crate::canvas) fn arrange(&mut self, layout: edit::Arrange, cx: &mut Context<Self>) {
        self.arrange_with(layout, None, cx);
    }

    /// `regrid` 为同一步里切换的分镜组设置，随位置一起撤销与重做
    pub(in crate::canvas) fn arrange_with(&mut self, layout: edit::Arrange, regrid: Option<manage::grids::Switch>, cx: &mut Context<Self>) {
        if self.read_only || self.closing || self.auto || self.drag.is_some() || self.board.is_empty() {
            return;
        }
        let plan = self.preview_arrangement(&layout);
        // 前面的写入可能改变位置，此时即使当前无需移动也要排队
        if plan.is_none() && !self.busy && self.writes.is_empty() {
            return;
        }
        self.flush_inspector(cx);
        let before = (!matches!(layout, edit::Arrange::Align(..))).then(|| (self.boxes.clone(), self.frame_boxes.clone()));
        let body = plan.map_or_else(|| json!({"nodes":[],"frames":[]}), |(body, _)| body);
        let mut command = Command::new(Method::PATCH, self.endpoint("nodes"), body);
        command.arrangement = Some(Box::new(Arrangement { layout, moved: HashSet::new(), synced: false }));
        command.regrid = regrid.map(Box::new);
        self.enqueue(command, Direction::Normal, cx);
        self.relayout();
        if let Some(before) = before {
            self.note_tidied(before);
        }
        cx.notify();
    }

    // 排队中的移动视为已经保存
    fn preview_arrangement(&mut self, layout: &edit::Arrange) -> Option<(Value, Option<edit::Tidy>)> {
        if !self.busy && self.writes.is_empty() {
            return self.arranged(layout);
        }
        let nodes = self
            .nodes
            .iter()
            .map(|node| {
                let mut node = node.clone();
                if let Some(patch) = self.pending_move(key(&node)) {
                    let place = manage::frames::point_of(patch);
                    for field in ["x", "y"] {
                        node[field] = place[field].clone();
                    }
                    if patch["frame"].is_string() {
                        node["frame"] = patch["frame"].clone();
                    }
                }
                node
            })
            .collect();
        let frames = self.frames.iter().map(|frame| self.current_frame(frame).into_owned()).collect();
        let saved = (std::mem::replace(&mut self.nodes, nodes), std::mem::replace(&mut self.frames, frames));
        let plan = self.arranged(layout);
        (self.nodes, self.frames) = saved;
        plan
    }

    /// 队友的改动尚未读取时，先读到最新画布再计算
    pub(super) fn arrangement_outdated(&mut self) -> bool {
        if !self.realtime() || self.pending_history.is_some() || !(self.loading || self.refresh_pending) {
            return false;
        }
        let Some(Queued::Write(command, _)) = self.writes.front_mut() else { return false };
        command.arrangement.as_mut().is_some_and(|item| !std::mem::replace(&mut item.synced, true))
    }

    pub(super) fn settle_arrangement(&mut self, mut command: Command, cx: &mut Context<Self>) -> Option<Command> {
        let item = command.arrangement.as_deref()?;
        // 只按已保存的位置计算，进行中的拖动和后面的写入不参与
        let drag = self.drag.take();
        let writes = std::mem::take(&mut self.writes);
        self.relayout();
        let plan = if self.read_only || self.auto { None } else { self.arranged(&item.layout) };
        self.writes = writes;
        self.drag = drag;
        self.relayout();
        // 不覆盖队友刚移动的位置，也不整理已被锁定、折叠或去掉的画框
        let conflict = if let Some((body, _)) = &plan {
            let mut patches = array(&body["nodes"]).iter().chain(array(&body["frames"]));
            patches.any(|patch| layout::positioned(patch) && item.moved.contains(key(patch)))
        } else {
            matches!(&item.layout, edit::Arrange::Frame(id) | edit::Arrange::Grid(id, _) | edit::Arrange::Cells(id) if !self.frame_open(id))
        };
        if conflict {
            dependents::take(&mut self.writes, &command, Direction::Normal);
            self.cancel_close();
            self.relayout();
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        let (body, guard) = plan?;
        command.body = body;
        command.guard = guard.map(|guard| Box::new(Guard::Tidy(guard)));
        Some(command)
    }

    /// 合并前记录队友移动的节点和画框
    pub(super) fn note_moves(&mut self, nodes: &[Value], frames: &[Value]) {
        if !self.writes.iter().filter_map(Queued::command).any(|command| command.arrangement.is_some()) {
            return;
        }
        let shifted = |old: &Value, new: &Value| {
            layout::positioned(old)
                && (old["frame"].as_str().unwrap_or_default() != new["frame"].as_str().unwrap_or_default()
                    || ["x", "y"].iter().any(|&field| old[field].as_f64() != new[field].as_f64()))
        };
        let nodes = nodes.iter().filter(|new| self.node(key(new)).is_some_and(|old| shifted(old, new)));
        let frames = frames.iter().filter(|new| self.frames.iter().any(|old| key(old) == key(new) && shifted(old, new)));
        let moved: Vec<_> = nodes.chain(frames).map(|item| key(item).to_owned()).collect();
        for entry in &mut self.writes {
            if let Queued::Write(Command { arrangement: Some(item), .. }, _) = entry {
                item.moved.extend(moved.iter().cloned());
            }
        }
    }
}
