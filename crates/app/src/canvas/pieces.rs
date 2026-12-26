//! 复制与模板共用节点、内部引用和画框的转换规则

use super::*;
use shotpoet_core::api::library::UploadFile;

fn remap(piece: &mut Value, targets: &HashMap<String, String>, external: &HashSet<&str>) {
    let previous = array(&piece["inputs"]);
    let mut kept: Vec<_> = previous
        .iter()
        .filter(|item| item["node"].as_str().is_some_and(|k| targets.contains_key(k) || external.contains(k)))
        .cloned()
        .collect();
    if piece["draft"].is_object() {
        let mut prompt = piece["draft"]["prompt"].clone();
        inspector::prompt::remap(&mut prompt, previous, &kept);
        piece["draft"]["prompt"] = prompt;
    }
    for item in &mut kept {
        if let Some(id) = item["node"].as_str().and_then(|k| targets.get(k)) {
            item["node"] = json!(id);
            item["index"] = json!(0);
        }
    }
    if kept.is_empty()
        && let Some(obj) = piece.as_object_mut()
    {
        obj.remove("bypass");
    }
    piece["inputs"] = Value::Array(kept);
}

impl Canvas {
    fn pieces(&self, template: bool) -> Value {
        let mut pieces = vec![];
        for n in self.nodes.iter().filter(|node| self.selected.iter().any(|k| k == key(node))) {
            let Some(r) = self.boxes.get(key(n)) else { continue };
            let mut item = json!({"id":key(n),"x":r.x,"y":r.y,"inputs":array(&n["inputs"])});
            let fields = self.copy_fields(n);
            match n["kind"].as_str() {
                Some("text" | "script") => item["text"] = fields["text"].clone(),
                Some("draft" | "generation") if !inspector::tool(n) => {
                    item["draft"] = fields["draft"].clone();
                    item["inputs"] = fields["inputs"].clone();
                    if n["bypass"] == true {
                        item["bypass"] = json!(true);
                    }
                }
                Some("asset") if !template && output(n)["id"].is_string() => item["asset"] = output(n)["id"].clone(),
                _ => continue,
            }
            if !template {
                item["kind"] = if item["draft"].is_object() { json!("draft") } else { n["kind"].clone() };
                item["w"] = json!(r.w);
                item["h"] = json!(r.h);
            }
            pieces.push(item);
        }
        let ids: HashMap<String, String> = pieces.iter().filter_map(|n| n["id"].as_str().map(|s| (s.to_owned(), s.to_owned()))).collect();
        let mut frames = vec![];
        for frame in &self.frames {
            let members: HashSet<_> = self.nodes.iter().filter(|n| n["frame"] == frame["key"]).map(key).collect();
            if members.len() < 2 || !members.iter().all(|&s| ids.contains_key(s)) {
                continue;
            }
            let Some(r) = self.frame_boxes.get(key(frame)) else { continue };
            frames.push(json!({"id":key(frame),"title":frame["title"],"color":frame["color"],"x":r.x,"y":r.y,"w":r.w,"h":r.h}));
            for item in pieces.iter_mut().filter(|item| item["id"].as_str().is_some_and(|k| members.contains(k))) {
                item["frame"] = frame["key"].clone();
            }
        }
        if template {
            let top_left = pieces.iter().chain(&frames).map(Rect::from_node).reduce(Rect::union).unwrap_or_default();
            for item in &mut pieces {
                remap(item, &ids, &HashSet::new());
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

    pub(super) fn save_template(&mut self, cx: &mut Context<Self>) {
        let content = self.pieces(true);
        if array(&content["nodes"]).is_empty() {
            toast::error(cx, t("canvas.templates.empty"));
            return;
        }
        self.panel = None;
        self.send(
            Method::POST,
            "/api/canvas/templates".into(),
            json!({"name":self.name.chars().take(60).collect::<String>(),"content":content}),
            cx,
        );
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let clip = self.pieces(false);
        if array(&clip["nodes"]).is_empty() {
            return;
        }
        let text = array(&clip["nodes"]).iter().map(prompt).filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n\n");
        cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(text, clip));
        self.panel = None;
        cx.notify();
    }

    pub(super) fn paste(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(item) = cx.read_from_clipboard() else { return };
        if let Some(clip) = item.metadata().and_then(|s| serde_json::from_str::<Value>(s).ok())
            && clip["type"] == "shotpoet-canvas"
            && clip["version"] == 1
        {
            self.insert_pieces(&clip, None, cx);
            return;
        }
        let mut files = vec![];
        for entry in item.entries() {
            match entry {
                ClipboardEntry::Image(image) => {
                    let ext = match image.format() {
                        ImageFormat::Jpeg => "jpg",
                        ImageFormat::Webp => "webp",
                        ImageFormat::Gif => "gif",
                        ImageFormat::Png => "png",
                        _ => continue,
                    };
                    files.push(UploadFile::bytes(format!("canvas.{ext}"), image.bytes().to_vec()));
                }
                ClipboardEntry::ExternalPaths(paths) => files.extend(paths.paths().iter().map(UploadFile::path)),
                _ => {}
            }
        }
        if !files.is_empty() {
            self.upload_files(files, cx);
        } else if let Some(text) = item.text().filter(|s| !s.trim().is_empty()) {
            self.place(json!({"kind":"text","text":text,"inputs":[]}), cx);
        }
    }

    pub(super) fn duplicate(&mut self, offset: Option<XY>, cx: &mut Context<Self>) {
        let clip = self.pieces(false);
        let shift = offset.unwrap_or_else(|| (0., self.extent(true).unwrap_or_default().h + HEAD + 96. + 32. / self.scale));
        self.insert_pieces(&clip, Some(shift), cx);
    }

    pub(super) fn insert_pieces(&mut self, clip: &Value, offset: Option<XY>, cx: &mut Context<Self>) {
        let pieces = array(&clip["nodes"]);
        let frames = array(&clip["frames"]);
        if self.read_only || pieces.is_empty() {
            return;
        }
        if pieces.len() > 100 || frames.len() > 100 {
            toast::error(cx, t_with("canvas.batch.limit", &[("count", "100".into())]));
            return;
        }
        let same = clip["board"] == self.board;
        let external: HashSet<_> = self.nodes.iter().filter(|_| same).map(key).collect();
        let mut targets = HashMap::new();
        let mut nodes = vec![];
        let mut boxes = vec![];
        for item in pieces {
            let Some(id) = item["id"].as_str() else { return };
            let mut node = if let Some(asset) = item["asset"].as_str() {
                if let Some(found) = self.nodes.iter().find(|n| n["kind"] == "asset" && output(n)["id"] == asset) {
                    targets.insert(id.to_owned(), key(found).to_owned());
                    continue;
                }
                json!({"kind":"asset","asset":asset})
            } else if let Some(text) = item["text"].as_str() {
                json!({"kind":if item["kind"]=="script"{"script"}else{"text"},"text":text})
            } else if item["draft"]["prompt"].is_array() && matches!(item["draft"]["kind"].as_str(), Some("image" | "video" | "audio")) {
                let mut n = json!({"kind":"draft","draft":item["draft"]});
                if item["bypass"] == true {
                    n["bypass"] = json!(true);
                }
                n
            } else {
                return;
            };
            let target = new_key();
            targets.insert(id.to_owned(), target.clone());
            node["key"] = json!(target);
            node["inputs"] = json!(array(&item["inputs"]));
            node["x"] = item["x"].clone();
            node["y"] = item["y"].clone();
            boxes.push(Rect::from_node(&node));
            nodes.push((node, &item["frame"]));
        }
        if nodes.is_empty() {
            toast::error(cx, t("canvas.alreadyHere"));
            return;
        }
        let bounds = boxes.iter().copied().reduce(Rect::union).unwrap_or_default();
        let (dx, dy) = offset.unwrap_or_else(|| {
            let (x, y) = self.anchor.unwrap_or_else(|| self.center());
            let (x, y) = self.world(x, y);
            let mut pos = Rect { x: x - bounds.w / 2., y: y - bounds.h / 2., ..bounds };
            while self.boxes.values().any(|r| (r.x - pos.x).abs() < 20. && (r.y - pos.y).abs() < 20.) {
                pos.x += 40.;
                pos.y += 40.;
            }
            (pos.x - bounds.x, pos.y - bounds.y)
        });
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
        for ((mut node, frame), r) in nodes.into_iter().zip(boxes) {
            if let Some(target) = frame.as_str().and_then(|id| homes.get(id)) {
                node["frame"] = json!(target);
            }
            node["x"] = if self.auto { Value::Null } else { json!(snap(r.x + dx)) };
            node["y"] = if self.auto { Value::Null } else { json!(snap(r.y + dy)) };
            remap(&mut node, &targets, &external);
            batch.push(node);
        }
        self.flush_inspector(cx);
        self.panel = None;
        self.anchor = None;
        self.send(Method::POST, self.endpoint("nodes/batch"), json!({"nodes":batch,"frames":inserts,"layoutVersion":LAYOUT_VERSION}), cx);
    }
}
