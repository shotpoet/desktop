//! 复制与模板共用节点、内部引用和画框的转换规则

use super::*;

enum Placement {
    Center(XY),
    Below,
    Drag(XY),
    Fork(EntityId),
}

pub(super) struct Paste {
    clip: Value,
    center: XY,
    count: u32,
}

fn valid_pieces(clip: &Value) -> bool {
    let clipboard = clip["type"] == "shotpoet-canvas";
    let mut ids = HashSet::new();
    let valid_id = |v: &Value| v.as_str().is_some_and(|id| !id.is_empty());
    let point = |v: &Value| layout::positioned(v) && num(&v["x"]).is_finite() && num(&v["y"]).is_finite();
    let size = |v: &Value| ["w", "h"].iter().all(|&k| num(&v[k]) > 0. && num(&v[k]).is_finite());
    if array(&clip["nodes"]).is_empty() || !(clip["frames"].is_array() || !clipboard && clip["frames"].is_null()) {
        return false;
    }
    for n in array(&clip["nodes"]) {
        if !valid_id(&n["id"])
            || !ids.insert(&n["id"])
            || !point(n)
            || ((clipboard || n.get("w").is_some() || n.get("h").is_some()) && !size(n))
        {
            return false;
        }
        if !(n["inputs"].is_array() || !clipboard && n["inputs"].is_null())
            || array(&n["inputs"]).iter().any(|input| !valid_id(&input["node"]))
        {
            return false;
        }
        let draft = n["draft"]["prompt"].is_array() && matches!(n["draft"]["kind"].as_str(), Some("image" | "video" | "audio"));
        let valid = match n["kind"].as_str() {
            Some("asset") if clipboard => valid_id(&n["asset"]),
            Some("tool") if clipboard => n["scene"]["items"].is_array() && n["scene"]["cameras"].is_array(),
            Some("text" | "script") => n["text"].is_string(),
            Some("draft") => draft,
            None if !clipboard => n["text"].is_string() != draft,
            _ => false,
        };
        if !valid {
            return false;
        }
    }
    ids.clear();
    array(&clip["frames"]).iter().all(|f| valid_id(&f["id"]) && ids.insert(&f["id"]) && point(f) && size(f))
}

// 连续粘贴以本轮首次粘贴的画布坐标为准
fn paste_target(last: &mut Option<Paste>, clip: &Value, center: XY) -> XY {
    const STEP: f32 = 40.;
    if let Some(previous) = last
        && previous.clip == *clip
        && (previous.center.0 - center.0).hypot(previous.center.1 - center.1) < STEP
    {
        previous.count += 1;
        let shift = previous.count as f32 * STEP;
        return (previous.center.0 + shift, previous.center.1 + shift);
    }
    *last = Some(Paste { clip: clip.clone(), center, count: 0 });
    center
}

fn piece_rect(item: &Value, node: &Value, placement: &Placement) -> Rect {
    let (w, h) = if item["w"].is_number() && item["h"].is_number() {
        (num(&item["w"]), num(&item["h"]))
    } else if matches!(placement, Placement::Center(_)) {
        // 模板节点不保存尺寸，按网站的默认正方形计算居中和画框归属
        (350., 350.)
    } else {
        return Rect::from_node(node);
    };
    Rect { x: num(&item["x"]), y: num(&item["y"]), w, h }
}

fn remap(piece: &mut Value, targets: &HashMap<String, String>, external: &HashSet<&str>, replaced: &HashSet<&str>) {
    let previous = array(&piece["inputs"]);
    let mut kept: Vec<_> = previous
        .iter()
        .filter(|item| item["node"].as_str().is_some_and(|k| targets.contains_key(k) || external.contains(k)))
        .cloned()
        .collect();
    if piece["draft"].is_object() {
        let mut prompt = piece["draft"]["prompt"].clone();
        inspector::prompt::remap_copied(&mut prompt, previous, &kept);
        if let Some(parts) = prompt.as_array_mut() {
            parts.dedup_by(|next, previous| match (next, previous) {
                (Value::String(next), Value::String(previous)) => {
                    previous.push_str(next);
                    true
                }
                _ => false,
            });
        }
        // 内部连线换标识时仍指向原片。原片被替换或移除时清掉对应的点选位置
        let changed = previous
            .iter()
            .find(|link| link["role"] == "video")
            .is_some_and(|link| !kept.contains(link) || link["node"].as_str().is_some_and(|id| replaced.contains(id)));
        if changed && let Some(edit) = piece["draft"].get_mut("videoEdit").and_then(Value::as_object_mut) {
            edit.remove("points");
        }
        piece["draft"]["prompt"] = prompt;
    }
    for item in &mut kept {
        if let Some(id) = item["node"].as_str().and_then(|k| targets.get(k)) {
            if item["node"] != *id || !external.contains(id.as_str()) {
                item["index"] = json!(0);
            }
            item["node"] = json!(id);
        }
    }
    if kept.is_empty()
        && let Some(obj) = piece.as_object_mut()
    {
        obj.remove("bypass");
    }
    piece["inputs"] = Value::Array(kept);
}

fn clip_text(clip: &Value) -> String {
    array(&clip["nodes"])
        .iter()
        .map(|n| n["text"].as_str().map_or_else(|| panels::prompt_text(&n["draft"]), |s| s.trim().to_owned()))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

pub(super) fn can_duplicate_as_draft(node: &Value) -> bool {
    node["generation"].is_object() && node["generation"]["sending"] != true && !inspector::tool(node)
}

impl Canvas {
    fn pieces(&self, template: bool, framed: Option<&str>, dragged: Option<&HashMap<String, Rect>>) -> Value {
        let mut pieces = vec![];
        let membership = self.pending_membership();
        let mut members: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| match (framed, dragged) {
                (Some(frame), _) => manage::member_frame(node, &membership) == Some(frame),
                (_, Some(nodes)) => nodes.contains_key(key(node)),
                _ => self.selected.iter().any(|k| k == key(node)),
            })
            .collect();
        members.sort_by_key(|n| (n["order"].as_i64(), n["createdAt"].as_i64(), key(n)));
        let expanded = (self.auto && self.nodes.len() != self.boxes.len()).then(|| layout::unfolded(&self.nodes, &self.frames));
        let mut unplaced = None;
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        // 完整画框按原选区判定，模板中的引用仅保留实际保存的节点
        let selected: HashSet<_> = members.iter().copied().map(key).collect();
        for n in members {
            let r = expanded
                .as_ref()
                .and_then(|(nodes, _)| nodes.get(key(n)).copied())
                .or_else(|| self.placed_rect(n, &mut sizes))
                .or_else(|| unplaced.get_or_insert_with(|| layout::unfolded(&self.nodes, &[]).0).get(key(n)).copied())
                .unwrap_or_else(|| sizes.rect(n));
            let mut item = json!({"id":key(n),"x":r.x,"y":r.y,"inputs":array(&n["inputs"])});
            let fields = self.copy_fields(n);
            match n["kind"].as_str() {
                Some("text" | "script") => {
                    item["text"] = fields["text"].clone();
                    if !template && fields["script"].is_object() {
                        item["script"] = fields["script"].clone();
                    }
                }
                Some("tool") if !template && n["scene"].is_object() => {
                    item["scene"] = n["scene"].clone();
                    item["inputs"] = json!([]);
                }
                Some("draft" | "generation") if !inspector::tool(n) => {
                    let (draft, inputs) = inspector::copied_draft(n["kind"].as_str().unwrap_or_default(), &fields);
                    item["draft"] = draft;
                    item["inputs"] = inputs;
                    if n["bypass"] == true {
                        item["bypass"] = json!(true);
                    }
                }
                Some("asset") if !template && output(n)["id"].is_string() && output(n)["pending"] != true => {
                    item["asset"] = output(n)["id"].clone();
                    item["inputs"] = json!([]);
                }
                _ => continue,
            }
            if matches!(n["kind"].as_str(), Some("text" | "script")) && n["width"].is_number() {
                item["width"] = n["width"].clone();
                item["height"] = n["height"].clone();
            }
            if !template {
                item["kind"] = if item["draft"].is_object() { json!("draft") } else { n["kind"].clone() };
                if let Some(frame) = manage::member_frame(n, &membership) {
                    item["frame"] = json!(frame);
                }
                item["w"] = json!(r.w);
                item["h"] = json!(r.h);
            }
            pieces.push(item);
        }
        let ids: HashMap<String, String> = pieces.iter().filter_map(|n| n["id"].as_str().map(|s| (s.to_owned(), s.to_owned()))).collect();
        let mut frames = vec![];
        for frame in &self.frames {
            let members: HashSet<_> =
                self.nodes.iter().filter(|n| manage::member_frame(n, &membership) == Some(key(frame))).map(key).collect();
            if framed != Some(key(frame)) && (members.len() < 2 || !members.is_subset(&selected)) {
                continue;
            }
            let r = if self.auto {
                let rects = expanded.as_ref().map_or(&self.frame_boxes, |(_, rects)| rects);
                let Some(&r) = rects.get(key(frame)) else { continue };
                r
            } else {
                manage::frames::bounds(&self.current_frame(frame))
            };
            frames.push(json!({"id":key(frame),"title":frame["title"],"color":frame["color"],"x":r.x,"y":r.y,"w":r.w,"h":r.h}));
            for item in pieces.iter_mut().filter(|item| item["id"].as_str().is_some_and(|k| members.contains(k))) {
                item["frame"] = frame["key"].clone();
            }
        }
        if template {
            let top_left = pieces.iter().chain(&frames).map(Rect::from_node).reduce(Rect::union).unwrap_or_default();
            for item in &mut pieces {
                remap(item, &ids, &HashSet::new(), &HashSet::new());
            }
            for item in pieces.iter_mut().chain(&mut frames) {
                item["x"] = json!(num(&item["x"]) - top_left.x);
                item["y"] = json!(num(&item["y"]) - top_left.y);
            }
            json!({"nodes":pieces,"frames":frames})
        } else {
            json!({"type":"shotpoet-canvas","version":1,"board":self.board,"nodes":pieces,"frames":frames})
        }
    }

    pub(super) fn save_template(&mut self, frame: Option<&str>, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let content = self.pieces(true, frame, None);
        if array(&content["nodes"]).is_empty() {
            toast::error(cx, t("canvas.templates.empty"));
            return;
        }
        self.panel = None;
        self.anchor = None;
        let title = frame.and_then(|id| self.frames.iter().find(|f| key(f) == id)).and_then(|f| f["title"].as_str()).unwrap_or_default();
        self.create_template(title.to_owned(), content, cx);
    }

    fn create_template(&mut self, name: String, content: Value, cx: &mut Context<Self>) {
        let name: String = name.trim().chars().take(60).collect();
        self.send(Method::POST, "/api/canvas/templates".into(), json!({"name":name,"content":content}), cx);
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        self.copy_pieces(None, cx);
    }

    pub(super) fn copy_pieces(&mut self, frame: Option<&str>, cx: &mut Context<Self>) {
        let clip = self.pieces(false, frame, None);
        if array(&clip["nodes"]).is_empty() {
            return;
        }
        self.last_paste = None;
        let text = clip_text(&clip);
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, clip));
        self.panel = None;
        self.anchor = None;
        cx.notify();
    }

    // 菜单粘贴使用菜单打开处，键盘粘贴使用画布上的指针位置
    fn paste_center(&self) -> XY {
        let point = if matches!(self.panel, Some(Panel::Add | Panel::Menu)) {
            self.anchor
        } else {
            self.room.point.filter(|&(x, y)| x >= 0. && y >= 0. && x < self.size.0 - self.inspector_width() && y < self.size.1)
        };
        point.unwrap_or((self.size.0 * 0.5, self.size.1 * 0.5))
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(clip) = item.metadata().and_then(|s| serde_json::from_str::<Value>(s).ok())
            && clip["type"] == "shotpoet-canvas"
        {
            if clip["version"] != 1 {
                return toast::error(cx, t("canvas.batch.failed"));
            }
            self.anchor = Some(self.paste_center());
            self.insert_pieces(&clip, cx);
            return;
        }
        if let Some(files) = self.pasted_files(&item, cx) {
            self.upload_files(files, self.paste_center(), cx);
        } else if let Some(text) = item.text().filter(|s| !s.trim().is_empty()) {
            self.anchor = Some(self.paste_center());
            self.place(json!({"kind":"text","text":text,"inputs":[]}), cx);
        }
    }

    pub(super) fn duplicate(&mut self, drag: Option<(XY, &HashMap<String, Rect>)>, cx: &mut Context<Self>) {
        if drag.is_none()
            && let [id] = self.selected.as_slice()
            && let Some(node) = self.node(id)
        {
            if node["kind"] == "asset" {
                return;
            }
            if node["kind"] == "generation" {
                if self.read_only
                    || self.denied
                    || self.board.is_empty()
                    || self.client(cx).workspace_gone()
                    || !can_duplicate_as_draft(node)
                {
                    return;
                }
                let (draft, inputs) = inspector::copied_draft("generation", &self.copy_fields(node));
                let order = node["order"].as_i64().unwrap_or_default().saturating_add(1);
                let mut body = json!({"kind":"draft","draft":draft,"inputs":inputs,"order":order});
                self.normalize_draft(&mut body, cx);
                self.anchor = None;
                return self.place_branch(body, super::Placement::Version(id.clone()), cx);
            }
        }
        let clip = self.pieces(false, None, drag.map(|(_, nodes)| nodes));
        if !array(&clip["nodes"]).is_empty() {
            self.insert_as(&clip, drag.map_or(Placement::Below, |(offset, _)| Placement::Drag(offset)), cx);
        }
    }

    pub(super) fn insert_pieces(&mut self, clip: &Value, cx: &mut Context<Self>) {
        let (x, y) = self.anchor.unwrap_or((self.size.0 * 0.5, self.size.1 * 0.5));
        self.insert_as(clip, Placement::Center(self.world(x, y)), cx);
    }

    pub(super) fn insert_fork(&mut self, clip: &Value, id: EntityId, cx: &mut Context<Self>) {
        self.insert_as(clip, Placement::Fork(id), cx);
    }

    fn insert_as(&mut self, clip: &Value, mut placement: Placement, cx: &mut Context<Self>) {
        let pieces = array(&clip["nodes"]);
        let frames = array(&clip["frames"]);
        if self.read_only || self.denied || self.board.is_empty() || self.client(cx).workspace_gone() {
            return;
        }
        if !valid_pieces(clip) {
            return toast::error(cx, t("canvas.batch.failed"));
        }
        if let Placement::Center(center) = &mut placement
            && clip["type"] == "shotpoet-canvas"
        {
            *center = paste_target(&mut self.last_paste, clip, *center);
        }
        let same = clip["board"] == self.board;
        let external: HashSet<_> = self.nodes.iter().filter(|_| same).map(key).collect();
        let mut targets = HashMap::new();
        let mut changed_assets = HashSet::new();
        let mut nodes = vec![];
        let mut boxes = vec![];
        for item in pieces {
            let Some(id) = item["id"].as_str() else { return };
            let mut node = if item["kind"] == "asset" {
                let asset = item["asset"].as_str().unwrap_or_default();
                // 同画布优先沿用原节点，协作者替换素材后仍然连到这个节点
                if same && let Some(node) = self.node(id).filter(|n| n["kind"] == "asset" && output(n)["pending"] != true) {
                    if output(node)["id"] != asset {
                        changed_assets.insert(id);
                    }
                    targets.insert(id.to_owned(), id.to_owned());
                    continue;
                }
                let existing = self
                    .nodes
                    .iter()
                    .find(|n| n["kind"] == "asset" && output(n)["id"] == asset)
                    .or_else(|| self.pending_nodes().find(|n| n["asset"] == asset && !key(n).is_empty()));
                if let Some(found) = existing {
                    targets.insert(id.to_owned(), key(found).to_owned());
                    continue;
                }
                if !self.owner() {
                    continue;
                }
                json!({"kind":"asset","asset":asset})
            } else if item["kind"] == "tool" {
                json!({"kind":"tool","scene":item["scene"]})
            } else if let Some(text) = item["text"].as_str().filter(|_| item["kind"] != "draft") {
                let mut n = json!({"kind":if item["kind"]=="script"{"script"}else{"text"},"text":text});
                if n["kind"] == "script" && item["script"].is_object() {
                    n["script"] = item["script"].clone()
                }
                if item["width"].is_number() && item["height"].is_number() {
                    n["width"] = item["width"].clone();
                    n["height"] = item["height"].clone();
                }
                n
            } else {
                let mut n = json!({"kind":"draft","draft":item["draft"]});
                if item["bypass"] == true {
                    n["bypass"] = json!(true);
                }
                n
            };
            let target = new_key();
            targets.insert(id.to_owned(), target.clone());
            node["key"] = json!(target);
            node["inputs"] = json!(array(&item["inputs"]));
            node["x"] = item["x"].clone();
            node["y"] = item["y"].clone();
            boxes.push(piece_rect(item, &node, &placement));
            nodes.push((node, &item["frame"]));
        }
        if nodes.is_empty() {
            if targets.is_empty() {
                return toast::error(cx, t("canvas.share.ownerOnly"));
            }
            self.select(pieces.iter().filter_map(|item| targets.get(item["id"].as_str()?).cloned()).collect(), cx);
            toast::error(cx, t("canvas.alreadyHere"));
            return;
        }
        if nodes.len() > 100 || frames.len() > 100 {
            return toast::error(cx, t_with("canvas.batch.limit", &[("count", "100".into())]));
        }
        let extents =
            frames.iter().map(|frame| Rect { x: num(&frame["x"]), y: num(&frame["y"]), w: num(&frame["w"]), h: num(&frame["h"]) });
        let group = boxes.iter().copied().chain(extents);
        let bounds = group.clone().reduce(Rect::union).unwrap_or_default();
        let (dx, dy) = match placement {
            Placement::Drag(shift) => shift,
            Placement::Below => {
                let mut shift = bounds.h + HEAD + 72.;
                if !self.auto {
                    let mut occupied = self.occupied_nodes();
                    if !frames.is_empty() {
                        occupied.extend(self.frame_boxes.values().copied());
                        occupied.extend(self.pending_frames().map(manage::frames::bounds));
                    }
                    shift = layout::clear_shift(&occupied, group, shift);
                }
                (0., shift)
            }
            Placement::Center((x, y)) => (x - bounds.x - bounds.w / 2., y - bounds.y - bounds.h / 2.),
            Placement::Fork(_) => {
                let (x, y) = self.anchor.unwrap_or_else(|| self.center());
                let (x, y) = self.world(x, y);
                let pos = Rect { x: x - bounds.w / 2., y: y - bounds.h / 2., ..bounds };
                let pos = if self.auto { pos } else { layout::free_spot(pos, self.occupied_nodes().into_iter()) };
                (pos.x - bounds.x, pos.y - bounds.y)
            }
        };
        if ![dx, dy, bounds.w, bounds.h, bounds.x + dx + bounds.w, bounds.y + dy + bounds.h].iter().all(|n| n.is_finite()) {
            return toast::error(cx, t("canvas.batch.failed"));
        }
        let mut homes = HashMap::new();
        let mut inserts = vec![];
        for frame in frames {
            let Some(id) = frame["id"].as_str() else { return };
            let target = new_key();
            homes.insert(id, target.clone());
            inserts.push(json!({"key":target,"title":frame["title"],"color":frame["color"],"locked":false,"collapsed":false,
                "x":snap(num(&frame["x"])+dx),"y":snap(num(&frame["y"])+dy),"w":frame["w"],"h":frame["h"]}));
        }
        let mut batch = vec![];
        let mut replaced = false;
        let order = self.nodes.iter().chain(self.pending_nodes()).filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        for ((mut node, frame), r) in nodes.into_iter().zip(boxes) {
            let pos = Rect { x: snap(r.x + dx), y: snap(r.y + dy), ..r };
            let home = frame.as_str().and_then(|id| homes.get(id)).map(String::as_str).or_else(|| {
                if self.auto {
                    frame
                        .as_str()
                        .filter(|id| same && self.frames.iter().any(|f| key(f) == *id && f["locked"] != true && f["collapsed"] != true))
                } else {
                    self.frame_at(pos)
                }
            });
            if let Some(target) = home {
                node["frame"] = json!(target);
            }
            node["x"] = if self.auto { Value::Null } else { json!(pos.x) };
            node["y"] = if self.auto { Value::Null } else { json!(pos.y) };
            remap(&mut node, &targets, &external, &changed_assets);
            node["order"] = json!(order.saturating_add(batch.len() as i64 + 1));
            if node["kind"] == "draft" {
                let id = node["draft"]["model"].clone();
                self.normalize_draft(&mut node, cx);
                replaced |= node["draft"]["model"] != id;
                if node["draft"]["videoEdit"].is_object() {
                    node["draft"]["videoEdit"]["authorized"] = json!(false);
                }
            }
            batch.push(node);
        }
        self.flush_inspector(cx);
        self.panel = None;
        self.anchor = None;
        if replaced {
            toast::show(cx, t("canvas.batch.modelReplaced"), false);
        }
        if let Placement::Fork(id) = placement {
            self.begin_fork(id, key(&batch[0]).to_owned());
        }
        self.send_pieces(batch, inserts, cx);
    }
}

impl Canvas {
    pub(super) fn import_template(&mut self, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let epoch = self.access_epoch;
        let client = self.client(cx);
        let request = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("canvas.templates.import").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(mut files))) = request.await else { return };
            let Some(path) = files.pop() else { return };
            let data = cx
                .background_executor()
                .spawn(async move {
                    let file = std::fs::File::open(path).ok()?;
                    serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)).ok()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner()
                    || this.access_epoch != epoch
                    || client.workspace_gone()
                    || !std::sync::Arc::ptr_eq(&client, &this.client(cx))
                {
                    return;
                }
                let Some(data) = data.filter(|v| v["type"] == "shotpoet-canvas-template" && v["nodes"].is_array()) else {
                    toast::error(cx, t("canvas.templates.invalidFile"));
                    return;
                };
                if data["version"] != 1 {
                    toast::error(cx, t("canvas.templates.unsupportedVersion"));
                    return;
                }
                if !valid_pieces(&data) {
                    return toast::error(cx, t("canvas.templates.invalidFile"));
                }
                let name = data["name"].as_str().unwrap_or_default().to_owned();
                this.create_template(name, json!({"nodes":data["nodes"],"frames":array(&data["frames"])}), cx);
            });
        })
        .detach();
    }

    pub(super) fn export_template(&self, temp: &Value, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let content = &temp["content"];
        let file = json!({"type":"shotpoet-canvas-template","version":1,"name":temp["name"],"nodes":content["nodes"],"frames":array(&content["frames"])});
        let name = temp["name"].as_str().unwrap_or_default().replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "-");
        if let Ok(bytes) = serde_json::to_vec_pretty(&file) {
            crate::account::save_file(cx, &format!("{name}.json"), bytes);
        }
    }
}
