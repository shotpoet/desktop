//! 视口、节点、连接端口与画框。鼠标位置统一换算成画布坐标再做命中测试

mod blank;
mod card;
mod guides;
mod header;
mod ports;
mod preview;
pub(super) mod prose;
mod resize;
mod story;
mod tilt;

pub(super) use blank::Framing;
pub(super) use header::node_icon;
pub(super) use ports::Port;
pub(super) use preview::WirePreview;
pub(super) use resize::Resize;
pub(super) use tilt::Tilt;

use super::*;
use crate::ui::dots::Dots;
use crate::ui::wash::Wash as _;
use std::time::Instant;

enum WireAction {
    Version,
    Reverse,
    Append,
    Cut,
    Continue,
    Cycle,
    Queued,
    Refused,
}

pub(super) struct Glide {
    start: Instant,
    from: (XY, f32),
    pub(super) to: (XY, f32),
}

impl Glide {
    pub(super) fn new(from: (XY, f32), to: (XY, f32)) -> Self {
        Self { start: Instant::now(), from, to }
    }

    // 镜头按倍数缩放，位置按缩放进度插值，画面始终围绕同一点缩放
    pub(super) fn frame(&self, duration: Duration, window: &mut Window) -> Option<(XY, f32)> {
        let progress = self.start.elapsed().as_secs_f32() / duration.as_secs_f32();
        if progress >= 1. {
            return None;
        }
        let eased = 1. - (1. - progress).powi(4);
        let ((x, y), initial) = self.from;
        let ((u, v), target) = self.to;
        let ratio = target / initial;
        let scale = initial * ratio.powf(eased);
        let amount = if (ratio - 1.).abs() > 0.001 { (scale - initial) / (target - initial) } else { eased };
        window.request_animation_frame();
        Some(((x + (u - x) * amount, y + (v - y) * amount), scale))
    }
}

pub(super) fn tool(id: impl Into<ElementId>, glyph: &str, label: &str, on: bool, p: Palette) -> Stateful<Div> {
    named_tool(id, glyph, t(label), on, p)
}

pub(super) fn named_tool(id: impl Into<ElementId>, glyph: &str, label: String, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(34.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(10.))
        .cursor_pointer()
        .when(on, |d| d.bg(p.alpha2))
        .wash(p.surface_hover)
        .child(icon(glyph, 18, if on { p.accent } else { p.primary }))
        .tooltip(ui::tooltip::text(label))
}

impl Canvas {
    /// 节点内文字的缩放：50% 到 100% 之间保持原字号，再小时随画面缩小，放大时随画面放大
    pub(super) fn text_scale(&self) -> f32 {
        if self.scale > 1. { self.scale } else { (self.scale / 0.5).min(1.) }
    }

    /// 低于 30% 时，标题、选框和端口随画面一起缩小
    pub(super) fn node_ui_scale(&self) -> f32 {
        (self.scale / 0.3).min(1.)
    }

    pub(super) fn moving_cards(&self) -> bool {
        match &self.drag {
            Some(Drag::Move { offset: Some(_), .. }) => true,
            Some(Drag::Frame(frame)) => frame.moving(),
            _ => false,
        }
    }

    // 合并协作变更后只更新仍可见的节点，沿用新布局中的宽高
    pub(super) fn apply_drag_preview(&mut self) {
        match &self.drag {
            Some(Drag::Move { offset: Some((dx, dy)), original, .. }) => {
                for (id, from) in original {
                    if let Some(r) = self.boxes.get_mut(id) {
                        r.x = from.x + dx;
                        r.y = from.y + dy;
                    }
                }
            }
            Some(Drag::Frame(frame)) => frame.apply(&mut self.frame_boxes, &mut self.boxes),
            Some(Drag::Size(resize)) => resize.apply(&mut self.boxes),
            _ => {}
        }
    }

    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.card_press = None;
        self.inspector.pending_reveal = None;
        match drag {
            Drag::Move { .. } | Drag::Frame(_) | Drag::Size(_) => self.relayout(),
            Drag::Pan { moved: true, .. } => self.viewport_changed(cx),
            Drag::Wire { .. } => self.wire_preview = None,
            _ => {}
        }
        if self.refresh_pending {
            self.refresh(cx);
        }
        cx.notify();
        true
    }

    fn movable(&self, id: &str) -> bool {
        !self.read_only && !self.auto && self.node(id).is_some_and(|n| !self.pinned(n) && n["upload"]["output"]["pending"] != true)
    }

    pub(super) fn card_tapped(&self, id: &str, position: Point<Pixels>) -> bool {
        let pos = self.local(position);
        self.card_press.as_ref().is_some_and(|(key, start)| key == id && (pos.0 - start.0).hypot(pos.1 - start.1) <= 4.)
    }

    fn open_card(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        self.inspector.pending_reveal = None;
        window.prevent_default();
        let editable = !self.read_only && !self.in_run(&id);
        let Some(node) = self.node(&id) else { return };
        if node["cut"].is_object() {
            if self.owner() {
                self.open_cut_node(&id, window, cx);
            } else if let Some(rect) = self.boxes.get(&id).copied() {
                self.focus_card(rect, cx);
            }
        } else if editable && node["kind"] == "tool" {
            self.open_director(id, cx);
        } else if editable && matches!(node["kind"].as_str(), Some("text" | "script")) {
            self.focus_inspector(window, cx);
        } else if let Some(rect) = self.boxes.get(&id).copied() {
            self.focus_card(rect, cx);
        }
    }

    // 选中后出现的播放按钮和端口不能截走原处的第二次按下
    fn capture_card_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, start)) = self.card_press.take() else { return };
        if event.button != MouseButton::Left
            || event.click_count < 2
            || self.hand
            || self.space
            || self.drag.is_some()
            || event.modifiers.shift
            || event.modifiers.platform
            || event.modifiers.control
        {
            return;
        }
        let pos = self.local(event.position);
        if (pos.0 - start.0).hypot(pos.1 - start.1) <= 4.
            && self.selected.len() == 1
            && self.selected[0] == id
            && self.hit(self.world(pos.0, pos.1), true).as_ref() == Some(&id)
        {
            cx.stop_propagation();
            self.open_card(id, window, cx);
        }
    }

    fn press(&mut self, event: &MouseDownEvent, lines: &[edges::Line], window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() {
            return;
        }
        self.focus.focus(window, cx);
        self.inspector.pending_reveal = None;
        let dismiss_groups = self.panel.take().is_none() && self.group_overlay();
        self.anchor = None;
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        let multi = event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
        if event.button == MouseButton::Middle || ((self.space || self.hand) && event.button == MouseButton::Left) {
            let clear_on_click = event.button == MouseButton::Left
                && self.hit(world, true).is_none()
                && !self.frame_boxes.values().any(|r| r.contains(world));
            self.drag = Some(Drag::Pan { last: pos, moved: false, clear_on_click, dismiss_groups });
        } else if let Some(id) = self.hit(world, true) {
            let r = self.boxes[&id];
            // 整组选中时，按住其中一个节点只操作该节点
            let whole = self.frame_picked();
            if event.button == MouseButton::Right {
                if whole || !self.selected.contains(&id) {
                    self.select(vec![id], cx);
                }
                self.panel = Some(if self.read_only { Panel::Selection } else { Panel::Menu });
                self.anchor = Some(pos);
            } else if let Some(port) = self.node(&id).and_then(|node| self.hit_port(node, r, world)) {
                self.flush_inspector(cx);
                let sources = self.wire_sources(&id, port);
                self.wire_preview = if !self.auto && port == Port::Output { self.preview_wire(&sources, world) } else { None };
                self.drag = Some(Drag::Wire { source: id, sources, start: pos, moved: false, end: world, left: port == Port::Input, port });
            } else if multi {
                let mut next = if whole { vec![] } else { self.selected.clone() };
                next.retain(|k| k != &id);
                if whole || event.modifiers.shift || next.len() == self.selected.len() {
                    next.push(id);
                }
                self.select(next, cx);
            } else {
                let can_drag = event.click_count == 1 && self.movable(&id);
                if whole || !self.selected.contains(&id) || (!can_drag && self.selected.len() > 1) {
                    self.select(vec![id.clone()], cx);
                }
                if event.click_count == 1 && !event.modifiers.alt {
                    self.card_press = Some((id.clone(), pos));
                    self.defer_node_reveal(pos.0, cx);
                }
                if event.click_count >= 2 {
                    self.open_card(id, window, cx);
                } else if can_drag {
                    let original =
                        self.selected.iter().filter(|k| self.movable(k)).filter_map(|k| Some((k.clone(), *self.boxes.get(k)?))).collect();
                    self.drag = Some(Drag::Move { start: pos, node: id, offset: None, original });
                } else if self.selected.len() == 1 && self.inspector.pending_reveal.is_none() {
                    self.bring_into_view();
                }
            }
        } else if self.can_edit_edges() && self.press_edge(lines, event, window, cx) {
            cx.stop_propagation();
        } else if event.button == MouseButton::Right || event.click_count >= 2 {
            self.select(vec![], cx);
            if self.read_only {
                self.panel = Some(Panel::Tools);
                self.sources.clear();
                self.anchor = Some(pos);
            } else {
                self.add_menu(vec![], Some(pos), cx);
                self.search_additions(window, cx);
                window.prevent_default();
            }
        } else {
            if !multi {
                self.select(vec![], cx);
            }
            self.drag = Some(Drag::Select { start: pos, end: None, dismiss_groups: dismiss_groups && !multi });
        }
        cx.notify();
    }

    pub(super) fn hit(&self, point: XY, with_head: bool) -> Option<String> {
        if let [id] = self.selected.as_slice()
            && let Some(hit) = self.node(id).and_then(|n| self.hit_card(n, point, with_head))
        {
            return Some(hit);
        }
        self.nodes.iter().rev().find_map(|node| self.hit_card(node, point, with_head))
    }

    // 自由排版拖线时，来源卡片在最上层，覆盖区域内不能连到它下方的节点
    fn wire_hit(&self, source: &str, point: XY) -> Option<String> {
        if !self.auto
            && let Some(hit) = self.node(source).and_then(|n| self.hit_card(n, point, true))
        {
            return Some(hit);
        }
        self.hit(point, true)
    }

    fn hit_card(&self, node: &Value, point: XY, with_head: bool) -> Option<String> {
        if node["upload"]["output"]["pending"] == true {
            return None;
        }
        let r = *self.boxes.get(key(node))?;
        let header = with_head
            && point.1 < r.y
            && point.0 >= r.x
            && point.0 <= r.x + r.w
            && point.1 >= r.y - self.header_height(node, r) / self.scale;
        (r.contains(point) || header || self.hit_port(node, r, point).is_some()).then(|| key(node).to_owned())
    }

    fn motion(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button.is_none() {
            self.cancel_drag(cx);
        }
        let pos = self.local(event.position);
        self.presence(Some(pos));
        self.scrub(event, cx);
        self.drag_to(pos, cx);
    }

    fn drag_to(&mut self, pos: XY, cx: &mut Context<Self>) {
        let world = self.world(pos.0, pos.1);
        let view = self.world_view();
        match &mut self.drag {
            None => return,
            Some(Drag::Pan { last, moved, .. }) => {
                let (dx, dy) = (pos.0 - last.0, pos.1 - last.1);
                if !*moved && dx.hypot(dy) <= 4. {
                    return;
                }
                self.camera.0 += dx;
                self.camera.1 += dy;
                *last = pos;
                *moved = true;
            }
            Some(Drag::Select { start, end, .. }) => {
                if end.is_none() && (pos.0 - start.0).hypot(pos.1 - start.1) <= 4. {
                    return;
                }
                *end = Some(pos);
            }
            Some(Drag::Wire { source, start, moved, end, left, .. }) => {
                if !*moved && (pos.0 - start.0).hypot(pos.1 - start.1) <= 4. {
                    return;
                }
                *moved = true;
                *end = world;
                if !self.auto
                    && let Some(r) = self.boxes.get(source)
                {
                    if world.0 < r.x {
                        *left = true;
                    } else if world.0 > r.x + r.w {
                        *left = false;
                    }
                }
            }
            Some(Drag::Frame(drag)) => drag.update(pos, self.scale, &mut self.frame_boxes, &mut self.boxes),
            Some(Drag::Size(resize)) => resize.update(pos, self.scale, &mut self.boxes),
            Some(Drag::Move { start, node, offset, original }) => {
                let (x, y) = (pos.0 - start.0, pos.1 - start.1);
                // 移动超过 4 个屏幕像素后才开始拖动，按下的节点负责吸附网格
                if offset.is_none() && x.hypot(y) <= 4. {
                    return;
                }
                let Some(base) = original.get(node) else { return };
                let align = |n: f32| if self.tools.snap { snap(n) } else { n.round() };
                let (mut dx, mut dy) = (align(base.x + x / self.scale) - base.x, align(base.y + y / self.scale) - base.y);
                if self.tools.snap {
                    let loose = Rect { x: base.x + x / self.scale, y: base.y + y / self.scale, ..*base };
                    let (across, down) = guides::pull(loose, &self.boxes, original, view, self.scale);
                    dx = across.map_or(dx, |gap| loose.x + gap - base.x);
                    dy = down.map_or(dy, |gap| loose.y + gap - base.y);
                }
                *offset = Some((dx, dy));
                self.card_press = None;
                self.inspector.pending_reveal = None;
                self.apply_drag_preview();
            }
        }
        cx.notify();
    }

    // 拖动途中指针位于检查器、小地图等浮层上时，画布收不到移动，由窗口转交
    fn drag_tracker(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture && event.pressed_button.is_some() && !hitbox.is_hovered(window) {
                        view.update(cx, |this, cx| this.drag_to(this.local(event.position), cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    fn wire_sources(&self, source: &str, port: Port) -> Vec<String> {
        if port == Port::Output && self.selected.iter().any(|id| id == source) {
            self.selected.iter().filter(|id| self.node(id).is_some_and(edit::can_feed)).cloned().collect()
        } else {
            vec![source.to_owned()]
        }
    }

    // 高亮与松手共享方向和环路检查，松手时以最新的协作数据为准
    fn wire_action(&self, source: &str, port: Port, target: &str) -> WireAction {
        if self.read_only || source == target {
            return WireAction::Refused;
        }
        let (Some(from), Some(to)) = (self.node(source), self.node(target)) else { return WireAction::Refused };
        if port == Port::Input && from["kind"] == "generation" {
            return if self.version_role(from, &edit::input(to)).is_some() { WireAction::Version } else { WireAction::Refused };
        }
        if port != Port::Input && to["kind"] == "draft" {
            if self.in_run(target) {
                return WireAction::Queued;
            }
            return if self.creates_cycle(source, target) { WireAction::Cycle } else { WireAction::Append };
        }
        if port != Port::Input && to["cut"].is_object() {
            return if self.can_cut(from) { WireAction::Cut } else { WireAction::Refused };
        }
        if !edit::can_feed(to) {
            return WireAction::Refused;
        }
        if from["kind"] == "draft" {
            if self.in_run(source) {
                return WireAction::Queued;
            }
            return if self.creates_cycle(target, source) { WireAction::Cycle } else { WireAction::Reverse };
        }
        if self.auto && port != Port::Input { WireAction::Continue } else { WireAction::Refused }
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.button == MouseButton::Right || (event.button == MouseButton::Middle && !matches!(self.drag, Some(Drag::Pan { .. }))) {
            return;
        }
        self.end_scrub(event, window, cx);
        let pos = self.local(event.position);
        // 松开前的移动事件可能被合并，按松手位置完成吸附、框选和连线
        self.drag_to(pos, cx);
        let world = self.world(pos.0, pos.1);
        match self.drag.take() {
            None => return,
            Some(Drag::Pan { moved, clear_on_click, dismiss_groups, .. }) => {
                if moved {
                    self.viewport_changed(cx);
                } else if clear_on_click {
                    if dismiss_groups {
                        self.dismiss_groups();
                    }
                    self.select(vec![], cx);
                }
            }
            Some(Drag::Select { start, end: Some(end), .. }) => {
                // 松手时将命中的节点按排版顺序追加到选区，最后一个是主选节点
                let rect = Rect::between(self.world(start.0, start.1), self.world(end.0, end.1));
                let hit = |id: &str| self.boxes.get(id).is_some_and(|r| r.overlaps(rect));
                let mut selected: Vec<_> = self.selected.iter().filter(|id| !hit(id)).cloned().collect();
                if self.auto {
                    let order = layout::placement_order(&self.nodes, &self.visible_nodes(), &self.frames);
                    selected.extend(order.into_iter().filter(|id| hit(id)));
                } else {
                    selected.extend(self.nodes.iter().map(key).filter(|id| hit(id)).map(str::to_owned));
                }
                self.select(selected, cx);
            }
            Some(Drag::Select { end: None, dismiss_groups, .. }) => {
                if dismiss_groups {
                    self.dismiss_groups();
                }
                if self.selected.is_empty()
                    && let Some(frame) = self.frame_under(world).map(str::to_owned)
                {
                    self.pick_frame(&frame, cx);
                }
            }
            Some(Drag::Wire { source, mut sources, moved, left, port, .. }) => {
                let inward = port == Port::Input;
                let version = inward && self.node(&source).is_some_and(|n| self.can_fork_version(n));
                let hit = moved.then(|| self.wire_hit(&source, world)).flatten();
                if let Some(id) = hit.as_deref().filter(|id| *id != source) {
                    let joined = matches!(
                        self.wire_action(&source, port, id),
                        WireAction::Version | WireAction::Reverse | WireAction::Append | WireAction::Cut | WireAction::Continue
                    );
                    self.return_wire(&source, port, world, joined.then_some(id), cx);
                }
                match hit.as_ref().map(|id| (id, self.wire_action(&source, port, id))) {
                    Some((target, WireAction::Version)) => {
                        if let Some(link) = self.node(target).map(edit::input) {
                            self.version_from(&source, link, cx);
                        }
                    }
                    Some((target, WireAction::Reverse)) => {
                        if let Some(link) = self.node(target).map(edit::input) {
                            self.connect(&[link], &source, window, cx);
                        }
                    }
                    Some((target, WireAction::Continue)) => {
                        if !sources.contains(target) {
                            sources.insert(0, target.clone());
                        }
                        self.continue_keys(sources, false, cx);
                    }
                    Some((target, WireAction::Cut)) => {
                        sources.retain(|id| id != target);
                        self.wire_to_cut(&sources, target, window, cx);
                    }
                    Some((target, WireAction::Append)) => {
                        // 多选追加时，其他来源各自判断环路，合法的输入按选中顺序一次保存
                        let mut skipped = false;
                        sources.retain(|id| {
                            if id == target {
                                return false;
                            }
                            let cycle = id != &source && self.creates_cycle(id, target);
                            skipped |= cycle;
                            !cycle
                        });
                        if skipped {
                            toast::error(cx, t("canvas.wire.skippedLoops"));
                        }
                        let links: Vec<_> = sources.iter().filter_map(|id| self.node(id).map(edit::input)).collect();
                        self.connect(&links, target, window, cx);
                    }
                    Some((_, WireAction::Cycle)) => toast::error(cx, t("canvas.wire.loop")),
                    Some((_, WireAction::Queued)) => toast::error(cx, t("canvas.run.locked")),
                    Some((id, WireAction::Refused)) if id == &source => {}
                    Some((_, WireAction::Refused)) if !self.auto => toast::error(cx, t("canvas.wire.refused")),
                    _ if inward => {
                        if self.owner()
                            && (version || self.node(&source).is_some_and(|n| n["kind"] == "draft" && self.accepts_inputs(n)))
                            && let Some(rect) = self.boxes.get(&source)
                        {
                            let point = if moved { world } else { (rect.x - 160., rect.y + rect.h / 2.) };
                            self.select(vec![source], cx);
                            if version {
                                self.open_inputs(true, window, cx);
                                self.wire_drop = (!self.auto).then_some(edit::Landing { point, left });
                            } else {
                                self.feed_menu(edit::Landing { point, left: left || !moved }, (!moved).then_some(pos), cx);
                            }
                        } else {
                            toast::error(cx, t(if self.owner() { "canvas.wire.refused" } else { "canvas.share.ownerOnly" }));
                        }
                    }
                    _ if self.auto || !moved => {
                        self.branch_menu(sources, pos, port == Port::First, None, cx);
                    }
                    _ => {
                        self.add_menu(sources, Some(pos), cx);
                        self.wire_drop = Some(edit::Landing { point: world, left });
                        if let Some(preview) = &mut self.wire_preview {
                            preview.landing = edit::Landing { point: world, left };
                        }
                    }
                }
            }
            Some(Drag::Move { node, offset: None, .. }) => {
                if self.selected.len() > 1 && self.selected.contains(&node) {
                    self.select(vec![node], cx);
                    self.defer_node_reveal(pos.0, cx);
                }
                if self.selected.len() == 1 && self.inspector.pending_reveal.is_none() {
                    self.bring_into_view();
                }
            }
            Some(Drag::Move { offset: Some(shift), original, .. }) if event.modifiers.alt => {
                self.relayout();
                if shift != (0., 0.) {
                    self.duplicate(Some((shift, &original)), cx);
                }
            }
            Some(Drag::Move { original, .. }) => self.finish_node_move(original, cx),
            Some(Drag::Frame(drag)) => drag.finish(self, cx),
            Some(Drag::Size(resize)) => self.finish_resize(resize, cx),
        }
        if self.refresh_pending {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn backdrop(&self, p: Palette, lines: Rc<Vec<edges::Line>>) -> impl IntoElement {
        let pan = self.camera;
        let mut step = 15. * self.scale;
        while step < 12. {
            step *= 2.;
        }
        while step > 24. {
            step /= 2.;
        }
        let color = if p.dark { rgba(0xFFFFFF0D) } else { rgba(0x0000000D) };
        let dots = Dots { step, size: 3., round: false, color };
        let measure = self.bounds.clone();
        canvas(
            move |bounds, _, _| measure.set(bounds),
            move |bounds, _, window, _| {
                dots.paint(bounds, (pan.0 + 1.5, pan.1 + 1.5), window);
                for line in lines.iter() {
                    line.paint(bounds.origin, p, window);
                }
            },
        )
        .absolute()
        .size_full()
    }

    /// 拖线悬在节点上时的判定，与松手时的处理一致
    fn aim(&self, hit: Option<&str>, cx: &App) -> Option<edges::Aim> {
        let Some(Drag::Wire { source, port, end, .. }) = &self.drag else { return None };
        let id = hit.filter(|id| *id != source)?;
        let verdict = match self.wire_action(source, *port, id) {
            WireAction::Refused if self.auto => return None,
            WireAction::Refused => Err(t("desktop.canvas.wire.unsupported")),
            WireAction::Cycle => Err(t("canvas.wire.loop")),
            WireAction::Queued => Err(t("canvas.run.locked")),
            WireAction::Append => self.wire_role(source, id, cx),
            WireAction::Reverse => self.wire_role(id, source, cx),
            WireAction::Cut => Ok(t("desktop.canvas.wire.timeline")),
            WireAction::Version => Ok(t("canvas.plus.newSource")),
            WireAction::Continue => Ok(t("canvas.plus.continue")),
        };
        Some(edges::Aim { id: id.to_owned(), snapped: self.aim_snaps(source, *port, id, *end), verdict })
    }

    /// 拖线时指针处的光点。经过空白处时为加号，右侧说明松手后的结果
    fn wire_cursor(&self, over: bool, p: Palette) -> Option<AnyElement> {
        let (at, source, port) = match &self.drag {
            Some(Drag::Wire { source, end, port, moved: true, .. }) => (*end, source, *port),
            _ => {
                let drop = self.wire_drop?;
                match self.panel {
                    Some(Panel::Feed) => (drop.point, self.selected.first()?, Port::Input),
                    Some(Panel::Add) => (drop.point, self.sources.last()?, Port::Output),
                    _ => return None,
                }
            }
        };
        let (x, y) = self.screen(at.0, at.1);
        let spot = |side: f32| {
            div()
                .absolute()
                .left(px(x - side / 2.))
                .top(px(y - side / 2.))
                .size(px(side))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
        };
        if over {
            return Some(spot(24.).bg(p.accent.opacity(0.13)).into_any_element());
        }
        let hint = ports::port_hint(self.node(source)?, port);
        Some(
            spot(22.)
                .bg(p.surface)
                .border_1()
                .border_color(p.accent)
                .child(icon("plus", 16, p.accent))
                .when(self.drag.is_some(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .left(px(42.))
                            .top(px(0.))
                            .whitespace_nowrap()
                            .t_small()
                            .line_height(px(20.))
                            .text_color(p.secondary)
                            .child(hint),
                    )
                })
                .into_any_element(),
        )
    }

    /// 节点连同投影完全被剪辑台挡住
    fn under_cut(&self, node: &Value, window: &Window) -> bool {
        /// 剪辑台的边距、圆角与节点投影之和
        const EDGE: f32 = 60.;

        let Some(rect) = self.boxes.get(key(node)).filter(|_| self.cut.covers()) else { return false };
        let origin = self.bounds.get().origin;
        let view = window.viewport_size();
        let (x, y) = self.screen(rect.x, rect.y);
        let (left, top) = (x + f32::from(origin.x), y + f32::from(origin.y));

        left >= EDGE
            && top - self.header_height(node, *rect) >= EDGE
            && left + rect.w * self.scale <= f32::from(view.width) - EDGE
            && top + rect.h * self.scale <= f32::from(view.height) - EDGE
    }

    pub(super) fn surface(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let hit = match &self.drag {
            Some(Drag::Wire { source, moved: true, end, .. }) => self.wire_hit(source, *end),
            _ => None,
        };
        let preview = self.placed_wire_preview();
        let aim = self.aim(hit.as_deref(), cx);
        self.lean_card(aim.as_ref(), window, cx);
        self.settle_wire(window);
        let target = aim.as_ref().map(|aim| (aim.id.as_str(), aim.verdict.is_ok()));
        let (lines, labels) = self.edges(preview.map(|(rect, _)| rect), aim.as_ref(), p, cx);
        let lines = Rc::new(lines);
        let hover_lines = lines.clone();
        let mut stage = div()
            .id("board-surface")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.board())
            .when(self.space || self.hand, |d| d.cursor(CursorStyle::OpenHand))
            .when(self.moving_cards() || matches!(self.drag, Some(Drag::Pan { .. })), |d| d.cursor(CursorStyle::ClosedHand))
            .when(matches!(self.drag, Some(Drag::Wire { .. })), |d| {
                d.cursor(if matches!(target, Some((_, false))) { CursorStyle::OperationNotAllowed } else { CursorStyle::Arrow })
            })
            .capture_any_mouse_down(cx.listener(|this, e, window, cx| this.capture_card_click(e, window, cx)))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !*over {
                    this.presence(None);
                    this.leave_edge(cx);
                }
            }))
            .on_mouse_move(cx.listener(move |this, e, _, cx| {
                this.motion(e, cx);
                if e.pressed_button.is_none() && this.can_edit_edges() {
                    this.hover_edge(&hover_lines, this.local(e.position), cx);
                } else {
                    this.leave_edge(cx);
                }
            }))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.zoom(this.local(event.position), this.scale * (1. + event.delta), cx);
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let pos = this.local(event.position);
                let delta = event.delta.pixel_delta(window.line_height());
                if event.modifiers.control || event.modifiers.platform {
                    let steps = if let ScrollDelta::Lines(lines) = event.delta { lines.y * 0.05 } else { f32::from(delta.y) * 0.002 };
                    let factor = if cfg!(target_os = "macos") && event.modifiers.control { 10. } else { 1. };
                    this.zoom(pos, this.scale * (steps * factor).exp2(), cx);
                } else {
                    let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                    if event.modifiers.shift && dx == 0. {
                        this.camera.0 += dy;
                    } else {
                        this.camera.0 += dx;
                        this.camera.1 += dy;
                    }
                    this.viewport_changed(cx);
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            .child(self.backdrop(p, lines.clone()))
            .when(self.drag.is_some(), |stage| stage.child(self.drag_tracker(cx)));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            let lines = lines.clone();
            stage = stage
                .on_mouse_down(button, cx.listener(move |this, e, window, cx| this.press(e, &lines, window, cx)))
                .on_mouse_up(button, cx.listener(|this, e, window, cx| this.release(e, window, cx)))
                .on_mouse_up_out(
                    button,
                    cx.listener(|this, e: &MouseUpEvent, window, cx| {
                        // 在侧栏、工具栏或画布外松手时，不能连接到被遮住的节点
                        if e.button == MouseButton::Left && matches!(this.drag, Some(Drag::Wire { .. })) {
                            this.cancel_drag(cx);
                        } else {
                            this.release(e, window, cx);
                        }
                    }),
                );
        }
        let leaving = self.leaving_frames();
        for frame in &self.frames {
            stage = stage.children(self.frame_backdrop(frame, leaving.contains(key(frame)), p));
        }
        let mut tags: HashMap<&str, Vec<&Value>> = HashMap::new();
        for group in &self.groups {
            for id in array(&group["members"]).iter().filter_map(Value::as_str) {
                tags.entry(id).or_default().push(group);
            }
        }
        let mut counts = HashMap::new();
        let membership = self.pending_membership();
        let mut lifted = Vec::new();
        let mut selected_card = None;
        for n in &self.nodes {
            let id = key(n);
            let moving = match &self.drag {
                Some(Drag::Move { offset: Some(_), original, .. }) => original.contains_key(id),
                Some(Drag::Frame(frame)) => frame.moving_node(id),
                _ => false,
            };
            let drop = target.filter(|(key, _)| *key == id).map(|(_, valid)| valid);
            if !self.studio.covers(id)
                && !self.under_cut(n, window)
                && let Some(card) = self.card(n, tags.get(id).map_or(&[], Vec::as_slice), drop, moving, p, cx)
            {
                if moving || matches!(&self.drag, Some(Drag::Wire { source, moved: true, .. }) if !self.auto && source == id) {
                    lifted.push(card);
                } else if self.selected == [id] {
                    selected_card = Some(card);
                } else {
                    stage = stage.child(card);
                }
            }
            if let Some(id) = manage::member_frame(n, &membership) {
                *counts.entry(id).or_default() += 1;
            }
        }
        stage = stage.children(selected_card).children(self.upload_cards(p, cx)).children(labels);
        for frame in &self.frames {
            stage = stage.children(self.frame_surface(frame, counts.get(key(frame)).copied().unwrap_or(0), p, cx));
        }
        stage = stage.children(lifted);
        if let Some((rect, glyph)) = preview {
            stage = stage.child(self.wire_card(rect, glyph, p));
        }
        stage = stage.children(self.guides(p)).children(self.wire_cursor(target.is_some(), p));
        if let Some(Drag::Select { start, end: Some(end), .. }) = self.drag {
            let area = Rect::between(start, end);
            stage = stage.child(
                div()
                    .absolute()
                    .left(px(area.x))
                    .top(px(area.y))
                    .w(px(area.w))
                    .h(px(area.h))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.accent)
                    .bg(p.accent.opacity(0.08)),
            );
        }
        stage.into_any_element()
    }
}
