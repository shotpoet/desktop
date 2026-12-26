//! 节点、连线、批量编辑、编组与画框

use super::*;

pub(super) fn title(n: &Value) -> String {
    for v in [&n["name"], &n["upload"]["title"], &n["script"]["title"], &n["generation"]["title"]] {
        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
            return s.to_owned();
        }
    }
    let base = match media(n) {
        "text" => "canvas.text.new",
        "script" => "canvas.script.new",
        "video" => "common.video",
        "audio" => "common.audio",
        _ => "common.image",
    };
    let label = t(base);
    if n["kind"] == "draft" { format!("{} · {}", label, t("canvas.labels.draft")) } else { label }
}

fn input(node: &Value) -> Value {
    let role = match media(node) {
        "text" | "script" => "prompt",
        "audio" => "audio",
        "video" => "video",
        _ => "ref",
    };
    let index = array(&node["generation"]["outputs"]).iter().position(|v| v == output(node)).unwrap_or(0);
    json!({"node":key(node),"role":role,"index":index})
}

impl Canvas {
    pub(super) fn bring_into_view(&mut self) {
        if let Some(r) = self.extent(true) {
            let (x, y) = self.screen(r.x, r.y);
            if x < 74.
                || x + r.w * self.scale > self.size.0 - self.inspector_width() - 20.
                || y < 42.
                || y + r.h * self.scale > self.size.1 - 56.
            {
                let center = self.center();
                self.camera = (center.0 - (r.x + r.w / 2.) * self.scale, center.1 - (r.y + r.h / 2.) * self.scale);
            }
        }
    }

    pub(super) fn add_menu(&mut self, sources: Vec<String>, anchor: Option<XY>, cx: &mut Context<Self>) {
        self.panel = Some(Panel::Add);
        self.sources = sources;
        self.anchor = anchor;
        cx.notify();
    }

    pub(super) fn create(&mut self, kind: &str, cx: &mut Context<Self>) {
        let inputs: Vec<_> = self.sources.iter().filter_map(|id| self.node(id)).map(input).collect();
        let mut body = json!({"inputs":inputs});
        if matches!(kind, "text" | "script") {
            body["kind"] = json!(kind);
            body["text"] = json!("");
        } else {
            body["kind"] = json!("draft");
            body["draft"] = self.default_draft(kind, cx);
        }
        self.place(body, cx);
    }

    pub(super) fn place(&mut self, mut body: Value, cx: &mut Context<Self>) {
        self.flush_inspector(cx);
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        if !self.auto {
            let mut rect = Rect::from_node(&body);
            if let Some((x, y)) = self.anchor {
                (rect.x, rect.y) = self.world(x, y);
            } else if let Some(r) = layout::parent(&body).and_then(|id| self.boxes.get(id)) {
                rect.x = r.x + r.w + 160.;
                rect.y = r.y;
            } else {
                let c = self.center();
                let (x, y) = self.world(c.0, c.1);
                rect.x = x - rect.w / 2.;
                rect.y = y - rect.h / 2.;
            }
            while let Some(other) = self.boxes.values().find(|r| r.overlaps(rect.around())) {
                rect.y = other.y + other.h + 100.;
            }
            body["x"] = json!(snap(rect.x));
            body["y"] = json!(snap(rect.y));
        }
        self.panel = None;
        self.anchor = None;
        self.sources.clear();
        self.send(Method::POST, self.endpoint("nodes"), body, cx);
    }

    pub(super) fn connect(&mut self, source: &str, target: &str, cx: &mut Context<Self>) {
        let Some(node) = self.node(target) else { return };
        if node["kind"] != "draft" || self.locked(node) {
            toast::error(cx, t("canvas.wire.refused"));
            return;
        }
        let mut seen = HashSet::new();
        let mut stack = vec![source];
        while let Some(id) = stack.pop() {
            if id == target {
                toast::error(cx, t("canvas.wire.loop"));
                return;
            }
            if seen.insert(id)
                && let Some(n) = self.node(id)
            {
                stack.extend(array(&n["inputs"]).iter().filter_map(|i| i["node"].as_str()));
            }
        }
        let Some(src) = self.node(source) else { return };
        let mut inputs = array(&node["inputs"]).to_vec();
        if inputs.iter().any(|v| v["node"] == source) {
            return;
        }
        inputs.push(input(src));
        let mut change = json!({"key":target,"inputs":inputs,"expect":{"inputs":array(&node["inputs"])}});
        if node["draft"].is_object() {
            change["expect"]["draft"] = node["draft"].clone();
        }
        self.change(json!({"nodes":[change]}), cx);
    }

    pub(super) fn change(&mut self, mut body: Value, cx: &mut Context<Self>) {
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        self.send(Method::PATCH, self.endpoint("nodes"), body, cx);
    }

    pub(super) fn remove(&mut self, subtree: bool, cx: &mut Context<Self>) {
        self.panel = None;
        if !self.selected.is_empty() {
            self.flush_inspector(cx);
            self.send(Method::POST, self.endpoint("removals"), json!({"nodes":self.selected,"subtree":subtree}), cx);
        }
    }

    pub(super) fn bypass(&mut self, cx: &mut Context<Self>) {
        let changes: Vec<_> = self
            .selected
            .iter()
            .filter_map(|id| self.node(id))
            .filter(|n| n["kind"] == "draft" && !array(&n["inputs"]).is_empty())
            .map(|n| json!({"key":key(n),"bypass":n["bypass"]!=true}))
            .collect();
        if changes.is_empty() {
            toast::error(cx, t("canvas.bypass.unavailable"));
            return;
        }
        self.change(json!({"nodes":changes}), cx);
    }

    pub(super) fn group(&mut self, ungroup: bool, cx: &mut Context<Self>) {
        if ungroup {
            for g in self.groups.clone() {
                let all = array(&g["members"]);
                let keep: Vec<_> = all.iter().filter(|m| !self.selected.iter().any(|id| *m == id)).collect();
                if keep.len() != all.len() {
                    self.send(Method::PUT, format!("/api/canvas/groups/{}/members", key(&g)), json!({"members":keep,"expect":all}), cx);
                }
            }
        } else {
            let members: Vec<_> = self.selected.iter().filter(|k| self.node(k).is_some_and(|n| n["kind"] != "draft")).collect();
            if members.is_empty() {
                toast::error(cx, t("canvas.groups.needNode"));
                return;
            }
            let name = format!("{} {}", t("canvas.header.group"), self.groups.len() + 1);
            self.send(Method::POST, self.endpoint("groups"), json!({"name":name,"members":members}), cx);
            self.panel = Some(Panel::Groups);
        }
    }

    pub(super) fn frame(&mut self, cx: &mut Context<Self>) {
        let rect = self.extent(true).map(Rect::around).unwrap_or_else(|| {
            let (x, y) = self.center();
            let (x, y) = self.world(x, y);
            Rect { x: x - 320., y: y - 200., w: 640., h: 400. }
        });
        let title = t_with("canvas.frames.defaultTitle", &[("number", (self.frames.len() + 1).to_string())]);
        let body = json!({"key":new_key(),"members":self.selected,"x":rect.x,"y":rect.y,"w":rect.w,"h":rect.h,"title":title,"color":self.frames.len()%7,"collapsed":false,"locked":false});
        self.send(Method::POST, self.endpoint("frames"), body, cx);
    }

    pub(super) fn switch_mode(&mut self, cx: &mut Context<Self>) {
        self.panel = None;
        let mut body = json!({"layoutVersion":LAYOUT_VERSION});
        if self.auto {
            body["mode"] = json!("free");
            body["positions"] = json!({});
            for (id, r) in &self.boxes {
                body["positions"][id] = json!([snap(r.x), snap(r.y)]);
            }
        } else {
            body["mode"] = json!("auto");
            body["clearPositions"] = json!(true);
        }
        self.send(Method::PUT, self.endpoint("layout"), body, cx);
    }

    pub(super) fn tidy(&mut self, how: &str, cx: &mut Context<Self>) {
        if self.auto {
            self.fit(false);
            self.viewport_changed(cx);
            return;
        }
        let mut positions = json!({});
        let mut visible = layout::visible(&self.nodes, &self.groups, &self.frames);
        visible.retain(|n| (self.selected.is_empty() || self.selected.iter().any(|k| k == key(n))) && !self.locked(n));
        let extent = visible.iter().filter_map(|n| self.boxes.get(key(n))).copied().reduce(Rect::union);
        let Some(rect) = extent else {
            return;
        };
        let layout = layout::arrange(&visible, true);
        for node in visible {
            let id = key(node);
            let current = self.boxes[id];
            let (x, y) = match how {
                "left" => (rect.x, current.y),
                "top" => (current.x, rect.y),
                "middle" => (current.x, rect.y + (rect.h - current.h) / 2.),
                _ => (rect.x + layout[id].x, rect.y + layout[id].y - HEAD),
            };
            positions[id] = json!([snap(x), snap(y)]);
        }
        self.send(Method::PUT, self.endpoint("layout"), json!({"layoutVersion":LAYOUT_VERSION,"positions":positions}), cx);
    }

    pub(super) fn locked(&self, n: &Value) -> bool {
        self.in_run(key(n)) || self.frames.iter().any(|f| f["key"] == n["frame"] && f["locked"] == true)
    }

    fn follow(&mut self, arrow: &str, cx: &mut Context<Self>) {
        let Some(current) = self.selected.last().and_then(|id| self.node(id)) else {
            return;
        };
        let parent = layout::parent(current);
        let target = match arrow {
            "left" => parent,
            "right" => self.nodes.iter().find(|n| layout::parent(n) == Some(key(current)) && self.boxes.contains_key(key(n))).map(key),
            _ => {
                let siblings: Vec<_> = layout::visible(&self.nodes, &self.groups, &self.frames)
                    .into_iter()
                    .filter(|n| layout::parent(n) == parent)
                    .map(key)
                    .collect();
                let Some(idx) = siblings.iter().position(|&k| k == key(current)) else {
                    return;
                };
                siblings.get(if arrow == "up" { idx.wrapping_sub(1) } else { idx + 1 }).copied()
            }
        };
        if let Some(id) = target {
            self.select(vec![id.to_owned()], cx);
            self.bring_into_view();
            self.viewport_changed(cx);
        }
    }

    pub(super) fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let k = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let command = mods.platform || mods.control;
        if !self.focus.is_focused(window) || self.inspector_focused(window, cx) || (self.drag.is_some() && k != "escape") {
            return;
        }
        if self.read_only
            && !matches!(k, "escape" | "v" | "h" | "m" | "f" | "0" | "1" | "space" | "a" | "?" | "left" | "right" | "up" | "down")
        {
            return;
        }
        match (command, k) {
            (_, "escape") => {
                if self.dismiss_live(cx) {
                    return;
                }
                self.drag = None;
                self.relayout();
                if self.panel.take().is_none() {
                    self.select(vec![], cx);
                }
                if self.refresh_pending {
                    self.refresh(cx);
                }
            }
            (true, "z" | "y") => self.history(k == "z" && !mods.shift, cx),
            (true, "c") => self.copy_selection(cx),
            (true, "d") => self.duplicate(None, cx),
            (true, "v") if !self.read_only => self.paste(cx),
            (true, "g") => self.group(mods.shift, cx),
            (true, "a") => self.select(self.boxes.keys().cloned().collect(), cx),
            (true, "f") => self.open_panel(Panel::Nodes, window, cx),
            (true, "0") | (false, "f") if !mods.shift => {
                self.fit(!command && !self.selected.is_empty());
                self.viewport_changed(cx);
            }
            (true, "1") => self.zoom(self.center(), 1., cx),
            (false, "enter") => self.focus_inspector(window, cx),
            (true, "enter") => self.generate_selected(cx),
            (false, "left" | "right" | "up" | "down") => self.follow(k, cx),
            (false, "b") => self.bypass(cx),
            (false, "c") => self.toggle_comments(cx),
            (false, "v" | "h") => self.hand = k == "h",
            (false, "m") => self.minimap = !self.minimap,
            (false, "f") if mods.shift => self.frame(cx),
            (false, "space") => self.space = true,
            (false, "?" | "/") => self.panel = Some(Panel::Help),
            (false, "backspace" | "delete") if !self.selected.is_empty() => self.panel = Some(Panel::Remove),
            (false, "tab") | (true, "l") => self.add_menu(self.selected.clone(), None, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}
