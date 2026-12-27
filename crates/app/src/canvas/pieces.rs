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
    fn pieces(&self, template: bool, framed: Option<&str>) -> Value {
        let mut pieces = vec![];
        let mut members: Vec<_> = self
            .nodes
            .iter()
            .filter(|node| framed.map_or_else(|| self.selected.iter().any(|k| k == key(node)), |id| node["frame"] == id))
            .collect();
        members.sort_by_key(|n| (n["order"].as_i64(), n["createdAt"].as_i64(), key(n)));
        for n in members {
            let r = self.boxes.get(key(n)).copied().unwrap_or_else(|| Rect::from_node(n));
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
            if !template {
                item["kind"] = if item["draft"].is_object() { json!("draft") } else { n["kind"].clone() };
                if n["frame"].is_string() {
                    item["frame"] = n["frame"].clone();
                }
                item["w"] = json!(r.w);
                item["h"] = json!(r.h);
            }
            pieces.push(item);
        }
        let ids: HashMap<String, String> = pieces.iter().filter_map(|n| n["id"].as_str().map(|s| (s.to_owned(), s.to_owned()))).collect();
        let mut frames = vec![];
        for frame in &self.frames {
            let members: HashSet<_> = self.nodes.iter().filter(|n| n["frame"] == frame["key"]).map(key).collect();
            if framed != Some(key(frame)) && (members.len() < 2 || !members.iter().all(|&s| ids.contains_key(s))) {
                continue;
            }
            let Some(mut r) = self.frame_boxes.get(key(frame)).copied() else { continue };
            if frame["collapsed"] == true {
                r.w = num(&frame["w"]);
                r.h = num(&frame["h"]);
            }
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

    pub(super) fn save_template(&mut self, frame: Option<&str>, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
        let content = self.pieces(true, frame);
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
        let name = if name.is_empty() {
            t_with("canvas.templates.defaultName", &[("number", (self.templates.len() + 1).to_string())])
        } else {
            name
        };
        self.send(Method::POST, "/api/canvas/templates".into(), json!({"name":name,"content":content}), cx);
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        self.copy_pieces(None, cx);
    }

    pub(super) fn copy_pieces(&mut self, frame: Option<&str>, cx: &mut Context<Self>) {
        let clip = self.pieces(false, frame);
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
        let clip = self.pieces(false, None);
        let shift = offset.unwrap_or_else(|| (0., self.extent(true).unwrap_or_default().h + HEAD + 96. + 32. / self.scale));
        self.insert_pieces(&clip, Some(shift), cx);
    }

    pub(super) fn insert_pieces(&mut self, clip: &Value, offset: Option<XY>, cx: &mut Context<Self>) {
        self.insert_as(clip, offset, None, cx);
    }

    pub(super) fn insert_as(&mut self, clip: &Value, offset: Option<XY>, fork: Option<EntityId>, cx: &mut Context<Self>) {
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
                if !self.owner() {
                    continue;
                }
                json!({"kind":"asset","asset":asset})
            } else if self.owner() && item["kind"] == "tool" && item["scene"]["items"].is_array() && item["scene"]["cameras"].is_array() {
                json!({"kind":"tool","scene":item["scene"]})
            } else if let Some(text) = item["text"].as_str() {
                let mut n = json!({"kind":if item["kind"]=="script"{"script"}else{"text"},"text":text});
                if n["kind"] == "script" && item["script"].is_object() {
                    n["script"] = item["script"].clone()
                }
                n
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
            self.select(targets.values().cloned().collect(), cx);
            toast::error(cx, t("canvas.alreadyHere"));
            return;
        }
        let extents =
            frames.iter().map(|frame| Rect { x: num(&frame["x"]), y: num(&frame["y"]), w: num(&frame["w"]), h: num(&frame["h"]) });
        let bounds = boxes.iter().copied().chain(extents).reduce(Rect::union).unwrap_or_default();
        let (dx, dy) = offset.unwrap_or_else(|| {
            let (x, y) = self.anchor.unwrap_or_else(|| self.center());
            let (x, y) = self.world(x, y);
            let mut pos = Rect { x: x - bounds.w / 2., y: y - bounds.h / 2., ..bounds };
            if fork.is_some() && !self.auto {
                pos = layout::free_spot(pos, self.boxes.values().copied());
            } else {
                while self.boxes.values().any(|r| (r.x - pos.x).abs() < 40. && (r.y - pos.y).abs() < 40.) {
                    pos.x += 40.;
                    pos.y += 40.;
                }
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
        let mut replaced = false;
        let order = self.nodes.iter().filter_map(|n| n["order"].as_i64()).max().unwrap_or_default();
        for ((mut node, frame), r) in nodes.into_iter().zip(boxes) {
            let pos = Rect { x: snap(r.x + dx), y: snap(r.y + dy), ..r };
            let home = frame.as_str().and_then(|id| homes.get(id)).map(String::as_str).or_else(|| {
                if self.auto { frame.as_str().filter(|id| same && self.frame_boxes.contains_key(*id)) } else { self.frame_at(pos) }
            });
            if let Some(target) = home {
                node["frame"] = json!(target);
            }
            node["x"] = if self.auto { Value::Null } else { json!(pos.x) };
            node["y"] = if self.auto { Value::Null } else { json!(pos.y) };
            remap(&mut node, &targets, &external);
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
        if let Some(id) = fork {
            self.inspector.fork = Some((id, key(&batch[0]).to_owned()));
        }
        self.send(Method::POST, self.endpoint("nodes/batch"), json!({"nodes":batch,"frames":inserts,"layoutVersion":LAYOUT_VERSION}), cx);
    }
}

impl Canvas {
    pub(super) fn import_template(&mut self, cx: &mut Context<Self>) {
        if !self.owner() {
            return;
        }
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
                if !this.owner() {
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
