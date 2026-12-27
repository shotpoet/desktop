//! 视口、节点、连接端口与画框。鼠标位置统一换算成画布坐标再做命中测试

use super::edit::title;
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
                self.drag = Some(Drag::Wire { source: id, end: world, left: !self.auto && world.0 < r.x + r.w * 0.5 });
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
                if event.click_count >= 2 && self.node(&id).is_some_and(|n| n["kind"] == "tool") {
                    self.open_director(id, cx);
                } else if event.click_count >= 2 && !self.read_only && self.node(&id).is_some_and(|n| n["script"].is_object()) {
                    self.open_script(window, cx);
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
                    self.drag = Some(Drag::Move { start: world, original, copy: event.modifiers.alt, frame: None });
                } else if self.selected.len() == 1 {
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
            Some(Drag::Wire { source, end, left }) => {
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
            Some(Drag::Move { start, original, frame, .. }) => {
                let (dx, dy) = (snap(world.0 - start.0), snap(world.1 - start.1));
                for (id, r) in original {
                    self.boxes.insert(id.clone(), Rect { x: r.x + dx, y: r.y + dy, ..*r });
                }
                if let Some((k, r)) = frame {
                    self.frame_boxes.insert(k.clone(), Rect { x: r.x + dx, y: r.y + dy, ..*r });
                }
            }
        }
        cx.notify();
    }

    fn release(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pos = self.local(event.position);
        let world = self.world(pos.0, pos.1);
        match self.drag.take() {
            None => return,
            Some(Drag::Pan { .. }) => self.viewport_changed(cx),
            Some(Drag::Select { .. }) => {}
            Some(Drag::Wire { source, .. }) => {
                if let Some(target) = self.hit(world, false).filter(|id| id != &source) {
                    if let Some(link) = self.node(&source).map(edit::input) {
                        self.connect(&[link], &target, window, cx);
                    }
                } else {
                    let mut sources = if self.selected.contains(&source) { self.selected.clone() } else { vec![] };
                    sources.retain(|id| id != &source);
                    sources.push(source);
                    self.add_menu(sources, Some(pos), cx);
                }
            }
            Some(Drag::Move { start, copy: true, .. }) => {
                self.relayout();
                let shift = (snap(world.0 - start.0), snap(world.1 - start.1));
                if shift != (0., 0.) {
                    self.duplicate(Some(shift), cx);
                }
            }
            Some(Drag::Move { original, frame, .. }) => {
                let mut changes = vec![];
                let mut frames = vec![];
                for (id, r) in original {
                    let Some(moved) = self.boxes.get(&id) else { continue };
                    if moved.x != r.x || moved.y != r.y {
                        let mut patch = json!({"key":id,"x":moved.x,"y":moved.y});
                        if let Some(n) = self.node(&id) {
                            patch["expectPosition"] = json!({"x":n["x"],"y":n["y"]});
                            if frame.is_none() {
                                let previous = n["frame"].as_str().unwrap_or_default();
                                let current = self.frame_at(*moved).unwrap_or_default();
                                if current != previous {
                                    patch["frame"] = json!(current);
                                    patch["expectFrame"] = json!(previous);
                                }
                            }
                        }
                        changes.push(patch);
                    }
                }
                if let Some((id, old)) = frame
                    && let Some(r) = self.frame_boxes.get(&id)
                    && (old.x != r.x || old.y != r.y)
                    && let Some(f) = self.frames.iter().find(|f| key(f) == id)
                {
                    for node in self.nodes.iter().filter(|n| n["frame"] == id && !self.boxes.contains_key(key(n))) {
                        if node["x"].is_number() && node["y"].is_number() {
                            changes.push(json!({
                                "key":key(node),"x":num(&node["x"])+r.x-old.x,"y":num(&node["y"])+r.y-old.y,
                                "expectPosition":{"x":node["x"],"y":node["y"]}
                            }));
                        }
                    }
                    frames.push(
                        json!({"key":id,"x":r.x,"y":r.y,"w":f["w"],"h":f["h"],"expect":{"x":f["x"],"y":f["y"],"w":f["w"],"h":f["h"]}}),
                    );
                }
                if !changes.is_empty() || !frames.is_empty() {
                    self.change(json!({"nodes":changes,"frames":frames}), cx);
                } else if !self.selected.is_empty() {
                    self.bring_into_view();
                }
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
        let content = if media == "tool"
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
                    "text" => "canvas.text.empty",
                    "script" => "canvas.script.empty",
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
                    .when(matches!(media, "video" | "audio") && !out.is_null(), |d| {
                        d.child(div().absolute().inset_0().flex().items_center().justify_center().child(icon(
                            "play-circle",
                            36,
                            p.on_image,
                        )))
                    }),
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
                    .child(div().flex_1().min_w_0().truncate().child(title(n)))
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

    fn frame_surface(&self, f: &Value, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = key(f).to_owned();
        let r = self.frame_boxes[&id];
        let (x, y) = self.screen(r.x, r.y);
        let locked = f["locked"] == true;
        let color = live::group_color(f["color"].as_u64().unwrap_or_default() as usize, p);
        let mut header = div()
            .id(SharedString::from(format!("frame-{id}")))
            .absolute()
            .left_0()
            .top(px(if f["collapsed"] == true { 0. } else { -32. }))
            .min_w(px(156.))
            .rounded(px(10.))
            .bg(p.surface)
            .h_flex()
            .items_center()
            .gap(px(4.))
            .w_full()
            .h(px(32.))
            .px(px(6.))
            .t_caption_strong()
            .child(div().size(px(8.)).rounded_full().bg(color))
            .child(div().flex_1().truncate().child(f["title"].as_str().unwrap_or_default().to_owned()));
        let fid = id.clone();
        header = header.cursor(CursorStyle::OpenHand).on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.focus.focus(window, cx);
                let members: Vec<_> =
                    this.nodes.iter().filter(|n| n["frame"] == fid && this.boxes.contains_key(key(n))).map(|n| key(n).to_owned()).collect();
                this.select(members, cx);
                if !locked && !this.auto && !this.read_only {
                    let pos = this.local(event.position);
                    let original = this.selected.iter().map(|k| (k.clone(), this.boxes[k])).collect();
                    this.drag = Some(Drag::Move {
                        start: this.world(pos.0, pos.1),
                        original,
                        copy: event.modifiers.alt,
                        frame: Some((fid.clone(), r)),
                    });
                }
            }),
        );
        if !self.read_only {
            let target = id.clone();
            header = header.on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.focus.focus(window, cx);
                    this.manage.frame = target.clone();
                    this.panel = Some(Panel::Frame);
                    this.anchor = Some(this.local(event.position));
                    cx.notify();
                }),
            );
            let target = id.clone();
            let label = t_with("canvas.frames.menu", &[("name", f["title"].as_str().unwrap_or_default().to_owned())]);
            header = header.child(
                named_tool(SharedString::from(format!("frame-more-{id}")), "more", label, false, p)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if this.manage.frame != target {
                            this.panel = None;
                        }
                        this.manage.frame = target.clone();
                        this.open_panel(Panel::Frame, window, cx);
                        this.anchor = this.panel.map(|_| this.local(event.position()));
                    })),
            );
            for (field, name, tip) in [
                (
                    "collapsed",
                    if f["collapsed"] == true { "chevron-right" } else { "chevron-down" },
                    if f["collapsed"] == true { "canvas.frames.expand" } else { "canvas.frames.collapse" },
                ),
                ("locked", if locked { "lock" } else { "unlock" }, if locked { "canvas.frames.unlock" } else { "canvas.frames.lock" }),
                ("delete", "close", "canvas.frames.remove"),
            ] {
                let id = id.clone();
                let next = f[field] != true;
                header = header.child(
                    tool(SharedString::from(format!("frame-{field}-{id}")), name, tip, false, p)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if field == "delete" {
                                this.send(Method::DELETE, this.endpoint(&format!("frames/{id}")), Value::Null, cx);
                            } else {
                                this.change(json!({"frames":[{"key":id,(field):next,"expect":{(field):!next}}]}), cx);
                            }
                        })),
                );
            }
        }
        div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(r.w * self.scale))
            .h(px(r.h * self.scale))
            .rounded(px(12.))
            .border_1()
            .border_color(color)
            .bg(p.alpha1)
            .text_color(p.secondary)
            .child(header)
            .into_any_element()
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
        let url = out["video"]
            .as_str()
            .or_else(|| out["file"].as_str())
            .filter(|s| s.starts_with("/api/"))
            .map(|path| self.store.read(cx).client.file_source(path));
        let workspace = self.store.read(cx).local.as_ref().map(|l| l.workspace.clone());
        let r = self.boxes[&id];
        let duration = num(&out["duration"]) as f64;
        cx.spawn(async move |this, cx| {
            let local = shotpoet_core::spawn(async move { workspace?.locate(&asset, None).await.ok().flatten() }).await.ok().flatten();
            let _ = this.update(cx, |this, cx| {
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
            stage = stage.child(self.frame_surface(frame, p, cx));
        }
        stage = stage.children(labels);
        let mut tags: HashMap<&str, Vec<&Value>> = HashMap::new();
        for group in &self.groups {
            for id in array(&group["members"]).iter().filter_map(Value::as_str) {
                tags.entry(id).or_default().push(group);
            }
        }
        for n in &self.nodes {
            stage = stage.children(self.card(n, tags.get(key(n)).map_or(&[], Vec::as_slice), p, cx));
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
