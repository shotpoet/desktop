//! 视口、节点、连接端口与画框。鼠标位置统一换算成画布坐标再做命中测试

mod ports;
mod preview;

pub(super) use ports::Port;

use super::*;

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
    fn movable(&self, id: &str) -> bool {
        !self.read_only && !self.auto && self.node(id).is_some_and(|n| !self.locked(n) && n["upload"]["output"]["pending"] != true)
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.inspector.pending_reveal = None;
        self.panel = None;
        self.anchor = None;
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        let multi = event.modifiers.shift || event.modifiers.platform || event.modifiers.control;
        if event.button == MouseButton::Middle || ((self.space || self.hand) && event.button == MouseButton::Left) {
            self.drag = Some(Drag::Pan { start: pos, origin: self.camera });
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
                self.drag = Some(Drag::Wire { source: id, start: pos, end: world, left: port == Port::Input, port });
            } else if multi {
                let mut next = self.selected.clone();
                if next.contains(&id) {
                    next.retain(|k| k != &id);
                } else {
                    next.push(id);
                }
                self.select(next, cx);
            } else {
                let can_drag = event.click_count == 1 && self.movable(&id);
                if !self.selected.contains(&id) || (!can_drag && self.selected.len() > 1) {
                    self.select(vec![id.clone()], cx);
                }
                if event.click_count == 1 && !event.modifiers.alt {
                    self.defer_node_reveal(pos.0, cx);
                }
                if event.click_count >= 2 && self.node(&id).is_some_and(|n| n["kind"] == "tool") {
                    self.open_director(id, cx);
                } else if event.click_count >= 2 && self.node(&id).is_some_and(|n| matches!(media(n), "text" | "script")) {
                    window.prevent_default();
                    self.focus_inspector(window, cx);
                } else if event.click_count >= 2
                    && let Some(node) = self.node(&id)
                    && !output(node).is_null()
                {
                    self.view_media(id, cx);
                } else if event.click_count >= 2 {
                    self.focus_inspector(window, cx);
                } else if can_drag {
                    let original =
                        self.selected.iter().filter(|k| self.movable(k)).filter_map(|k| Some((k.clone(), *self.boxes.get(k)?))).collect();
                    self.drag = Some(Drag::Move { start: pos, node: id, offset: None, original });
                } else if self.selected.len() == 1 && self.inspector.pending_reveal.is_none() {
                    self.bring_into_view();
                }
            }
        } else if event.button == MouseButton::Right || event.click_count >= 2 {
            self.select(vec![], cx);
            if self.read_only {
                self.panel = Some(Panel::Add);
                self.sources.clear();
                self.anchor = Some(pos);
            } else {
                self.add_menu(vec![], Some(pos), cx);
            }
        } else {
            let keep = if multi { self.selected.clone() } else { vec![] };
            self.select(keep.clone(), cx);
            self.drag = Some(Drag::Select { start: world, end: world, keep });
        }
        cx.notify();
    }

    pub(super) fn card_header(&self, node: &Value, r: Rect) -> bool {
        r.w * self.scale > 52.
            && node["frame"].as_str().and_then(|id| self.frame_boxes.get(id)).is_none_or(|frame| (r.y - frame.y) * self.scale >= HEAD)
    }

    pub(super) fn hit(&self, point: XY, with_head: bool) -> Option<String> {
        self.nodes.iter().rev().find_map(|node| {
            let r = *self.boxes.get(key(node))?;
            let header = with_head
                && point.1 < r.y
                && point.1 >= r.y - HEAD / self.scale
                && point.0 >= r.x
                && point.0 <= r.x + r.w
                && self.card_header(node, r);
            (r.contains(point) || header || self.hit_port(node, r, point).is_some()).then(|| key(node).to_owned())
        })
    }

    fn motion(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        self.presence(Some(pos));
        self.scrub(event, cx);
        match &mut self.drag {
            None => return,
            Some(Drag::Pan { start, origin }) => self.camera = (origin.0 + pos.0 - start.0, origin.1 + pos.1 - start.1),
            Some(Drag::Select { start, end, keep }) => {
                *end = world;
                let rect = Rect::between(*start, world);
                self.selected = keep.clone();
                self.selected.extend(
                    self.nodes
                        .iter()
                        .filter(|n| self.boxes.get(key(n)).is_some_and(|r| r.overlaps(rect)) && !keep.iter().any(|id| id == key(n)))
                        .map(|n| key(n).to_owned()),
                );
            }
            Some(Drag::Wire { source, end, left, .. }) => {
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
                self.inspector.pending_reveal = None;
                for (id, r) in original {
                    self.boxes.insert(id.clone(), Rect { x: r.x + dx, y: r.y + dy, ..*r });
                }
            }
        }
        cx.notify();
    }

    fn wire_target(&self, source: &str, port: Port, point: XY) -> Option<String> {
        let id = self.hit(point, false).filter(|id| id != source)?;
        if self.auto {
            let node = self.node(&id)?;
            if port == Port::Input {
                self.version_role(self.node(source)?, &edit::input(node))?;
            } else if !edit::can_feed(node) {
                return None;
            }
        }
        Some(id)
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.end_scrub(event, window, cx);
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        match self.drag.take() {
            None => return,
            Some(Drag::Pan { .. }) => self.viewport_changed(cx),
            Some(Drag::Select { .. }) => {}
            Some(Drag::Wire { source, start, left, port, .. }) => {
                let inward = port == Port::Input;
                let moved = (start.0 - pos.0).hypot(start.1 - pos.1) > 4.;
                let target = if moved { self.wire_target(&source, port, world) } else { None };
                let mut sources = if port == Port::Output && self.selected.contains(&source) { self.selected.clone() } else { vec![] };
                sources.retain(|id| id != &source && self.node(id).is_some_and(edit::can_feed));
                sources.push(source.clone());
                if let Some(target) = target {
                    let reverse = self.node(&source).is_some_and(|n| n["kind"] == "draft")
                        && !self.node(&target).is_some_and(|n| n["kind"] == "draft");
                    if inward && self.auto {
                        if let Some(link) = self.node(&target).map(edit::input) {
                            self.version_from(&source, link, cx);
                        }
                    } else if inward || reverse {
                        if let Some(link) = self.node(&target).map(edit::input) {
                            self.connect(&[link], &source, window, cx);
                        }
                    } else if self.auto && self.node(&target).is_some_and(|n| n["kind"] != "draft") {
                        if !sources.contains(&target) {
                            sources.insert(0, target);
                        }
                        self.continue_keys(sources, false, cx);
                    } else {
                        let links: Vec<_> =
                            sources.iter().filter(|id| **id != target).filter_map(|id| self.node(id).map(edit::input)).collect();
                        self.connect(&links, &target, window, cx);
                    }
                } else if inward {
                    if self.owner()
                        && self.node(&source).is_some_and(|n| if self.auto { self.can_fork_version(n) } else { self.accepts_inputs(n) })
                        && let Some(rect) = self.boxes.get(&source)
                    {
                        let point = if moved { world } else { (rect.x - 160., rect.y + rect.h / 2.) };
                        self.select(vec![source], cx);
                        self.open_inputs(self.auto, window, cx);
                        self.wire_drop = (!self.auto).then_some(edit::Landing { point, left });
                    } else {
                        toast::error(cx, t(if self.owner() { "canvas.wire.refused" } else { "canvas.share.ownerOnly" }));
                    }
                } else if self.auto || !moved {
                    self.continue_keys(sources, port == Port::First, cx);
                } else {
                    self.add_menu(sources, Some(pos), cx);
                    self.wire_drop = Some(edit::Landing { point: world, left });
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

    fn backdrop(&self, p: Palette, lines: Vec<edges::Line>) -> impl IntoElement {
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
                for line in lines {
                    line.paint(bounds.origin, p, window);
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn card(&self, n: &Value, groups: &[&Value], drop_target: bool, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let id = key(n);
        let r = self.boxes.get(id)?;
        let (x, y) = self.screen(r.x, r.y);
        let (w, h) = (r.w * self.scale, r.h * self.scale);
        if x + w < 0. || y + h < 0. || x > self.size.0 || y > self.size.1 + HEAD {
            return None;
        }
        let selected = self.selected.iter().any(|s| s == id);
        let media = media(n);
        let out = output(n);
        let glyph = match media {
            "text" => "text",
            "script" => "agent-script",
            "tool" => "cube",
            "video" => "type-video",
            "audio" => "music",
            _ => "type-image",
        };
        let content = if matches!(media, "text" | "script") {
            self.text_face(n, h, selected, p, cx)
        } else if media == "tool"
            && let Some(image) = self.director_thumbnail(n)
        {
            img(image).object_fit(ObjectFit::Contain).size_full().into_any_element()
        } else if let Some(image) = preview(n).and_then(|path| self.store.read(cx).image(path)) {
            img(image).object_fit(ObjectFit::Contain).size_full().into_any_element()
        } else if let Some(poster) = self.video_posters.get(n) {
            img(poster.image.clone()).object_fit(ObjectFit::Contain).size_full().into_any_element()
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
                        "audio" => "common.audio",
                        "video" if out["status"] == "succeeded" => "common.video",
                        _ => "canvas.node.waiting",
                    },
                    p,
                )
                .into_any_element()
            } else if !selected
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
            .when(!self.auto, |d| d.cursor(CursorStyle::OpenHand))
            .child(
                div()
                    .relative()
                    .size_full()
                    .rounded(px((14. * self.scale).clamp(5., 16.)))
                    .overflow_hidden()
                    .bg(p.surface)
                    .shadow(p.tile())
                    .border_2()
                    .border_color(if selected || drop_target { p.accent } else { p.border })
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

    fn view_media(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(n) = self.node(&id) else {
            return;
        };
        if self.owner() && output(n)["video"].is_string() {
            self.show_extractor(id, false, cx);
            return;
        }
        self.preview_results(&id, cx);
    }

    pub(super) fn surface(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (lines, labels) = self.edges(p, cx);
        let mut stage = div()
            .id("board-surface")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(p.background)
            .when(self.space || self.hand, |d| d.cursor(CursorStyle::OpenHand))
            .on_hover(cx.listener(|this, over: &bool, _, _| {
                if !*over {
                    this.presence(None);
                }
            }))
            .on_mouse_move(cx.listener(|this, e, _, cx| this.motion(e, cx)))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.zoom(this.local(event.position), this.scale * (1. + event.delta), cx);
                cx.stop_propagation();
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let pos = this.local(event.position);
                let delta = event.delta.pixel_delta(window.line_height());
                if event.modifiers.control || event.modifiers.platform || matches!(event.delta, ScrollDelta::Lines(_)) {
                    this.zoom(pos, this.scale * (f32::from(delta.y) * 0.006).exp(), cx);
                } else {
                    this.camera.0 += f32::from(delta.x);
                    this.camera.1 += f32::from(delta.y);
                    this.viewport_changed(cx);
                }
                cx.stop_propagation();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| this.drop_files(paths, window, cx)))
            .child(self.backdrop(p, lines));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            stage = stage
                .on_mouse_down(button, cx.listener(|this, e, window, cx| this.press(e, window, cx)))
                .on_mouse_up(button, cx.listener(|this, e, window, cx| this.release(e, window, cx)))
                .on_mouse_up_out(button, cx.listener(|this, e, window, cx| this.release(e, window, cx)));
        }
        for frame in &self.frames {
            stage = stage.children(self.frame_backdrop(frame, p));
        }
        stage = stage.children(labels);
        let mut tags: HashMap<&str, Vec<&Value>> = HashMap::new();
        for group in &self.groups {
            for id in array(&group["members"]).iter().filter_map(Value::as_str) {
                tags.entry(id).or_default().push(group);
            }
        }
        let mut counts = HashMap::new();
        let target = match &self.drag {
            Some(Drag::Wire { source, port, end, .. }) => self.wire_target(source, *port, *end),
            _ => None,
        };
        for n in &self.nodes {
            stage = stage.children(self.card(n, tags.get(key(n)).map_or(&[], Vec::as_slice), target.as_deref() == Some(key(n)), p, cx));
            if let Some(id) = n["frame"].as_str() {
                *counts.entry(id).or_default() += 1;
            }
        }
        for frame in &self.frames {
            stage = stage.children(self.frame_surface(frame, counts.get(key(frame)).copied().unwrap_or(0), p, cx));
        }
        if let Some(Drag::Select { start, end, .. }) = &self.drag {
            let area = Rect::between(self.screen(start.0, start.1), self.screen(end.0, end.1));
            stage = stage.child(
                div()
                    .absolute()
                    .left(px(area.x))
                    .top(px(area.y))
                    .w(px(area.w))
                    .h(px(area.h))
                    .border_1()
                    .border_color(p.accent)
                    .bg(p.alpha2),
            );
        }
        stage.into_any_element()
    }
}
