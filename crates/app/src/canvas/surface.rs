//! 视口、节点、连接端口与画框。鼠标位置统一换算成画布坐标再做命中测试

use super::*;
use crate::stages::storyboard::player::ShotPlayer;
use shotpoet_player::Source;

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
            } else if !self.read_only
                && self.scale > 0.12
                && self.node(&id).is_some_and(|n| n["kind"] != "tool")
                && ((world.0 - (r.x + r.w)).abs() * self.scale <= 12. || (!self.auto && (world.0 - r.x).abs() * self.scale <= 12.))
                && (world.1 - (r.y + r.h / 2.)).abs() * self.scale <= 13.
            {
                self.flush_inspector(cx);
                let left = !self.auto && world.0 < r.x + r.w * 0.5;
                self.drag = Some(Drag::Wire { source: id, start: pos, end: world, left, inward: left });
            } else if multi {
                let mut next = self.selected.clone();
                if next.contains(&id) {
                    next.retain(|k| k != &id);
                } else {
                    next.push(id);
                }
                self.select(next, cx);
            } else {
                if !self.selected.contains(&id) {
                    self.select(vec![id.clone()], cx);
                }
                if event.click_count == 1 && !event.modifiers.alt {
                    self.defer_text_reveal(pos.0, cx);
                }
                if event.click_count >= 2 && self.node(&id).is_some_and(|n| n["kind"] == "tool") {
                    self.open_director(id, cx);
                } else if event.click_count >= 2 && self.node(&id).is_some_and(|n| matches!(media(n), "text" | "script")) {
                    if self.selected.len() > 1 {
                        self.select(vec![id], cx);
                    }
                    window.prevent_default();
                    self.focus_inspector(window, cx);
                } else if event.click_count >= 2
                    && let Some(node) = self.node(&id)
                    && !output(node).is_null()
                {
                    self.view_media(id, cx);
                } else if event.click_count >= 2 {
                    self.focus_inspector(window, cx);
                } else if !self.read_only && !self.auto {
                    let original = self
                        .selected
                        .iter()
                        .filter(|k| self.node(k).is_some_and(|n| !self.locked(n)))
                        .filter_map(|k| Some((k.clone(), *self.boxes.get(k)?)))
                        .collect();
                    self.drag = Some(Drag::Move { start: world, original, copy: event.modifiers.alt });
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

    pub(super) fn hit(&self, point: XY, with_head: bool) -> Option<String> {
        self.nodes.iter().rev().find_map(|n| {
            let mut r = *self.boxes.get(key(n))?;
            r.x -= 14. / self.scale;
            r.w += 28. / self.scale;
            if with_head {
                let h = HEAD / self.scale;
                r.y -= h;
                r.h += h;
            }
            r.contains(point).then(|| key(n).to_owned())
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
            Some(Drag::Move { start, original, .. }) => {
                let (dx, dy) = (snap(world.0 - start.0), snap(world.1 - start.1));
                if dx != 0. || dy != 0. {
                    self.inspector.pending_reveal = None;
                }
                for (id, r) in original {
                    self.boxes.insert(id.clone(), Rect { x: r.x + dx, y: r.y + dy, ..*r });
                }
            }
        }
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.end_scrub(event, window, cx);
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        match self.drag.take() {
            None => return,
            Some(Drag::Pan { .. }) => self.viewport_changed(cx),
            Some(Drag::Select { .. }) => {}
            Some(Drag::Wire { source, start, left, inward, .. }) => {
                let moved = (start.0 - pos.0).hypot(start.1 - pos.1) > 4.;
                let target = self.hit(world, false).filter(|id| moved && id != &source);
                let mut sources = if self.selected.contains(&source) { self.selected.clone() } else { vec![] };
                sources.retain(|id| id != &source);
                sources.push(source.clone());
                if let Some(target) = target {
                    let reverse = self.node(&source).is_some_and(|n| n["kind"] == "draft")
                        && !self.node(&target).is_some_and(|n| n["kind"] == "draft");
                    if inward || reverse {
                        if let Some(link) = self.node(&target).map(edit::input) {
                            self.connect(&[link], &source, window, cx);
                        }
                    } else {
                        let links: Vec<_> =
                            sources.iter().filter(|id| **id != target).filter_map(|id| self.node(id).map(edit::input)).collect();
                        self.connect(&links, &target, window, cx);
                    }
                } else if inward {
                    if self.owner()
                        && self.node(&source).is_some_and(|n| self.accepts_inputs(n))
                        && let Some(rect) = self.boxes.get(&source)
                    {
                        let point = if moved { world } else { (rect.x - 160., rect.y + rect.h / 2.) };
                        self.select(vec![source], cx);
                        self.open_inputs(window, cx);
                        self.wire_drop = Some(edit::Landing { point, left });
                    } else {
                        toast::error(cx, t(if self.owner() { "canvas.wire.refused" } else { "canvas.share.ownerOnly" }));
                    }
                } else if !moved {
                    self.continue_keys(sources, cx);
                } else {
                    self.add_menu(sources, Some(pos), cx);
                    self.wire_drop = Some(edit::Landing { point: world, left });
                }
            }
            Some(Drag::Move { start, copy: true, .. }) => {
                self.relayout();
                let shift = (snap(world.0 - start.0), snap(world.1 - start.1));
                if shift != (0., 0.) {
                    self.duplicate(Some(shift), cx);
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

    fn card(&self, n: &Value, groups: &[&Value], p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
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
        } else if out["status"] == "failed" {
            cover("retry", "canvas.list.status.failed", p).into_any_element()
        } else if matches!(out["status"].as_str(), Some("pending" | "running" | "queued")) {
            cover("progress-ring", "canvas.list.status.running", p).into_any_element()
        } else if !prompt(n).is_empty() {
            div()
                .size_full()
                .p(px(24. * self.scale))
                .text_size(px((16. * self.scale).max(5.)))
                .line_height(px((24. * self.scale).max(7.)))
                .text_color(if n["kind"] == "draft" { p.secondary } else { p.primary })
                .child(prompt(n))
                .into_any_element()
        } else {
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
        };
        let mut el = div()
            .id(SharedString::from(format!("node-{id}")))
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
                    .border_color(if selected { p.accent } else { p.border })
                    .when(n["bypass"] == true, |d| d.opacity(0.45))
                    .child(content)
                    .children(self.node_playback(n, (w, h), selected, p, cx))
                    .children(self.result_pager(n, (w, h), p, cx))
                    .children(self.stale_badge(n, (w, h), selected, p, cx)),
            );
        let frame = n["frame"].as_str().and_then(|id| self.frame_boxes.get(id));
        if w > 52. && frame.is_none_or(|frame| (r.y - frame.y) * self.scale >= HEAD) {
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
        if !self.read_only && self.scale > 0.12 && n["kind"] != "tool" {
            for right in [false, true] {
                let plus = right || (!self.auto && selected);
                let width = if plus { 20. } else { 10. };
                el = el.child(
                    div()
                        .absolute()
                        .top(px((h - width) / 2.))
                        .left(px(if right { w - width / 2. } else { -width / 2. }))
                        .size(px(width))
                        .rounded_full()
                        .bg(p.surface)
                        .border_1()
                        .border_color(if selected { p.accent } else { p.border_strong })
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(right || !self.auto, |d| d.cursor_pointer())
                        .when(plus, |d| d.child(icon("plus", 13, p.secondary))),
                );
            }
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
        let image = preview(n).and_then(|path| self.store.read(cx).image(path));
        if media(n) == "image" {
            if let Some(img) = image {
                self.viewer = Some(cx.new(|_| Still(img)).into());
            }
            return;
        }
        let out = output(n);
        let asset = out["id"].as_str().unwrap_or_default().to_owned();
        let expected = asset.clone();
        let epoch = self.access_epoch;
        let url = out["video"]
            .as_str()
            .or_else(|| out["file"].as_str())
            .filter(|s| s.starts_with("/api/"))
            .map(|path| self.store.read(cx).client.file_source(path));
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let r = self.boxes[&id];
        let duration = layout::output_seconds(out).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let local = shotpoet_core::spawn(async move { workspace?.locate(&asset, None).await.ok().flatten() }).await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
                if this.denied
                    || this.access_epoch != epoch
                    || this.viewer.is_some()
                    || this.node(&id).is_none_or(|node| output(node)["id"].as_str().unwrap_or_default() != expected)
                {
                    return;
                }
                let source = local
                    .map(|file| Source::path(file.to_string_lossy().into_owned()))
                    .or_else(|| url.map(|(url, headers)| Source::url(url, headers)));
                if let Some(source) = source {
                    this.viewer = Some(cx.new(|cx| ShotPlayer::new(source, image.map(ImageSource::from), r.w / r.h, duration, cx)).into());
                    cx.notify();
                }
            });
        })
        .detach();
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
        for n in &self.nodes {
            stage = stage.children(self.card(n, tags.get(key(n)).map_or(&[], Vec::as_slice), p, cx));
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

pub(super) struct Still(pub(super) std::sync::Arc<Image>);
impl Render for Still {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        img(self.0.clone()).size_full().object_fit(ObjectFit::Contain)
    }
}
