//! 新建节点的落点和归框。自由模式按中心位置判断，自动排版跟随主来源

use super::*;

#[derive(Clone, Copy)]
pub(in crate::canvas) struct Landing {
    pub point: XY,
    pub left: bool,
}

/// 点击「＋」打开的新建菜单：菜单的位置、新节点是否排在同级最前，以及引用整个画框时画框的区域
#[derive(Clone, Copy)]
pub(in crate::canvas) struct Branch {
    pub at: XY,
    pub first: bool,
    pub group: Option<Rect>,
}

impl Landing {
    pub(in crate::canvas) fn place(self, size: Rect) -> Rect {
        let x = self.point.0 - if self.left { size.w } else { 0. };
        Rect { x: snap(x), y: snap(self.point.1 - size.h / 2.), ..size }
    }
}

impl Canvas {
    pub(in crate::canvas) fn place_and_run(&mut self, node: Value, action: &str, body: Value, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.board.is_empty() {
            return;
        }
        let path = format!("/api/canvas/nodes/{}/{action}", key(&node));
        let review = inspector::Launch::new_node(self, &node);
        self.place(node, cx);
        self.send_launch(path, body, review, None, cx);
    }

    /// 新建菜单引用整个画框时，画框的区域
    pub(in crate::canvas) fn branch_group(&self) -> Option<Rect> {
        self.branch.filter(|_| self.panel == Some(Panel::Add))?.group
    }

    // 隐藏节点没有屏幕矩形，按最后一次待保存的拖动计算位置
    pub(in crate::canvas) fn placed_rect<'a>(&self, node: &'a Value, sizes: &mut layout::NodeSizes<'a>) -> Option<Rect> {
        if let Some(rect) = self.boxes.get(key(node)) {
            return Some(*rect);
        }
        let point = manage::frames::point_of(self.pending_move(key(node)).unwrap_or(node));
        layout::positioned(point).then(|| Rect { x: num(&point["x"]), y: num(&point["y"]), ..sizes.rect(node) })
    }

    pub(in crate::canvas) fn occupied_nodes(&self) -> Vec<Rect> {
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        let placed = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| self.placed_rect(n, &mut sizes));
        placed.chain(self.imports.occupied()).collect()
    }

    pub(in crate::canvas) fn place(&mut self, body: Value, cx: &mut Context<Self>) {
        self.place_branch(body, Placement::Append, cx);
    }

    pub(in crate::canvas) fn place_branch(&mut self, body: Value, placement: Placement, cx: &mut Context<Self>) {
        let size = layout::NodeSizes::new(&self.nodes).rect(&body);
        self.place_node(body, size, None, placement, cx);
    }

    pub(in crate::canvas) fn place_resource(&mut self, body: Value, kind: &str, result: &Value, cx: &mut Context<Self>) {
        let size = Rect::from_node(&json!({"kind":"asset","upload":{"kind":kind,"output":result}}));
        self.place_node(body, size, None, Placement::Append, cx);
    }

    pub(in crate::canvas) fn place_refinement(&mut self, generation: &Value, source: &str, cx: &mut Context<Self>) {
        let size = Rect::from_node(&json!({"kind":"generation","generation":generation}));
        self.anchor = None;
        self.place_node(json!({"kind":"generation","generation":generation["key"]}), size, Some(source), Placement::Append, cx);
    }

    fn place_node(&mut self, mut body: Value, size: Rect, after: Option<&str>, placement: Placement, cx: &mut Context<Self>) {
        if self.read_only || self.denied || self.board.is_empty() {
            return;
        }
        self.flush_inspector(cx);
        let source = after.or_else(|| layout::parent(&body)).map(str::to_owned);
        let wire = self.wire_drop.take().filter(|_| self.panel == Some(Panel::Add) && self.anchor.is_some() && !self.sources.is_empty());
        let frame = if self.auto {
            source.as_deref().and_then(|id| self.node(id)).and_then(|n| n["frame"].as_str())
        } else {
            let rect = if let Some(point) = wire {
                point.place(size)
            } else if let Some((x, y)) = self.anchor {
                let (x, y) = self.world(x, y);
                Rect { x: snap(x - size.w / 2.), y: snap(y - size.h / 2.), ..size }
            } else {
                // 复制为草稿指定同级顺序，落在原结果下方。换来源的新版本沿用主来源右侧的空位
                let duplicate = match &placement {
                    Placement::Version(id) if body["order"].is_number() => self.boxes.get(id),
                    _ => None,
                };
                let (x, y) = if let Some(original) = duplicate {
                    (original.x, original.y + original.h + HEAD + 72.)
                } else if let Some(group) = self.branch_group() {
                    (group.x + group.w + 160., group.y + HEAD)
                } else if let Some(parent) = source.as_deref().and_then(|id| self.boxes.get(id)) {
                    (parent.x + parent.w + 160., parent.y)
                } else {
                    let (x, y) = self.center();
                    let (x, y) = self.world(x, y);
                    (x - size.w / 2., y - size.h / 2.)
                };
                layout::free_spot(Rect { x, y, ..size }, self.occupied_nodes().into_iter())
            };
            body["x"] = json!(rect.x);
            body["y"] = json!(rect.y);
            self.frame_at(rect)
        };
        let target = frame
            .filter(|_| self.realtime())
            .and_then(|id| self.frames.iter().find(|f| key(f) == id && f["locked"] != true && f["collapsed"] != true).cloned());
        let placement = if !self.auto
            && target.is_none()
            && wire.is_none()
            && self.anchor.is_none()
            && self.branch_group().is_none()
            && matches!(placement, Placement::Append)
            && body["kind"] == "draft"
            && layout::parent(&body).is_some()
        {
            Placement::Continuation
        } else {
            placement
        };
        self.panel = None;
        self.anchor = None;
        self.sources.clear();
        if let Some(frame) = &target {
            if key(&body).is_empty() {
                body["key"] = json!(new_key());
            }
            body["frame"] = frame["key"].clone();
        } else {
            body["layoutVersion"] = json!(LAYOUT_VERSION);
        }
        self.send_placed_node(body, target, source, placement, cx);
    }
}
