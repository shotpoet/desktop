//! 自由排版中的整树整理与选区整理

use super::*;

#[derive(Clone)]
pub(in crate::canvas) enum Scope {
    All,
    Frame(String),
    Tree(HashSet<String>),
    Selection(HashSet<String>),
}

#[derive(Clone, PartialEq)]
struct Member {
    id: String,
    parent: Option<String>,
    frame: Option<String>,
    size: XY,
}

/// 位置与画框几何由批量接口核对，提交前再核对参与排版的节点、顺序、来源和尺寸
#[derive(Clone)]
pub(in crate::canvas) struct Tidy {
    scope: Scope,
    solo: Option<String>,
    hide_ungrouped: bool,
    members: Vec<Member>,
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
                let include = match self {
                    Scope::All => true,
                    Scope::Frame(target) => frame == Some(target.as_str()),
                    Scope::Tree(tree) => tree.contains(id) || parent.is_some_and(|p| tree.contains(p)),
                    Scope::Selection(selected) => selected.contains(id),
                };
                if !include {
                    return None;
                }
                let r = sizes.rect(n);
                Some(Member { id: id.to_owned(), parent: parent.map(str::to_owned), frame: frame.map(str::to_owned), size: (r.w, r.h) })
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
        let visible = layout::visible(&content.nodes, &content.groups, &content.frames, self.solo.as_deref(), self.hide_ungrouped);
        self.members == self.scope.members(&content.nodes, &visible)
    }
}

impl Canvas {
    pub(in crate::canvas) fn apply_tidy(&mut self, mut body: Value, scope: Scope, cx: &mut Context<Self>) {
        let guard = Tidy {
            members: scope.members(&self.nodes, &self.visible_nodes()),
            scope,
            solo: self.manage.solo.clone(),
            hide_ungrouped: self.manage.hide_ungrouped,
        };
        self.flush_inspector(cx);
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        self.send_tidy(body, guard, cx);
    }

    pub(in crate::canvas) fn tidy(&mut self, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return toast::error(cx, t("canvas.tidy.select"));
        }
        self.tidy_trees(false, cx);
    }

    pub(in crate::canvas) fn tidy_trees(&mut self, all: bool, cx: &mut Context<Self>) {
        if self.read_only || self.busy || self.closing || self.auto || self.drag.is_some() {
            return;
        }
        if all && self.realtime() && !self.frames.is_empty() {
            return self.tidy_frames(cx);
        }
        let visible = self.visible_nodes();
        let member = if all { None } else { self.selected.last().map(String::as_str) };
        let positions = layout::tidy_trees(&self.nodes, &visible, &self.boxes, member);
        let changes = visible
            .into_iter()
            .filter_map(|n| {
                let &(x, y) = positions.get(key(n))?;
                if self.locked(n) {
                    return Some((n, n["x"].as_f64()?, n["y"].as_f64()?));
                }
                Some((n, x, y))
            })
            .collect();
        if let Some(body) = self.placement_changes(changes) {
            let scope = if all { Scope::All } else { Scope::Tree(positions.keys().copied().map(str::to_owned).collect()) };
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
