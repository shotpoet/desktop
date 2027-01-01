//! 节点、连线、批量编辑与画框

mod placement;
mod removal;
mod tidy;
mod watch;
pub(super) use placement::{Branch, Landing};
pub(super) use removal::{Members, Removal};
pub(super) use tidy::{Arrange, Tidy};
pub(super) use watch::Watch;

use super::inspector::sources::{matches_role, primary_input};
use super::*;
use crate::store::chat::FileKind;
use shotpoet_core::api::models::{InputMode, Kind};

fn nonempty(v: &Value) -> Option<&str> {
    v.as_str().filter(|text| !text.is_empty())
}

pub(super) fn display_name(out: &Value) -> Option<&str> {
    nonempty(&out["label"]).or_else(|| nonempty(&out["title"]))
}

pub(super) fn translated(prefix: &str, operation: &str, fallback: &str) -> String {
    let key = format!("{prefix}.{operation}");
    let text = t(&key);
    if text == key { t(fallback) } else { text }
}

pub(super) fn output_matches(out: &Value, query: &str) -> bool {
    ["id", "title", "label"].into_iter().any(|k| out[k].as_str().is_some_and(|s| s.to_lowercase().contains(query)))
}

/// 去掉图片、视频与音频文件名的扩展名
fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() && !matches!(FileKind::of(name, ""), None | Some(FileKind::Text)) => stem,
        _ => name,
    }
}

pub(super) fn custom_title(n: &Value) -> Option<&str> {
    if n["cut"].is_object() {
        return nonempty(&n["cut"]["name"]);
    }
    if let Some(name) = nonempty(&n["name"]) {
        return Some(name);
    }
    if n["kind"] == "asset" {
        let upload = &n["upload"];
        return [&upload["output"]["label"], &upload["generation"]["title"], &upload["output"]["title"], &upload["title"]]
            .into_iter()
            .find_map(nonempty)
            .map(stem);
    }
    if n["kind"] == "script" {
        return nonempty(&n["script"]["title"]);
    }
    let generation = &n["generation"];
    let selected = &generation["outputs"][n["chosen"].as_u64().unwrap_or_default() as usize];
    display_name(selected).or_else(|| nonempty(&generation["title"]))
}

pub(super) fn title(n: &Value) -> String {
    if let Some(name) = custom_title(n) {
        return name.to_owned();
    }
    let base = match media(n) {
        "text" => "canvas.text.new",
        "script" => "canvas.script.new",
        "tool" if n["cut"].is_object() => "canvas.labels.cut",
        "tool" => "canvas.director.label",
        "video" => "common.video",
        "audio" => "common.audio",
        _ => "common.image",
    };
    let label = t(base);
    if n["kind"] == "draft" { format!("{} · {}", label, t("canvas.labels.draft")) } else { label }
}

pub(super) fn can_feed(node: &Value) -> bool {
    match node["kind"].as_str() {
        Some("text" | "script" | "draft") => true,
        Some("asset") => {
            let out = output(node);
            out["deletedAt"].is_null() && out["file"].as_str().is_some_and(|file| !file.is_empty())
        }
        Some("generation") => array(&node["generation"]["outputs"]).iter().any(|out| out["deletedAt"].is_null()),
        _ => false,
    }
}

pub(super) fn input(node: &Value) -> Value {
    let role = match media(node) {
        "text" | "script" => "prompt",
        "audio" => "audio",
        "video" => "video",
        _ => "ref",
    };
    let index = layout::output_index(node);
    json!({"node":key(node),"role":role,"index":index})
}

impl Canvas {
    pub(super) fn selection_camera(&self) -> Option<XY> {
        let r = self.extent(true)?;
        let (x, y) = self.screen(r.x, r.y);
        let area = self.overlay_area();
        let w = r.w * self.scale;
        let h = r.h * self.scale + HEAD;
        // 大于视口的节点保留当前正在查看的部分
        let fit = |at: f32, start: f32, room: f32| {
            let near = start + 12.;
            let far = start + room - 12.;
            at.clamp(near.min(far), near.max(far))
        };
        let spot = Rect { x: fit(x, area.x, area.w - w), y: fit(y - HEAD, area.y, area.h - h), w, h };
        let spot = self.place_overlay(area, spot);
        let (dx, dy) = (spot.x - x, spot.y - (y - HEAD));
        (dx.abs() >= 0.5 || dy.abs() >= 0.5).then_some((self.camera.0 + dx, self.camera.1 + dy))
    }

    pub(super) fn bring_into_view(&mut self) {
        if let Some(camera) = self.selection_camera() {
            self.camera = camera;
        }
    }

    pub(super) fn add_menu(&mut self, sources: Vec<String>, anchor: Option<XY>, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.panel = Some(Panel::Add);
        self.sources = sources;
        self.anchor = anchor;
        self.branch = None;
        self.wire_drop = None;
        if self.realtime() {
            self.fetch_fixed_models(cx);
        }
        cx.notify();
    }

    /// 在 `at` 处列出可以生成的类型，选定后新节点按来源排到空位
    pub(super) fn branch_menu(&mut self, sources: Vec<String>, at: XY, first: bool, group: Option<Rect>, cx: &mut Context<Self>) {
        let sources: Vec<_> = sources.into_iter().filter(|id| self.node(id).is_some_and(can_feed)).collect();
        if sources.is_empty() {
            return;
        }
        self.add_menu(sources, None, cx);
        self.branch = self.panel.map(|_| Branch { at, first, group });
    }

    pub(super) fn continue_from(&mut self, cx: &mut Context<Self>) {
        self.continue_keys(self.selected.clone(), false, cx);
    }

    pub(super) fn usable_selection(&self) -> usize {
        self.selected.iter().filter(|id| self.node(id).is_some_and(can_feed)).count()
    }

    pub(super) fn continue_keys(&mut self, sources: Vec<String>, first: bool, cx: &mut Context<Self>) {
        self.sources = sources.into_iter().filter(|id| self.node(id).is_some_and(can_feed)).collect();
        self.anchor = None;
        let Some(kind) = self.continuation_kind(&self.sources) else { return };
        self.create_node(kind, None, first, cx);
    }

    pub(super) fn continuation_kind(&self, sources: &[String]) -> Option<&'static str> {
        let source = self.primary_source(sources)?;
        let video = media(source) == "video" || sources.iter().any(|id| self.node(id).is_some_and(|n| media(n) == "audio"));
        Some(if video { "video" } else { "image" })
    }

    pub(super) fn main_source(&self) -> Option<&Value> {
        self.primary_source(&self.sources)
    }

    fn primary_source(&self, sources: &[String]) -> Option<&Value> {
        sources.iter().filter_map(|id| self.node(id)).filter(|n| media(n) != "tool").max_by_key(|n| match media(n) {
            "image" | "video" => 3,
            "audio" => 2,
            _ => 1,
        })
    }

    pub(super) fn create(&mut self, kind: &str, role: Option<&str>, cx: &mut Context<Self>) {
        let first = self.panel == Some(Panel::Add) && self.branch.is_some_and(|branch| branch.first);
        self.create_node(kind, role, first, cx);
    }

    fn create_node(&mut self, kind: &str, role: Option<&str>, first: bool, cx: &mut Context<Self>) {
        if self.read_only || (!self.realtime() && !matches!(kind, "image" | "video")) {
            return;
        }
        if matches!(kind, "text" | "script") {
            let mut body = json!({});
            let mut inputs = vec![];
            if let Some(source) = self.main_source() {
                if !self.owner() {
                    return;
                }
                if kind == "script" && media(source) == "video" {
                    self.prepare_watch(cx);
                    return;
                }
                let mut link = input(source);
                if media(source) == "video" && source["kind"] != "asset" {
                    link["role"] = json!("ref")
                }
                inputs.push(link);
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
            if let Some(action) = follow {
                self.place_and_run(body, action, json!({"language":crate::i18n::language().code()}), cx);
            } else {
                self.place(body, cx);
            }
            return;
        }
        let role = if kind == "audio" {
            let Some(operation) = role.or_else(|| self.new_audio_operation()) else { return };
            Some(operation)
        } else {
            role
        };
        let body = self.continuation_draft(&self.sources, kind, role, cx);
        if (kind == "audio" || body["draft"]["videoEdit"].is_object()) && body["draft"]["model"].as_str().is_none_or(str::is_empty) {
            return;
        }
        self.place_branch(body, if first && self.auto { Placement::First } else { Placement::Append }, cx);
    }

    pub(super) fn continuation_draft(&self, sources: &[String], kind: &str, role: Option<&str>, cx: &App) -> Value {
        let mut inputs: Vec<_> = sources.iter().filter_map(|id| self.node(id)).filter(|n| media(n) != "tool").map(input).collect();
        let main = self.primary_source(sources);
        let mut draft = self.default_draft(kind, cx);
        if let Some(operation) = role.filter(|op| kind == "audio" || Self::VIDEO_EDITS.contains(op)) {
            let field = if kind == "audio" { "audio" } else { "videoEdit" };
            draft["model"] = json!("");
            draft[field] = json!({"operation":operation});
            inputs.sort_by_key(|i| i["role"] != "video");
        } else {
            // 引用整个画框时按框内的先后引用，作为尾帧时以最后一张为主来源
            let ordered = self.branch_group().is_some() && role != Some("end");
            let main_key = main.map(key).filter(|_| !ordered).unwrap_or_default();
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
            let mut yielded = false;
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
                let chosen = role.filter(|role| index == 0 && matches_role(source, role, result)).unwrap_or(default);
                yielded |= default == "start" && chosen != "start";
                item["role"] = json!(chosen);
            }
            if kind == "video" {
                // 主来源让出的首帧由下一张参考图接替，接替的这张排到最前
                if yielded
                    && !ordered
                    && let Some(index) = inputs.iter().skip(1).position(|i| i["role"] == "ref")
                {
                    inputs[index + 1]["role"] = json!("start");
                    inputs[..=index + 1].rotate_right(1);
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
        let mut body = json!({"kind":"draft", "draft":draft, "inputs":inputs});
        inspector::wiring::filter_inputs(&mut body);
        self.normalize_draft(&mut body, cx);
        body
    }

    pub(super) fn change(&mut self, mut body: Value, cx: &mut Context<Self>) {
        body["layoutVersion"] = json!(LAYOUT_VERSION);
        self.send(Method::PATCH, self.endpoint("nodes"), body, cx);
    }

    pub(super) fn subtree(&self) -> HashSet<&str> {
        self.subtree_from(self.selected.iter().map(String::as_str))
    }

    fn subtree_from<'a>(&'a self, roots: impl IntoIterator<Item = &'a str>) -> HashSet<&'a str> {
        let mut keys: HashSet<_> = roots.into_iter().collect();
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

    fn can_bypass(&self, n: &Value) -> bool {
        let Some((source, result)) = primary_input(n).and_then(|i| self.input_source(i)) else { return false };
        self.nodes
            .iter()
            .flat_map(|other| array(&other["inputs"]))
            .filter(|i| i["node"] == n["key"])
            .all(|i| matches_role(source, i["role"].as_str().unwrap_or_default(), result))
    }

    pub(super) fn can_set_bypass(&self, node: &Value, skip: bool) -> bool {
        (node["bypass"] == true) != skip && !self.in_run(key(node)) && (!skip || self.can_bypass(node))
    }

    pub(super) fn bypass(&mut self, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() || self.board.is_empty() {
            return;
        }
        let mut drafts = self.selected.iter().filter_map(|id| self.node(id)).filter(|n| n["kind"] == "draft");
        if drafts.clone().next().is_none() {
            return;
        }
        let skip = drafts.clone().any(|n| n["bypass"] != true);
        let changes: Vec<_> = drafts
            .clone()
            .filter(|n| self.can_set_bypass(n, skip))
            .map(|n| {
                let edit = self.copy_fields(n);
                json!({"key":key(n),"bypass":skip,"expect":{"draft":edit["draft"],"inputs":edit["inputs"]}})
            })
            .collect();
        if changes.is_empty() {
            let locked = drafts.any(|node| self.in_run(key(node)));
            toast::error(cx, t(if locked { "canvas.run.locked" } else { "canvas.bypass.unavailable" }));
            return;
        }
        self.flush_inspector(cx);
        self.send_bypass(changes, cx);
    }

    pub(super) fn mode_request(&self) -> Value {
        let mut body = json!({"layoutVersion":LAYOUT_VERSION,"expectMode":if self.auto {"auto"} else {"free"}});
        if self.auto {
            body["mode"] = json!("free");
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

    // 确认切换时按最新节点排版，隐藏编组和折叠画框的成员也保存位置
    fn free_positions(&self, body: &mut Value) {
        let (boxes, rects) = layout::unfolded(&self.nodes, &self.frames);
        // 以首个可见节点为基准整体平移
        let anchor = if self.nodes.len() != self.boxes.len() {
            layout::placement_order(&self.nodes, &self.visible_nodes(), &self.frames).into_iter().next()
        } else {
            None
        };
        let (dx, dy) = anchor
            .and_then(|id| self.boxes.get(&id).zip(boxes.get(&id)))
            .map_or((0., 0.), |(shown, full)| (shown.x - full.x, shown.y - full.y));
        let move_rect = |r: Rect| Rect { x: (r.x + dx + 0.5).floor(), y: (r.y + dy + 0.5).floor(), ..r };
        body["positions"] = json!({});
        for (id, r) in boxes {
            let pos = move_rect(r);
            body["positions"][id] = json!([pos.x, pos.y]);
        }
        if self.realtime() {
            let mut frames = Vec::new();
            for f in &self.frames {
                let Some(&r) = rects.get(key(f)) else { continue };
                frames.push(manage::frames::geometry(f, Some(move_rect(r))));
            }
            body["frames"] = Value::Array(frames);
        }
    }

    pub(super) fn switch_mode(&mut self, cx: &mut Context<Self>) {
        if self.read_only || self.busy {
            return;
        }
        self.panel = None;
        let Some(mut body) = self.mode_change.take() else { return };
        if self.auto {
            self.free_positions(&mut body);
        }
        self.flush_inspector(cx);
        self.send(Method::PUT, self.endpoint("layout"), body, cx);
    }

    /// 对齐只移动坐标。实时画布同时核对未移动的基准节点、各节点所属画框和画框锁定状态
    pub(super) fn placement_changes(&self, targets: Vec<(&Value, f64, f64)>) -> Option<Value> {
        let mut changed = false;
        let mut involved = HashSet::new();
        let mut nodes = vec![];
        for (node, x, y) in targets {
            let moved = node["x"].as_f64() != Some(x) || node["y"].as_f64() != Some(y);
            if !moved && !self.realtime() {
                continue;
            }
            let mut patch = json!({"key":key(node),"expectPosition":{"x":node["x"],"y":node["y"]}});
            if self.realtime() {
                let frame = node["frame"].as_str().unwrap_or_default();
                if !frame.is_empty() {
                    involved.insert(frame);
                }
                patch["expectFrame"] = json!(frame);
            }
            if moved {
                changed = true;
                patch["x"] = json!(x);
                patch["y"] = json!(y);
            }
            nodes.push(patch);
        }
        if !changed {
            return None;
        }
        let frames =
            self.frames.iter().filter(|f| involved.contains(key(f))).map(|f| manage::frames::geometry(f, None)).collect::<Vec<_>>();
        Some(json!({"nodes":nodes,"frames":frames}))
    }

    pub(super) fn locked(&self, n: &Value) -> bool {
        self.in_run(key(n)) || self.pinned(n)
    }

    /// 位置只受所在画框的锁定限制，等待生成的节点仍可移动
    pub(super) fn pinned(&self, n: &Value) -> bool {
        self.frames.iter().any(|f| f["key"] == n["frame"] && f["locked"] == true)
    }

    pub(super) fn select_all(&mut self, cx: &mut Context<Self>) {
        self.select(self.nodes.iter().filter(|n| self.boxes.contains_key(key(n))).map(|n| key(n).to_owned()).collect(), cx);
    }

    pub(super) fn fit_tree(&mut self) {
        if let Some(rect) = self.tree_extent() {
            (self.camera, self.scale) = self.framing(rect);
        }
    }

    pub(super) fn show_tree(&mut self, cx: &mut Context<Self>) {
        if let Some(rect) = self.tree_extent() {
            self.glide_to(self.framing(rect), cx);
        }
    }

    fn tree_extent(&self) -> Option<Rect> {
        let Some(mut current) = self.selected.last().map(String::as_str).or_else(|| {
            self.nodes
                .iter()
                .filter(|n| n["kind"] == "generation" && self.boxes.contains_key(key(n)))
                .max_by_key(|n| n["createdAt"].as_i64())
                .map(key)
        }) else {
            return self.extent(false);
        };
        let mut seen = HashSet::new();
        while let Some(parent) = self.node(current).and_then(layout::parent) {
            if !seen.insert(current) {
                break;
            }
            current = parent;
        }
        // 取景包括树中可见节点直接引用的素材和文字
        self.subtree_from([current])
            .into_iter()
            .filter_map(|id| {
                let rect = *self.boxes.get(id)?;
                let inputs = self.edge_inputs(self.node(id)?);
                Some(inputs.iter().filter_map(|i| self.boxes.get(i["node"].as_str()?).copied()).fold(rect, Rect::union))
            })
            .reduce(Rect::union)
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

    // 菜单和对话框打开时，按键和系统编辑命令都不作用于背后的节点
    pub(super) fn canvas_shortcuts(&self) -> bool {
        match self.panel {
            None => true,
            Some(Panel::Nodes) => !self.manage.list.quick,
            _ => false,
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
        if k == "escape" && self.cancel_drag(cx) {
            cx.stop_propagation();
            return;
        }
        if k == "escape" && self.inspector_focused(window, cx) {
            self.inspector.typed = false;
            self.focus.focus(window, cx);
            cx.stop_propagation();
            return;
        }
        if mods.alt {
            return;
        }
        let command = mods.platform || mods.control;
        if command && !mods.shift && k == "f" && self.panel == Some(Panel::Nodes) && self.manage.list.quick {
            self.quick_find(window, cx);
            cx.stop_propagation();
            return;
        }
        let toggle_help = self.panel == Some(Panel::Help) && !command && (k == "?" || (mods.shift && k == "/"));
        if !self.canvas_shortcuts() && !toggle_help {
            return;
        }
        let panel_history = !self.inspector.typed && (k == "z" || (!cfg!(target_os = "macos") && k == "y"));
        let from_panel = ((k == "d" && !mods.shift) || panel_history)
            && (if cfg!(target_os = "macos") { mods.platform } else { mods.control })
            && self.composer_shortcuts(window, cx);
        if (!from_panel && (!self.focus.is_focused(window) || self.inspector_focused(window, cx))) || (self.drag.is_some() && k != "escape")
        {
            return;
        }
        if event.is_held && !matches!(k, "left" | "right" | "up" | "down" | "space") && !(command && matches!(k, "z" | "y")) {
            return;
        }
        if self.read_only
            && !matches!(k, "escape" | "v" | "h" | "m" | "f" | "0" | "1" | "space" | "a" | "?" | "/" | "left" | "right" | "up" | "down")
        {
            return;
        }
        if mods.shift && !matches!((command, k), (true, "g" | "z") | (false, "?" | "/" | "f" | "escape")) {
            return;
        }
        match (command, k) {
            (_, "escape") => {
                if self.dismiss_live(cx) {
                    return;
                }
                if self.panel.take().is_none() && !self.cutter.deselect() && !self.dismiss_group_overlay() {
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
                    self.show(false, cx)
                } else {
                    self.show_tree(cx)
                }
            }
            (true, "1") => self.zoom(self.center(), 1., cx),
            (false, "enter") => {
                let Some(id) = self.selected.last().cloned() else { return };
                let Some(node) = self.node(&id) else { return };
                if node["cut"].is_object() {
                    self.open_cut_node(&id, window, cx);
                    return;
                }
                let director = node["kind"] == "tool";
                if self.selected.len() > 1 {
                    let version = self.owner() && node["kind"] == "generation" && node["generation"]["sending"] != true;
                    if !director && !version && !matches!(media(node), "text" | "script") {
                        return;
                    }
                    self.select(vec![id.clone()], cx);
                    self.bring_into_view();
                }
                if director {
                    self.open_director(id, cx);
                } else {
                    self.focus_inspector(window, cx);
                }
            }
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
            (false, "m") if self.size.0 >= 768. => self.toggle_map(cx),
            (false, "f") if mods.shift => self.create_frame(None, cx),
            (false, "space") => self.space = true,
            (false, "?") | (false, "/") if k == "?" || mods.shift => self.open_panel(Panel::Help, window, cx),
            (false, "backspace" | "delete") => {
                if !self.cut_selected_edge(window, cx) {
                    if self.selected.is_empty() {
                        return;
                    }
                    self.open_panel(Panel::Remove, window, cx);
                }
            }
            (false, "tab") | (true, "l") if !self.selected.is_empty() => self.continue_from(cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}
