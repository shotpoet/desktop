//! 视口、节点、连接端口与画框。鼠标位置统一换算成画布坐标再做命中测试

mod ports;
mod preview;

pub(super) use ports::Port;
pub(super) use preview::WirePreview;

use super::*;
use std::time::Instant;

enum WireAction {
    Version,
    Reverse,
    Append,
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
        .hover(|d| d.bg(p.surface_hover))
        .child(icon(glyph, 18, if on { p.accent } else { p.primary }))
        .tooltip(ui::tooltip::text(label))
}

fn cover(glyph: &str, label: &str, p: Palette) -> Div {
    div()
        .size_full()
        .v_flex()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .t_caption()
        .text_color(p.tertiary)
        .child(icon(glyph, 28, p.tertiary))
        .child(t(label))
}

impl Canvas {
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
            _ => {}
        }
    }

    pub(super) fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(drag) = self.drag.take() else { return false };
        self.card_press = None;
        self.inspector.pending_reveal = None;
        match drag {
            Drag::Move { .. } | Drag::Frame(_) => self.relayout(),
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
            if event.button == MouseButton::Right {
                if !self.selected.contains(&id) {
                    self.select(vec![id], cx);
                }
                self.panel = Some(Panel::Selection);
                self.anchor = Some(pos);
            } else if let Some(port) = self.node(&id).and_then(|node| self.hit_port(node, r, world)) {
                self.flush_inspector(cx);
                let sources = self.wire_sources(&id, port);
                self.wire_preview = if !self.auto && port == Port::Output { self.preview_wire(&sources, world, cx) } else { None };
                self.drag = Some(Drag::Wire { source: id, sources, start: pos, moved: false, end: world, left: port == Port::Input, port });
            } else if multi {
                let mut next = self.selected.clone();
                next.retain(|k| k != &id);
                if event.modifiers.shift || next.len() == self.selected.len() {
                    next.push(id);
                }
                self.select(next, cx);
            } else {
                let can_drag = event.click_count == 1 && self.movable(&id);
                if !self.selected.contains(&id) || (!can_drag && self.selected.len() > 1) {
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
                self.panel = Some(Panel::Add);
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

    pub(super) fn card_header(&self, node: &Value, r: Rect) -> bool {
        r.w * self.scale > 52.
            && node["frame"].as_str().and_then(|id| self.frame_boxes.get(id)).is_none_or(|frame| (r.y - frame.y) * self.scale >= HEAD)
    }

    pub(super) fn hit(&self, point: XY, with_head: bool) -> Option<String> {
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
            && point.1 >= r.y - HEAD / self.scale
            && point.0 >= r.x
            && point.0 <= r.x + r.w
            && self.card_header(node, r);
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
            Some(Drag::Move { start, node, offset, original }) => {
                let (x, y) = (pos.0 - start.0, pos.1 - start.1);
                // 移动超过 4 个屏幕像素后才开始拖动，按下的节点负责吸附网格
                if offset.is_none() && x.hypot(y) <= 4. {
                    return;
                }
                let Some(base) = original.get(node) else { return };
                let (dx, dy) = (snap(base.x + x / self.scale) - base.x, snap(base.y + y / self.scale) - base.y);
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
            }
            Some(Drag::Wire { source, mut sources, start, moved, left, port, .. }) => {
                let inward = port == Port::Input;
                let version = inward && self.node(&source).is_some_and(|n| self.can_fork_version(n));
                let moved = moved || (start.0 - pos.0).hypot(start.1 - pos.1) > 4.;
                let hit = moved.then(|| self.wire_hit(&source, world)).flatten();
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
                    Some((id, WireAction::Refused)) if !self.auto => {
                        if id != &source {
                            toast::error(cx, t("canvas.wire.refused"));
                        }
                    }
                    _ if inward => {
                        if self.owner()
                            && (version || self.node(&source).is_some_and(|n| n["kind"] == "draft" && self.accepts_inputs(n)))
                            && let Some(rect) = self.boxes.get(&source)
                        {
                            let point = if moved { world } else { (rect.x - 160., rect.y + rect.h / 2.) };
                            self.select(vec![source], cx);
                            self.open_inputs(version, window, cx);
                            self.wire_drop = (!self.auto).then_some(edit::Landing { point, left });
                        } else {
                            toast::error(cx, t(if self.owner() { "canvas.wire.refused" } else { "canvas.share.ownerOnly" }));
                        }
                    }
                    _ if self.auto || !moved => {
                        self.continue_keys(sources, port == Port::First, cx);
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
            Some(Drag::Frame(mut drag)) => {
                drag.update(pos, self.scale, &mut self.frame_boxes, &mut self.boxes);
                drag.finish(self, cx);
            }
        }
        if self.refresh_pending {
            self.refresh(cx);
        }
        cx.notify();
    }

    fn backdrop(&self, p: Palette, lines: Rc<Vec<edges::Line>>) -> impl IntoElement {
        let pan = self.camera;
        let mut step = 24. * self.scale;
        while step < 14. {
            step *= 2.;
        }
        while step > 32. {
            step /= 2.;
        }
        let measure = self.bounds.clone();
        canvas(
            move |bounds, _, _| measure.set(bounds),
            move |bounds, _, window, _| {
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                let at = |x, y| bounds.origin + point(px(x), px(y));
                let mut y = pan.1.rem_euclid(step);
                while y < h {
                    let mut x = pan.0.rem_euclid(step);
                    while x < w {
                        window.paint_quad(fill(Bounds::new(at(x, y), size(px(1.8), px(1.8))), p.alpha2).corner_radii(px(1.)));
                        x += step;
                    }
                    y += step;
                }
                for line in lines.iter() {
                    line.paint(bounds.origin, p, window);
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn card(&self, n: &Value, groups: &[&Value], drop_target: bool, moving: bool, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let id = key(n);
        let r = self.boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let (w, h) = (r.w * self.scale, r.h * self.scale);
        if x + w < 0. || y + h < 0. || x > self.size.0 || y > self.size.1 + HEAD {
            return None;
        }
        let selected = self.selected.iter().any(|s| s == id);
        let marked = matches!(self.drag, Some(Drag::Select { start, end: Some(end), .. })
            if Rect::between(start, end).overlaps(Rect {x, y, w, h}) && n["upload"]["output"]["pending"] != true);
        let media = media(n);
        let out = output(n);
        let glyph = match media {
            "text" => "text",
            "script" => "agent-script",
            "tool" if n["cut"].is_object() => "agent-editing",
            "tool" => "cube",
            "video" => "type-video",
            "audio" => "music",
            _ => "type-image",
        };
        let fit = if n["cut"].is_object() { ObjectFit::Cover } else { ObjectFit::Contain };
        let content = if matches!(media, "text" | "script") {
            self.text_face(n, h, selected, p, cx)
        } else if n["scene"].is_object()
            && let Some(image) = self.director_thumbnail(n)
        {
            img(image).object_fit(ObjectFit::Contain).size_full().into_any_element()
        } else if let Some(image) = preview(n).and_then(|path| self.store.read(cx).image(path)) {
            img(image).object_fit(fit).size_full().into_any_element()
        } else if let Some(image) = self.imports.preview(id) {
            img(image).object_fit(fit).size_full().into_any_element()
        } else if let Some(poster) = self.video_posters.get(n) {
            img(poster.image.clone()).object_fit(fit).size_full().into_any_element()
        } else if out["status"] == "failed" && out["error"] == "Cancelled by the user" {
            cover("close", "errors.agent.assetCancelled", p).into_any_element()
        } else if out["status"] == "failed" {
            cover("retry", "canvas.list.status.failed", p).into_any_element()
        } else if matches!(out["status"].as_str(), Some("pending" | "running" | "queued")) {
            cover("progress-ring", self.generation_stage(n, out), p).into_any_element()
        } else {
            let text = prompt(n);
            if n["kind"] == "draft" && (w < 90. || h < 68.) && text.trim().is_empty() {
                let width = if self.card_ports(n) { w - 20. } else { w };
                let side = (width.min(h) * 0.65).clamp(4., 28.) as u32;
                div().size_full().flex().items_center().justify_center().child(icon(glyph, side, p.tertiary)).into_any_element()
            } else if text.is_empty() {
                cover(
                    glyph,
                    match media {
                        "tool" if n["cut"].is_object() => "canvas.labels.cut",
                        "audio" => "common.audio",
                        "video" if out["status"] == "succeeded" => "common.video",
                        _ => "canvas.node.waiting",
                    },
                    p,
                )
                .into_any_element()
            } else if !selected
                && !marked
                && !moving
                && !drop_target
                && (!self.auto || !self.card_ports(n))
                && w <= 52.
                && w.min(h) >= 12.
                && self.scale < 0.15
                && n["kind"] == "draft"
                && n["bypass"] != true
            {
                return Some(preview::draft(Rect { x, y, w, h }, text, self.scale, self.card_ports(n), self.auto, p));
            } else {
                div()
                    .size_full()
                    .p(px(24. * self.scale))
                    .text_size(px((16. * self.scale).max(5.)))
                    .line_height(px((24. * self.scale).max(7.)))
                    .text_color(if n["kind"] == "draft" { p.secondary } else { p.primary })
                    .child(text)
                    .into_any_element()
            }
        };
        let mut el = div()
            .id(SharedString::from(format!("node-{id}")))
            .group("canvas-card")
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(h))
            .when(!self.auto && !self.read_only, |d| d.cursor(if moving { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }))
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px((14. * self.scale).clamp(5., 16.)))
                    .overflow_hidden()
                    .bg(p.surface)
                    .shadow(p.tile())
                    .border_2()
                    .border_color(if selected || marked || drop_target { p.accent } else { p.border })
                    .when(n["bypass"] == true, |d| d.opacity(0.45))
                    .child(content)
                    .children(self.node_playback(n, (w, h), selected, p, cx))
                    .children(self.result_pager(n, (w, h), p, cx))
                    .children(self.stale_badge(n, (w, h), selected, p, cx)),
            );
        if self.card_header(n, *r) {
            let count = array(&n["versions"]).len();
            el = el.child(
                div()
                    .absolute()
                    .top(px(-HEAD))
                    .w_full()
                    .h(px(HEAD))
                    .h_flex()
                    .gap(px(6.))
                    .items_center()
                    .text_color(if selected { p.accent } else { p.secondary })
                    .t_caption_strong()
                    .child(icon(glyph, 14, if selected { p.accent } else { p.tertiary }))
                    .child(div().flex_1().min_w_0().h_flex().child(self.node_name(n, w, p, cx)))
                    .when(!groups.is_empty() && w >= 88., |head| {
                        let room = w - if count > 1 { 92. } else { 66. };
                        head.child(self.group_tags(groups, room, p, cx))
                    })
                    .when(count > 1, |d| d.child(format!("×{count}")))
                    .when(n["bypass"] == true, |d| d.child(t("canvas.node.bypassed"))),
            );
        }
        if self.card_ports(n) {
            el = el.children(self.draw_ports(n, w, h, selected, p));
        }
        Some(el.into_any_element())
    }

    pub(super) fn surface(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let hit = match &self.drag {
            Some(Drag::Wire { source, moved: true, end, .. }) => self.wire_hit(source, *end),
            _ => None,
        };
        let preview = self.placed_wire_preview(hit.is_none());
        let (lines, labels) = self.edges(preview.map(|(rect, _)| rect), p, cx);
        let lines = Rc::new(lines);
        let hover_lines = lines.clone();
        let mut stage = div()
            .id("board-surface")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .when(self.space || self.hand, |d| d.cursor(CursorStyle::OpenHand))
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
        stage = stage.children(labels);
        let mut tags: HashMap<&str, Vec<&Value>> = HashMap::new();
        for group in &self.groups {
            for id in array(&group["members"]).iter().filter_map(Value::as_str) {
                tags.entry(id).or_default().push(group);
            }
        }
        let mut counts = HashMap::new();
        let membership = self.pending_membership();
        let target = match &self.drag {
            Some(Drag::Wire { source, port, .. }) => hit
                .filter(|id| !matches!(self.wire_action(source, *port, id), WireAction::Cycle | WireAction::Queued | WireAction::Refused)),
            _ => None,
        };
        let mut lifted = Vec::new();
        for n in &self.nodes {
            let id = key(n);
            let moving = match &self.drag {
                Some(Drag::Move { offset: Some(_), original, .. }) => original.contains_key(id),
                Some(Drag::Frame(frame)) => frame.moving_node(id),
                _ => false,
            };
            if let Some(card) = self.card(n, tags.get(id).map_or(&[], Vec::as_slice), target.as_deref() == Some(id), moving, p, cx) {
                if moving || matches!(&self.drag, Some(Drag::Wire { source, moved: true, .. }) if !self.auto && source == id) {
                    lifted.push(card);
                } else {
                    stage = stage.child(card);
                }
            }
            if let Some(id) = manage::member_frame(n, &membership) {
                *counts.entry(id).or_default() += 1;
            }
        }
        stage = stage.children(self.upload_cards(p, cx));
        for frame in &self.frames {
            stage = stage.children(self.frame_surface(frame, counts.get(key(frame)).copied().unwrap_or(0), p, cx));
        }
        stage = stage.children(lifted);
        if let Some((rect, glyph)) = preview {
            stage = stage.child(self.wire_card(rect, glyph, p));
        }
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
