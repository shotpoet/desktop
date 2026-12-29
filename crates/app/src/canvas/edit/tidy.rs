//! 自由排版中的整树整理与选区整理

use super::*;

#[derive(Clone)]
pub(in crate::canvas) enum Scope {
    All { frames: usize },
    Frame(String),
    Trees { keys: HashSet<String>, space: Vec<Rect> },
    Selection(HashSet<String>),
}

#[derive(Clone, PartialEq)]
struct Member {
    id: String,
    parent: Option<String>,
    frame: Option<String>,
    size: XY,
    obstacle: Option<XY>,
}

/// 位置与画框几何由批量接口核对，提交前再核对参与排版的节点、顺序、来源和尺寸
#[derive(Clone)]
pub(in crate::canvas) struct Tidy {
    scope: Scope,
    solo: Option<String>,
    hide_ungrouped: bool,
    members: Vec<Member>,
    frame_members: HashMap<String, HashSet<String>>,
}

// 改变画框边界时核对所有成员，包括独显或隐藏编组时不可见的节点
fn frame_members<'a>(nodes: &[Value], frames: impl Iterator<Item = &'a str>) -> HashMap<String, HashSet<String>> {
    let mut members: HashMap<_, _> = frames.map(|id| (id.to_owned(), HashSet::new())).collect();
    if !members.is_empty() {
        for node in nodes {
            if let Some(ids) = node["frame"].as_str().and_then(|id| members.get_mut(id)) {
                ids.insert(key(node).to_owned());
            }
        }
    }
    members
}

impl Scope {
    fn members(&self, all: &[Value], visible: &[&Value]) -> Vec<Member> {
        let parents = layout::visible_parents(all, visible);
        let mut sizes = layout::NodeSizes::new(all);
        visible
            .iter()
            .filter_map(|&n| {
                let id = key(n);
                let parent = parents.get(id).copied();
                let frame = n["frame"].as_str().filter(|id| !id.is_empty());
                let r = sizes.rect(n);
                let obstacle = match self {
                    Scope::Frame(target) if frame != Some(target.as_str()) => return None,
                    Scope::Selection(selected) if !selected.contains(id) => return None,
                    Scope::Trees { keys, space } if !keys.contains(id) && !parent.is_some_and(|p| keys.contains(p)) => {
                        if !layout::positioned(n) || !space.iter().any(|area| area.overlaps(r)) {
                            return None;
                        }
                        Some((r.x, r.y))
                    }
                    _ => None,
                };
                Some(Member {
                    id: id.to_owned(),
                    parent: parent.map(str::to_owned),
                    frame: frame.map(str::to_owned),
                    size: (r.w, r.h),
                    obstacle,
                })
            })
            .collect()
    }
}

impl Tidy {
    pub(in crate::canvas) fn matches(&self, snapshot: &Snapshot) -> bool {
        if snapshot.board["mode"] == "auto" {
            return false;
        }
        let content = &snapshot.content;
        if matches!(self.scope, Scope::All { frames } if content.frames.len() != frames) {
            return false;
        }
        if self.frame_members != frame_members(&content.nodes, self.frame_members.keys().map(String::as_str)) {
            return false;
        }
        let visible = layout::visible(&content.nodes, &content.groups, &content.frames, self.solo.as_deref(), self.hide_ungrouped);
        self.members == self.scope.members(&content.nodes, &visible)
    }
}

impl Canvas {
    pub(in crate::canvas) fn apply_tidy(&mut self, mut body: Value, scope: Scope, cx: &mut Context<Self>) {
        let guard = Tidy {
            members: scope.members(&self.nodes, &self.visible_nodes()),
            frame_members: frame_members(&self.nodes, array(&body["frames"]).iter().filter(|f| f["x"].is_number()).map(key)),
            scope,
            solo: self.manage.solo.clone(),
            hide_ungrouped: self.manage.hide_ungrouped,
        };
        self.flush_inspector(cx);
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        self.send_tidy(body, guard, cx);
    }

    pub(in crate::canvas) fn tidy(&mut self, cx: &mut Context<Self>) {
        self.tidy_trees(self.selected.is_empty(), cx);
    }

    pub(in crate::canvas) fn tidy_trees(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.read_only || self.busy || self.closing || self.auto || self.drag.is_some() {
            return;
        }
        if all && self.realtime() && !self.frames.is_empty() {
            return self.tidy_frames(cx);
        }
        let visible = self.visible_nodes();
        let fixed = visible.iter().filter(|n| self.locked(n)).map(|n| key(n)).collect();
        let occupied = self
            .frames
            .iter()
            .filter(|f| f["locked"] == true || f["collapsed"] == true)
            .filter_map(|f| self.frame_boxes.get(key(f)).copied())
            .collect();
        let selection = (!all).then_some(self.selected.as_slice());
        let positions = layout::tidy_trees(&self.nodes, &visible, &self.boxes, selection, &fixed, occupied);
        let changes = visible
            .into_iter()
            .filter_map(|n| {
                let &(x, y) = positions.get(key(n))?;
                Some((n, x, y))
            })
            .collect();
        if let Some(body) = self.placement_changes(changes) {
            let scope = if all {
                Scope::All { frames: self.frames.len() }
            } else {
                // 正向整理和撤销均核对落点，远处无关的节点仍能独立编辑
                let mut space = Vec::with_capacity(2 * positions.len());
                for (&id, &(x, y)) in &positions {
                    let from = self.boxes[id];
                    space.push(from);
                    space.push(Rect { x: x as f32, y: y as f32, ..from });
                }
                Scope::Trees { keys: positions.keys().copied().map(str::to_owned).collect(), space }
            };
            self.apply_tidy(body, scope, cx);
        }
    }

    pub(in crate::canvas) fn tidy_selection(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.busy || self.closing || self.auto || self.drag.is_some() || self.selected.len() < 2 {
            return;
        }
        let selected: HashSet<_> = self.selected.iter().cloned().collect();
        let mut visible = self.visible_nodes();
        visible.retain(|n| selected.contains(key(n)) && !self.locked(n));
        let extent = visible.iter().filter_map(|n| self.boxes.get(key(n))).copied().reduce(Rect::union);
        let Some(rect) = extent else { return };
        let layout = layout::arrange(&self.nodes, &visible, None);
        let changes = visible
            .into_iter()
            .map(|node| {
                let r = layout[key(node)];
                (node, (rect.x + r.x).round() as f64, (rect.y + r.y - HEAD).round() as f64)
            })
            .collect();
        if let Some(body) = self.placement_changes(changes) {
            self.apply_tidy(body, Scope::Selection(selected), cx);
        }
    }
}
