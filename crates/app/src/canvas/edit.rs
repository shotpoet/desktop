//! 节点、连线、批量编辑、编组与画框

use super::inspector::sources::{matches_role, primary_input};
use super::*;
use shotpoet_core::api::models::{InputMode, Kind};

/// 删除确认框显示的范围和内容在打开时确定
pub(super) struct Removal {
    pub roots: Vec<String>,
    direct: Value,
    subtree: Option<Value>,
}

impl Removal {
    pub fn count(&self) -> usize {
        self.subtree.as_ref().and_then(|v| v["nodes"].as_object()).map_or(self.roots.len(), |nodes| nodes.len())
    }
}

pub(super) fn custom_title(n: &Value) -> Option<&str> {
    [
        &n["name"],
        &n["upload"]["generation"]["title"],
        &n["upload"]["title"],
        &output(n)["title"],
        &n["script"]["title"],
        &n["generation"]["title"],
    ]
    .into_iter()
    .find_map(|v| v.as_str().filter(|text| !text.is_empty()))
}

pub(super) fn title(n: &Value) -> String {
    if let Some(name) = custom_title(n) {
        return name.to_owned();
    }
    let base = match media(n) {
        "text" => "canvas.text.new",
        "script" => "canvas.script.new",
        "tool" => "canvas.director.label",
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
        if self.read_only {
            return;
        }
        self.panel = Some(Panel::Add);
        self.sources = sources;
        self.anchor = anchor;
        if !self.sources.is_empty() {
            self.fetch_fixed_models("audio", cx);
        }
        cx.notify();
    }

    pub(super) fn continue_from(&mut self, cx: &mut Context<Self>) {
        self.sources = self.selected.clone();
        self.anchor = None;
        let Some(source) = self.main_source() else { return };
        let video = media(source) == "video" || self.sources.iter().any(|id| self.node(id).is_some_and(|n| media(n) == "audio"));
        self.create(if video { "video" } else { "image" }, None, cx);
    }

    pub(super) fn main_source(&self) -> Option<&Value> {
        self.sources.iter().filter_map(|id| self.node(id)).filter(|n| media(n) != "tool").max_by_key(|n| match media(n) {
            "image" | "video" => 3,
            "audio" => 2,
            _ => 1,
        })
    }

    pub(super) fn create(&mut self, kind: &str, role: Option<&str>, cx: &mut Context<Self>) {
        if self.read_only || (!self.realtime() && !matches!(kind, "image" | "video")) {
            return;
        }
        let mut inputs: Vec<_> = self.sources.iter().filter_map(|id| self.node(id)).filter(|n| media(n) != "tool").map(input).collect();
        let main = self.main_source();
        let mut body = json!({});
        if matches!(kind, "text" | "script") {
            if let Some(source) = main {
                if !self.owner() {
                    return;
                }
                let mut link = input(source);
                if media(source) == "video" && source["kind"] != "asset" {
                    link["role"] = json!("ref")
                }
                inputs = vec![link];
            }
            body["kind"] = json!(kind);
            body["key"] = json!(new_key());
            if kind == "script" || inputs.is_empty() {
                body["text"] = json!("");
            }
            if inputs.is_empty() {
                self.inspector.focus_new = body["key"].as_str().map(str::to_owned)
            }
            let follow = if kind == "text" && !inputs.is_empty() {
                Some("describe")
            } else if inputs.first().is_some_and(|i| i["role"] == "prompt") {
                Some("breakdown")
            } else {
                None
            };
            body["inputs"] = json!(inputs);
            let id = body["key"].as_str().unwrap_or_default().to_owned();
            self.place(body, cx);
            if let Some(action) = follow {
                self.send(Method::POST, format!("/api/canvas/nodes/{id}/{action}"), json!({"language":crate::i18n::language().code()}), cx);
            }
            return;
        } else {
            body["kind"] = json!("draft");
            let mut draft = self.default_draft(kind, cx);
            if kind == "audio" || role.is_some_and(|op| matches!(op, "extend" | "motion" | "swap" | "edit")) {
                let field = if kind == "audio" { "audio" } else { "videoEdit" };
                let operation = role.unwrap_or("speech");
                draft[field] = json!({"operation":operation});
                inputs.retain(|i| {
                    i["role"]
                        == match operation {
                            "separate" => "audio",
                            "speech" | "music" | "effect" => "prompt",
                            _ => "video",
                        }
                });
                inputs.truncate(1);
            } else {
                let main_key = main.map(key).unwrap_or_default();
                inputs.sort_by_key(|i| match i["role"].as_str() {
                    Some("prompt") => 3,
                    Some("audio") => 2,
                    _ if i["node"] == main_key => 0,
                    _ => 1,
                });
                if let Some(node) = main.filter(|n| media(n) == kind && !inspector::tool(n)) {
                    let record = self.copy_fields(node);
                    if record["draft"].is_object() && !record["draft"]["videoEdit"].is_object() {
                        draft = record["draft"].clone();
                        draft["prompt"] = json!([]);
                        draft.as_object_mut().unwrap().remove("subjects");
                    }
                }
                for (index, item) in inputs.iter_mut().enumerate() {
                    if item["role"] == "prompt" || item["role"] == "audio" {
                        continue;
                    }
                    let Some((source, result)) = self.input_source(item) else { continue };
                    let default = if !matches_role(source, "ref", result) {
                        "video"
                    } else if index == 0 && kind == "video" {
                        "start"
                    } else {
                        "ref"
                    };
                    item["role"] = json!(if index == 0 { role.unwrap_or(default) } else { default });
                }
                if kind == "video" {
                    if inputs.iter().all(|i| i["role"] != "start")
                        && let Some(index) = inputs.iter().position(|i| i["role"] == "ref")
                    {
                        inputs[index]["role"] = json!("start");
                        inputs[..=index].rotate_right(1);
                    }
                    let models = &self.store.read(cx).acct.models;
                    if let Some(best) = models
                        .iter()
                        .filter(|m| m.kind == Kind::Video)
                        .filter(|model| {
                            let clip = model.capabilities_of(Some(InputMode::Video));
                            inputs.iter().all(|i| match i["role"].as_str() {
                                Some("end") => model.capabilities_by_input.contains_key(&InputMode::Frames) || model.capabilities.end_frame,
                                Some("video") => clip.max_videos > 0,
                                Some("audio") => clip.max_audios > 0,
                                _ => true,
                            })
                        })
                        .max_by_key(|m| (m.id == draft["model"], m.is_default))
                    {
                        draft["model"] = json!(best.id);
                    }
                }
            }
            body["draft"] = draft;
        }
        body["inputs"] = json!(inputs);
        if body["kind"] == "draft" {
            self.normalize_draft(&mut body, cx);
        }
        self.place(body, cx);
    }

    pub(super) fn place(&mut self, mut body: Value, cx: &mut Context<Self>) {
        self.flush_inspector(cx);
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        if !self.auto {
            let mut rect = Rect::from_node(&body);
            if let Some((x, y)) = self.anchor {
                let world = self.world(x, y);
                rect.x = world.0 - rect.w / 2.;
                rect.y = world.1 - rect.h / 2.;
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
        if self.read_only || node["kind"] != "draft" || self.in_run(target) {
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
        let mut value = self.copy_fields(node);
        let mut link = input(src);
        let Some((source_node, result)) = self.input_source(&link) else { return };
        let draft = &value["draft"];
        let fixed = draft["audio"].is_object() || draft["videoEdit"].is_object();
        let mut inputs = array(&value["inputs"]).to_vec();
        if !fixed && matches!(media(source_node), "video" | "image") && matches_role(source_node, "ref", result) {
            let as_video = media(source_node) == "video"
                && draft["kind"] == "video"
                && self
                    .store
                    .read(cx)
                    .model(draft["model"].as_str().unwrap_or_default())
                    .is_some_and(|m| m.capabilities_of(Some(InputMode::Video)).max_videos > 0);
            link["role"] = json!(if as_video {
                "video"
            } else if draft["kind"] == "video" && !inputs.iter().any(|i| i["role"] == "start") {
                "start"
            } else {
                "ref"
            });
        }
        if inputs.iter().any(|i| i["node"] == link["node"] && i["index"].as_u64().unwrap_or(0) == link["index"]) {
            return;
        }
        if fixed && link["role"] != "prompt" {
            inputs.retain(|i| i["role"] != link["role"]);
        }
        inputs.push(link);
        let before = array(&value["inputs"]).to_vec();
        inspector::prompt::remap(&mut value["draft"]["prompt"], &before, &inputs);
        value["inputs"] = json!(inputs);
        if value["draft"]["videoEdit"].is_object() {
            value["draft"]["videoEdit"]["authorized"] = json!(false);
        }
        self.normalize_draft(&mut value, cx);
        let original = self.copy_fields(node);
        let change = json!({"key":target, "inputs":value["inputs"], "draft":value["draft"],
            "expect":{"inputs":original["inputs"], "draft":original["draft"]}});
        self.flush_inspector(cx);
        self.change(json!({"nodes":[change]}), cx);
    }

    pub(super) fn change(&mut self, mut body: Value, cx: &mut Context<Self>) {
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        self.send(Method::PATCH, self.endpoint("nodes"), body, cx);
    }

    pub(super) fn subtree(&self) -> HashSet<&str> {
        let mut keys: HashSet<_> = self.selected.iter().map(String::as_str).collect();
        let mut pending: Vec<_> = keys.iter().copied().collect();
        let mut children: HashMap<&str, Vec<&str>> = HashMap::new();
        for n in &self.nodes {
            if let Some(p) = layout::parent(n) {
                children.entry(p).or_default().push(key(n));
            }
        }
        while let Some(node) = pending.pop() {
            for id in children.remove(node).unwrap_or_default() {
                if keys.insert(id) {
                    pending.push(id);
                }
            }
        }
        keys
    }

    pub(super) fn removal_state<'a>(&self, targets: impl Iterator<Item = &'a Value>, linked: &[Value], include_editor: bool) -> Value {
        let mut expected = json!({"nodes":{},"links":{}});
        for n in targets {
            let mut item = json!({"kind":n["kind"], "x":n["x"], "y":n["y"], "inputs":array(&n["inputs"])});
            let edit = include_editor.then(|| self.copy_fields(n));
            let content = edit.as_ref().unwrap_or(n);
            for field in ["name", "text", "draft", "inputs"] {
                if n.get(field).is_some() || (field == "name" && content["name"].as_str().is_some_and(|s| !s.is_empty())) {
                    item[field] = content[field].clone();
                }
            }
            expected["nodes"][key(n)] = item;
        }
        for n in linked {
            if expected["nodes"].get(key(n)).is_some() {
                continue;
            }
            let links: Vec<_> = array(&n["inputs"])
                .iter()
                .filter(|input| input["node"].as_str().is_some_and(|id| expected["nodes"].get(id).is_some()))
                .collect();
            if !links.is_empty() {
                expected["links"][key(n)] = json!(links);
            }
        }
        expected
    }

    pub(super) fn confirm_removal(&self) -> Option<Removal> {
        if self.selected.is_empty() || self.read_only {
            return None;
        }
        let capture = |keys: &HashSet<&str>| self.removal_state(self.nodes.iter().filter(|n| keys.contains(key(n))), &self.nodes, true);
        let keys = self.selected.iter().map(String::as_str).collect::<HashSet<_>>();
        let tree = self.subtree();
        Some(Removal { roots: self.selected.clone(), direct: capture(&keys), subtree: (tree.len() > keys.len()).then(|| capture(&tree)) })
    }

    pub(super) fn remove(&mut self, subtree: bool, cx: &mut Context<Self>) {
        self.panel = None;
        let Some(removal) = self.removal.take().filter(|_| !self.read_only) else { return };
        let expected = if subtree {
            let Some(expected) = removal.subtree else { return };
            expected
        } else {
            removal.direct
        };
        self.flush_inspector(cx);
        self.send(Method::POST, self.endpoint("removals"), json!({"nodes":removal.roots,"subtree":subtree,"expect":expected}), cx);
    }

    fn can_bypass(&self, n: &Value) -> bool {
        let Some((source, result)) = primary_input(n).and_then(|i| self.input_source(i)) else { return false };
        self.nodes
            .iter()
            .flat_map(|other| array(&other["inputs"]))
            .filter(|i| i["node"] == n["key"])
            .all(|i| matches_role(source, i["role"].as_str().unwrap_or_default(), result))
    }

    pub(super) fn bypass(&mut self, cx: &mut Context<Self>) {
        if !self.realtime() {
            return;
        }
        let drafts = self.selected.iter().filter_map(|id| self.node(id)).filter(|n| n["kind"] == "draft");
        let skip = drafts.clone().any(|n| n["bypass"] != true);
        let changes: Vec<_> = drafts
            .filter(|n| !self.in_run(key(n)) && (n["bypass"] == true) != skip && (!skip || self.can_bypass(n)))
            .map(|n| json!({"key":key(n),"bypass":skip}))
            .collect();
        if changes.is_empty() {
            toast::error(cx, t("canvas.bypass.unavailable"));
            return;
        }
        self.flush_inspector(cx);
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

    pub(super) fn move_to_frame(&mut self, frame: &str, cx: &mut Context<Self>) {
        self.panel = None;
        let nodes: Vec<_> = self
            .selected
            .iter()
            .filter_map(|id| self.node(id))
            .filter_map(|n| {
                let old = n["frame"].as_str().unwrap_or_default();
                (old != frame).then(|| json!({"key":key(n),"frame":frame,"expectFrame":old}))
            })
            .collect();
        if !nodes.is_empty() {
            self.change(json!({"nodes":nodes}), cx);
        }
    }

    pub(super) fn frame(&mut self, cx: &mut Context<Self>) {
        if !self.realtime() {
            return;
        }
        let rect = self.extent(true).map(Rect::around).unwrap_or_else(|| {
            let (x, y) = self.center();
            let (x, y) = self.world(x, y);
            Rect { x: x - 320., y: y - 200., w: 640., h: 400. }
        });
        let title = t_with("canvas.frames.defaultTitle", &[("number", (self.frames.len() + 1).to_string())]);
        let body = json!({"key":new_key(),"members":self.selected,"x":rect.x,"y":rect.y,"w":rect.w,"h":rect.h,"title":title,"color":self.frames.len()%7,"collapsed":false,"locked":false});
        self.send(Method::POST, self.endpoint("frames"), body, cx);
    }

    pub(super) fn mode_request(&self) -> Value {
        let mut body = json!({"layoutVersion":LAYOUT_VERSION,"expectMode":if self.auto {"auto"} else {"free"}});
        if self.auto {
            let visible = layout::visible(&self.nodes, &self.groups, &[], self.manage.solo.as_deref(), self.manage.hide_ungrouped);
            let boxes = layout::arrange(&self.nodes, &visible, None);
            body["mode"] = json!("free");
            body["positions"] = json!({});
            for (id, r) in &boxes {
                body["positions"][id] = json!([r.x.round(), r.y.round()]);
            }
            if self.realtime() {
                let mut frames = Vec::new();
                for f in &self.frames {
                    let Some(outer) =
                        visible.iter().filter(|n| n["frame"] == f["key"]).filter_map(|n| boxes.get(key(n))).copied().reduce(Rect::union)
                    else {
                        continue;
                    };
                    let r = outer.around();
                    frames.push(json!({"key":key(f),"x":r.x.round(),"y":r.y.round(),"w":r.w,"h":r.h,
                        "expect":{"x":f["x"],"y":f["y"],"w":f["w"],"h":f["h"]}}));
                }
                body["frames"] = Value::Array(frames);
            }
        } else {
            body["mode"] = json!("auto");
            body["clearPositions"] = json!(true);
        }
        body["expectPositions"] = json!({});
        for n in self.nodes.iter().filter(|n| layout::positioned(n)) {
            body["expectPositions"][key(n)] = json!([n["x"], n["y"]]);
        }
        body
    }

    pub(super) fn switch_mode(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.busy {
            return;
        }
        self.panel = None;
        let Some(body) = self.mode_change.take() else { return };
        self.flush_inspector(cx);
        self.send(Method::PUT, self.endpoint("layout"), body, cx);
    }

    pub(super) fn tidy(&mut self, how: &str, cx: &mut Context<Self>) {
        if self.auto {
            self.fit(false);
            self.viewport_changed(cx);
            return;
        }
        let mut changes = Vec::new();
        let mut visible = self.visible_nodes();
        visible.retain(|n| (self.selected.is_empty() || self.selected.iter().any(|k| k == key(n))) && !self.locked(n));
        let extent = visible.iter().filter_map(|n| self.boxes.get(key(n))).copied().reduce(Rect::union);
        let Some(rect) = extent else {
            return;
        };
        let layout = layout::arrange(&self.nodes, &visible, None);
        let mut step = 0.;
        if how == "distribute" {
            if visible.len() < 3 {
                return;
            }
            visible.sort_by(|a, b| self.boxes[key(a)].x.total_cmp(&self.boxes[key(b)].x));
            step = (self.boxes[key(visible.last().unwrap())].x - rect.x) / (visible.len() - 1) as f32;
        }
        for (i, node) in visible.into_iter().enumerate() {
            let id = key(node);
            let current = self.boxes[id];
            let (x, y) = match how {
                "left" => (rect.x, current.y),
                "top" => (current.x, rect.y),
                "distribute" => (rect.x + step * i as f32, current.y),
                "middle" => (current.x, rect.y + (rect.h - current.h) / 2.),
                _ => (rect.x + layout[id].x, rect.y + layout[id].y - HEAD),
            };
            if !layout::positioned(node) || num(&node["x"]) != x.round() || num(&node["y"]) != y.round() {
                changes.push(json!({"key":id,"x":x.round(),"y":y.round(),"expectPosition":{"x":node["x"],"y":node["y"]}}));
            }
        }
        if !changes.is_empty() {
            self.flush_inspector(cx);
            self.change(json!({"nodes":changes}), cx);
        }
    }

    pub(super) fn locked(&self, n: &Value) -> bool {
        self.in_run(key(n)) || self.frames.iter().any(|f| f["key"] == n["frame"] && f["locked"] == true)
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.select(self.nodes.iter().filter(|n| self.boxes.contains_key(key(n))).map(|n| key(n).to_owned()).collect(), cx);
    }

    pub(super) fn fit_tree(&mut self) {
        let Some(id) = self
            .selected
            .last()
            .cloned()
            .or_else(|| self.nodes.iter().rev().find(|n| self.boxes.contains_key(key(n))).map(|n| key(n).to_owned()))
        else {
            return;
        };
        let mut seen = HashSet::new();
        let mut current = id.as_str();
        while let Some(parent) = self.node(current).and_then(layout::parent) {
            if !seen.insert(current) {
                break;
            }
            current = parent;
        }
        let root = current.to_owned();
        let selection = std::mem::replace(&mut self.selected, vec![root]);
        self.selected = self.subtree().into_iter().map(str::to_owned).collect();
        self.fit(true);
        self.selected = selection;
    }

    fn follow(&mut self, arrow: &str, cx: &mut Context<Self>) {
        let Some(current) = self.selected.last().and_then(|id| self.node(id)) else {
            return;
        };
        let visible = self.visible_nodes();
        let parents = layout::visible_parents(&self.nodes, &visible);
        let parent = parents.get(key(current)).copied();
        let target = match arrow {
            "left" => parent,
            "right" => visible.iter().copied().find(|n| parents.get(key(n)).copied() == Some(key(current))).map(key),
            _ => {
                let siblings: Vec<_> = visible.into_iter().filter(|n| parents.get(key(n)).copied() == parent).map(key).collect();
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
        if self.planning() {
            if k == "escape" {
                self.dismiss_run(cx);
                self.focus.focus(window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if k == "escape" && self.inspector_focused(window, cx) {
            self.focus.focus(window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.alt {
            return;
        }
        if self.panel == Some(Panel::Help) && !matches!(k, "escape" | "?" | "/") {
            return;
        }
        let command = mods.platform || mods.control;
        if command && !mods.shift && k == "f" && self.panel == Some(Panel::Nodes) && self.manage.list.quick {
            self.quick_find(window, cx);
            cx.stop_propagation();
            return;
        }
        if !self.focus.is_focused(window) || self.inspector_focused(window, cx) || (self.drag.is_some() && k != "escape") {
            return;
        }
        if self.read_only
            && !matches!(k, "escape" | "v" | "h" | "m" | "f" | "0" | "1" | "space" | "a" | "?" | "left" | "right" | "up" | "down")
        {
            return;
        }
        if mods.shift && !matches!((command, k), (true, "g" | "z") | (false, "?" | "/" | "f")) {
            return;
        }
        if !command
            && k == "enter"
            && let [id] = self.selected.as_slice()
            && self.node(id).is_some_and(|n| n["kind"] == "tool")
        {
            self.open_director(id.clone(), cx);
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
            (true, "a") => self.select_all(cx),
            (true, "f") => self.quick_find(window, cx),
            (true, "0") | (false, "f") if !mods.shift => {
                if command {
                    self.fit(false)
                } else {
                    self.fit_tree()
                }
                self.viewport_changed(cx);
            }
            (true, "1") => self.zoom(self.center(), 1., cx),
            (false, "enter") => self.focus_inspector(window, cx),
            (true, "enter")
                if self.owner()
                    && self.selected.last().and_then(|id| self.node(id)).is_some_and(|n| n["kind"] == "draft" && n["bypass"] != true) =>
            {
                if self.selected.len() > 1 {
                    let id = self.selected.last().unwrap().clone();
                    self.select(vec![id], cx);
                    self.focus_inspector(window, cx);
                    self.focus.focus(window, cx);
                }
                self.generate_selected(cx)
            }
            (false, "left" | "right" | "up" | "down") if self.auto => self.follow(k, cx),
            (false, "b") => self.bypass(cx),
            (false, "c") => self.toggle_comments(cx),
            (false, "v" | "h") => self.choose_pointer(k == "h", cx),
            (false, "m") => self.minimap = !self.minimap,
            (false, "f") if mods.shift => self.frame(cx),
            (false, "space") => self.space = true,
            (false, "?") | (false, "/") if k == "?" || mods.shift => self.open_panel(Panel::Help, window, cx),
            (false, "backspace" | "delete") if !self.selected.is_empty() => self.open_panel(Panel::Remove, window, cx),
            (false, "tab") | (true, "l") if !self.selected.is_empty() => self.continue_from(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}
