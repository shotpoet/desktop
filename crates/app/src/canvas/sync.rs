//! 同一画布的写入按序提交。增量读取与写入交错时从原游标重读，拖动期间保留本机坐标

use super::*;

pub(super) struct Command {
    method: Method,
    path: String,
    body: Value,
}

#[derive(PartialEq, Clone, Copy)]
pub(super) enum Direction {
    Normal,
    Undo,
    Redo,
}

impl Command {
    fn new(method: Method, path: String, body: Value) -> Self {
        Self { method, path, body }
    }
}

enum Read {
    Snapshot(Snapshot),
    Delta(Delta),
}

impl Canvas {
    pub(super) fn endpoint(&self, part: &str) -> String {
        format!("/api/canvas/boards/{}/{part}", self.board)
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
    }

    pub(super) fn load(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.busy || self.loading || self.drag.is_some() {
            self.refresh_pending = true;
            return;
        }
        self.refresh_pending = false;
        self.loading = true;
        let client = self.store.read(cx).client.clone();
        let id = self.client_key.clone();
        let slug = self.slug.clone();
        let team = self.store.read(cx).account.workspace.as_ref().map(|team| team.key.clone());
        let board = self.board.clone();
        let since = self.at;
        let revision = self.revision;
        cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move {
                if full || board.is_empty() {
                    client.canvas_snapshot(&id, &slug, team.as_deref()).await.map(Read::Snapshot)
                } else {
                    client.canvas_delta(&id, &board, since).await.map(Read::Delta)
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.revision != revision || this.drag.is_some() || this.busy {
                    this.refresh(cx);
                    return;
                }
                match reply {
                    Ok(Ok(Read::Snapshot(snapshot))) => this.apply_snapshot(snapshot, cx),
                    Ok(Ok(Read::Delta(delta))) => {
                        this.apply_delta(delta, cx);
                    }
                    result => {
                        this.failed = true;
                        match result {
                            Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                            Ok(Err(Error::Status { status: 403 | 404, .. })) => {
                                this.read_only = true;
                                this.nodes.clear();
                                this.frames.clear();
                                this.groups.clear();
                                this.relayout();
                                this.sync_photo();
                                this.sync_clips(cx);
                            }
                            _ => {}
                        }
                    }
                }
                if this.refresh_pending && !this.failed {
                    this.refresh(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_snapshot(&mut self, mut snapshot: Snapshot, cx: &mut Context<Self>) {
        let first = self.board.is_empty();
        let board = key(&snapshot.board);
        if board.is_empty() || (!first && board != self.board) {
            self.failed = true;
            return;
        }
        self.name = snapshot.project["name"].as_str().unwrap_or_default().to_owned();
        self.board = board.to_owned();
        self.member_view = snapshot.member_view;
        self.auto = snapshot.board["mode"] == "auto";
        let viewport = &snapshot.board["viewport"];
        let upgrade = snapshot.board["layoutVersion"].as_u64().is_some_and(|version| version < u64::from(LAYOUT_VERSION));
        let ratio = if upgrade { 622. / 220. } else { 1. };
        if first && viewport.is_object() {
            self.scale = (num(&viewport["scale"]) / ratio).clamp(0.05, 8.);
            self.camera = (num(&viewport["x"]), num(&viewport["y"]));
        }
        self.nodes = std::mem::take(&mut snapshot.content.nodes);
        if upgrade {
            let mut occupied: Vec<Rect> = vec![];
            self.nodes.sort_by(|a, b| num(&a["y"]).total_cmp(&num(&b["y"])));
            for n in &mut self.nodes {
                if !n["x"].is_number() || !n["y"].is_number() {
                    continue;
                }
                let mut r = Rect::from_node(n);
                r.x = snap(r.x * ratio);
                r.y = snap(r.y * ratio);
                while let Some(old) = occupied.iter().find(|old| old.overlaps(r.around())) {
                    r.y = snap(old.y + old.h + 100.);
                }
                n["x"] = json!(r.x);
                n["y"] = json!(r.y);
                occupied.push(r);
            }
        }
        self.finish_read(snapshot.content, cx);
        if upgrade && !self.read_only {
            let positions: Value = self
                .nodes
                .iter()
                .filter(|n| n["x"].is_number() && n["y"].is_number())
                .map(|n| (key(n).to_owned(), json!([n["x"], n["y"]])))
                .collect::<serde_json::Map<_, _>>()
                .into();
            let mut body = json!({"positions":positions,"layoutVersion":LAYOUT_VERSION,"upgrade":true});
            if viewport.is_object() && self.member_view.is_none() {
                body["viewport"] = self.viewport();
            }
            self.send(Method::PUT, self.endpoint("layout"), body, cx);
        }
        if first {
            if !self.selected.is_empty() || !viewport.is_object() {
                self.fit(!self.selected.is_empty());
            }
            self.join_room(cx);
        }
    }

    fn apply_delta(&mut self, mut delta: Delta, cx: &mut Context<Self>) {
        if delta.content.at < self.at {
            self.load(true, cx);
            return;
        }
        self.name = delta.name;
        self.auto = delta.mode == "auto";
        let removed: HashSet<_> = delta.removed.iter().map(String::as_str).collect();
        self.nodes.retain(|n| !removed.contains(key(n)));
        let indices: HashMap<_, _> = self.nodes.iter().enumerate().map(|(i, n)| (key(n).to_owned(), i)).collect();
        for node in std::mem::take(&mut delta.content.nodes) {
            match indices.get(key(&node)) {
                Some(&i) => self.nodes[i] = node,
                None => self.nodes.push(node),
            }
        }
        if self.nodes.len() != delta.total {
            self.load(true, cx);
            return;
        }
        self.finish_read(delta.content, cx);
    }

    fn finish_read(&mut self, content: Content, cx: &mut Context<Self>) {
        self.at = content.at;
        self.groups = content.groups;
        self.frames = content.frames;
        self.read_only = content.access.as_deref() == Some("view");
        self.refresh_run(cx);
        self.failed = false;
        self.relayout();
        self.sync_photo();
        if content.access.as_deref().is_none_or(|s| s == "own") {
            self.watch_outputs(cx);
        } else {
            self.watch = None;
        }
        self.sync_media(cx);
    }

    fn sync_media(&mut self, cx: &mut Context<Self>) {
        self.sync_clips(cx);
        let paths = self.nodes.iter().filter_map(preview).map(str::to_owned).collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
        if let Some(local) = &self.store.read(cx).local {
            local.saver.observe_canvas(&self.name, &self.nodes);
        }
    }

    /// 生成进度按生成记录查询，节点切换版本后丢弃上个版本的响应
    fn watch_outputs(&mut self, cx: &mut Context<Self>) {
        use futures::{StreamExt as _, stream};
        if self.watch.is_some() || self.read_only {
            return;
        }
        let pending = |n: &Value| {
            array(&n["generation"]["outputs"]).iter().any(|o| matches!(o["status"].as_str(), Some("running" | "pending" | "queued")))
        };
        let ids: HashSet<_> = self
            .nodes
            .iter()
            .filter(|n| pending(n))
            .map(|n| key(&n["generation"]).to_owned())
            .filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
            .collect();
        if ids.is_empty() {
            return;
        }
        let client = self.store.read(cx).client.clone();
        self.watch = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let results = shotpoet_core::spawn(async move {
                stream::iter(ids)
                    .map(|id| {
                        let client = client.clone();
                        async move {
                            let reply = client.get::<Value>(&format!("/api/generations/{id}")).await;
                            (id, reply)
                        }
                    })
                    .buffer_unordered(4)
                    .collect::<Vec<_>>()
                    .await
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.watch = None;
                if this.read_only {
                    return;
                }
                let mut changed = false;
                let results = results.unwrap_or_default();
                let mut retry = this.nodes.iter().any(|n| pending(n) && !results.iter().any(|(id, _)| key(&n["generation"]) == id));
                for (id, reply) in results {
                    let body = match reply {
                        Ok(body) => body,
                        Err(Error::Unauthorized) => {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                            return;
                        }
                        Err(Error::Status { status: 403 | 404, .. }) => continue,
                        Err(_) => {
                            retry = true;
                            continue;
                        }
                    };
                    let next = &body["generation"];
                    if key(next) != id || !next["outputs"].is_array() {
                        continue;
                    }
                    for n in this.nodes.iter_mut().filter(|n| key(&n["generation"]) == id && pending(n)) {
                        let record = &mut n["generation"];
                        if let Some(outputs) = record["outputs"].as_array_mut() {
                            for out in array(&next["outputs"]) {
                                if let Some(previous) = outputs.iter_mut().find(|o| o["id"] == out["id"]) {
                                    if previous != out {
                                        *previous = out.clone();
                                        changed = true;
                                    }
                                } else {
                                    outputs.push(out.clone());
                                    changed = true;
                                }
                            }
                        }
                        for k in ["title", "editKind", "credits"] {
                            if next.get(k).is_some() && record[k] != next[k] {
                                record[k] = next[k].clone();
                                changed = true;
                            }
                        }
                        retry |= pending(n);
                    }
                }
                if changed {
                    if this.drag.is_none() {
                        this.relayout();
                    }
                    this.sync_media(cx);
                    cx.notify();
                }
                if retry || changed {
                    this.watch_outputs(cx);
                }
            });
        }));
    }

    fn viewport(&self) -> Value {
        json!({"x":self.camera.0,"y":self.camera.1,"scale":self.scale})
    }

    pub(super) fn viewport_changed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        if self.read_only {
            return;
        }
        self.viewport_dirty = true;
        self.viewport_timer = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| this.save_viewport(cx));
        }));
    }

    pub(super) fn save_viewport(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.viewport_dirty) && !self.board.is_empty() {
            if let Some(view) = &self.member_view {
                view.save(self.viewport());
            } else {
                self.send(Method::PUT, self.endpoint("layout"), json!({"viewport":self.viewport(),"layoutVersion":LAYOUT_VERSION}), cx);
            }
        }
    }

    pub(super) fn send(&mut self, method: Method, path: String, body: Value, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        self.writes.push_back((Command::new(method, path, body), Direction::Normal));
        self.run_next(cx);
    }

    pub(super) fn history(&mut self, undo: bool, cx: &mut Context<Self>) {
        if self.busy || self.read_only {
            return;
        }
        let Some(command) = (if undo { self.undo.pop() } else { self.redo.pop() }) else {
            toast::error(cx, t(if undo { "canvas.history.noUndo" } else { "canvas.history.noRedo" }));
            return;
        };
        self.writes.push_back((command, if undo { Direction::Undo } else { Direction::Redo }));
        self.run_next(cx);
    }

    fn run_next(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some((command, direction)) = self.writes.pop_front() else {
            if self.closing && !self.fetching {
                self.close(cx);
            } else if self.refresh_pending {
                self.refresh(cx);
            }
            return;
        };
        self.busy = true;
        self.revision += 1;
        cx.notify();
        let client = self.store.read(cx).client.clone();
        let id = self.client_key.clone();
        cx.spawn(async move |this, cx| {
            let (command, result) = match shotpoet_core::spawn(async move {
                let result = client.canvas_write(&id, command.method.clone(), &command.path, &command.body).await;
                (command, result)
            })
            .await
            {
                Ok(r) => r,
                Err(_) => {
                    let _ = this.update(cx, |this, cx| {
                        this.busy = false;
                        this.writes.clear();
                        this.reshoot_pending.clear();
                        this.closing = false;
                        toast::error(cx, t("canvas.layout.saveFailed"));
                        this.load(true, cx);
                        cx.notify();
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok((code, reply)) => {
                        this.complete(&command, direction, code, &reply, cx);
                        this.run_next(cx);
                    }
                    Err(err) => {
                        this.reshoot_pending.clear();
                        this.closing = false;
                        let conflict = matches!(err, Error::Status { status: 409, .. });
                        this.inspector_write_failed(&command.path, &command.body, conflict, cx);
                        while let Some((pending, _)) = this.writes.pop_front() {
                            this.inspector_write_failed(&pending.path, &pending.body, false, cx);
                        }
                        if matches!(err, Error::Unauthorized) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                        let message = if matches!(err, Error::Status { status: 409, .. }) {
                            t("canvas.history.conflict")
                        } else if err.to_string().is_empty() {
                            t("canvas.layout.saveFailed")
                        } else {
                            translate_server(&err.to_string())
                        };
                        toast::error(cx, message);
                        this.load(true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn complete(&mut self, command: &Command, direction: Direction, code: u16, reply: &Value, cx: &mut Context<Self>) {
        if let Some(inverse) = self.inverse(command, code, reply) {
            let stack = if direction == Direction::Undo { &mut self.redo } else { &mut self.undo };
            stack.push(inverse);
            if stack.len() > 100 {
                stack.remove(0);
            }
            if direction == Direction::Normal {
                self.redo.clear();
            }
        }
        let path = &command.path;
        if path.ends_with("/layout") && command.body["viewport"].is_object() && command.body["upgrade"].is_null() {
            return;
        }
        if command.method == Method::PATCH && path.ends_with("/nodes") {
            // 批量接口可以只返回状态码。下一次撤销和连续拖动都使用本次已保存的值
            for (field, items) in [("nodes", &mut self.nodes), ("frames", &mut self.frames)] {
                for patch in array(&command.body[field]) {
                    let Some(item) = items.iter_mut().find(|v| key(v) == key(patch)) else { continue };
                    if let Some(fields) = patch.as_object() {
                        for (name, value) in fields {
                            if !matches!(name.as_str(), "key" | "expect" | "expectText" | "unplaced") {
                                item[name] = value.clone();
                            }
                        }
                    }
                    if patch["unplaced"] == true {
                        item["x"] = Value::Null;
                        item["y"] = Value::Null;
                    }
                }
            }
            for updated in array(&reply["nodes"]) {
                if updated["kind"].is_string()
                    && let Some(node) = self.nodes.iter_mut().find(|n| key(n) == key(updated))
                {
                    *node = updated.clone();
                }
            }
            if self.drag.is_none() {
                self.relayout();
            }
        }
        if command.method == Method::POST && path.ends_with("/nodes") && !key(reply).is_empty() {
            self.published(&command.body["asset"], cx);
            let id = key(reply).to_owned();
            if let Some(node) = self.nodes.iter_mut().find(|n| key(n) == id) {
                *node = reply.clone();
            } else {
                self.nodes.push(reply.clone());
            }
            self.relayout();
            self.select(vec![id], cx);
            self.bring_into_view();
        } else if path.ends_with("/removals") {
            self.selected.clear();
        } else if path.ends_with("/nodes/batch") || path.ends_with("/restore") || path.ends_with("/expand") {
            self.selected = array(&reply["nodes"]).iter().map(|n| key(n).to_owned()).collect();
            if path.ends_with("/nodes/batch") {
                self.frames.extend_from_slice(array(&command.body["frames"]));
                self.nodes.extend_from_slice(array(&reply["nodes"]));
                self.relayout();
                self.bring_into_view();
                if self.reshoot_pending.first().is_some_and(|id| id == key(&command.body["nodes"][0])) {
                    self.reshoot_pending.clear();
                    self.close_photo(true, cx);
                    self.request_run(cx);
                }
            }
        }
        if (path.ends_with("/launch") || path.starts_with("/api/generations") || path.ends_with("/runs"))
            && let Some(local) = &self.store.read(cx).local
        {
            local.saver.now();
        }
        self.refresh_pending = true;
    }

    /// 只撤回当前操作写过的字段。文本与草稿保留服务端的并发检查
    fn inverse(&self, cmd: &Command, code: u16, reply: &Value) -> Option<Command> {
        let path = &cmd.path;
        let body = &cmd.body;
        let remove = |ids: Vec<&str>| Command::new(Method::POST, self.endpoint("removals"), json!({"nodes":ids,"subtree":false}));
        if cmd.method == Method::POST && path == &self.endpoint("frames") && !key(reply).is_empty() {
            return Some(Command::new(Method::DELETE, format!("{path}/{}", key(reply)), Value::Null));
        }
        if cmd.method == Method::DELETE && path.starts_with(&self.endpoint("frames/")) {
            let id = path.rsplit('/').next()?;
            let mut frame = self.frames.iter().find(|f| key(f) == id)?.clone();
            frame["members"] = json!(self.nodes.iter().filter(|n| n["frame"] == id).map(key).collect::<Vec<_>>());
            return Some(Command::new(Method::POST, self.endpoint("frames"), frame));
        }
        if cmd.method == Method::POST && path == &self.endpoint("groups") && !key(reply).is_empty() {
            return Some(Command::new(Method::DELETE, format!("/api/canvas/groups/{}", key(reply)), Value::Null));
        }
        if path.starts_with("/api/canvas/groups/") {
            let id = path.split('/').nth(4)?;
            let group = self.groups.iter().find(|g| key(g) == id)?;
            return match cmd.method {
                Method::DELETE => Some(Command::new(Method::POST, self.endpoint("groups"), group.clone())),
                Method::PATCH if body["hidden"].is_boolean() => {
                    Some(Command::new(Method::PATCH, path.clone(), json!({"hidden":group["hidden"]})))
                }
                Method::PUT if path.ends_with("/members") && !array(&body["members"]).is_empty() => {
                    Some(Command::new(Method::PUT, path.clone(), json!({"members":group["members"],"expect":body["members"]})))
                }
                Method::PUT if path.ends_with("/members") => Some(Command::new(Method::POST, self.endpoint("groups"), group.clone())),
                _ => None,
            };
        }
        if path.ends_with("/removals") {
            let token = reply["removal"].as_str()?;
            return Some(Command::new(Method::POST, format!("{path}/{token}/restore"), Value::Null));
        }
        if path.ends_with("/restore") || path.ends_with("/nodes/batch") {
            return Some(remove(array(&reply["nodes"]).iter().map(key).collect()));
        }
        if path.ends_with("/nodes") && cmd.method == Method::POST && code == 201 {
            return Some(remove(vec![key(reply)]));
        }
        if path.ends_with("/layout") && body["positions"].is_object() && body["upgrade"].is_null() {
            let mut positions = json!({});
            for k in body["positions"].as_object()?.keys() {
                let n = self.node(k)?;
                if n["x"].is_null() {
                    return None;
                }
                positions[k] = json!([n["x"], n["y"]]);
            }
            return Some(Command::new(Method::PUT, path.clone(), json!({"positions":positions,"layoutVersion":LAYOUT_VERSION})));
        }
        if cmd.method != Method::PATCH || (!path.ends_with("/nodes") && !path.starts_with("/api/canvas/nodes/")) {
            return None;
        }
        let mut back = json!({"layoutVersion":LAYOUT_VERSION});
        let batch = path.ends_with("/nodes");
        let mut changes = vec![];
        for change in if batch { array(&body["nodes"]) } else { std::slice::from_ref(body) } {
            let id = if batch { key(change) } else { path.rsplit('/').next()? };
            let node = self.node(id)?;
            let mut patch = json!({"key":id});
            for field in ["name", "order", "text", "frame", "bypass", "draft", "inputs", "x", "y"] {
                if change.get(field).is_none() {
                    continue;
                }
                patch[field] = if node[field].is_null() {
                    match field {
                        "bypass" => json!(false),
                        "inputs" => json!([]),
                        "text" | "name" | "frame" => json!(""),
                        _ => return None,
                    }
                } else {
                    node[field].clone()
                };
            }
            if change.get("text").is_some() {
                patch["expectText"] = change["text"].clone();
            }
            if change.get("draft").is_some() || change.get("inputs").is_some() {
                let mut expect = json!({"inputs":change.get("inputs").unwrap_or(&node["inputs"])});
                if node["draft"].is_object() {
                    expect["draft"] = change.get("draft").unwrap_or(&node["draft"]).clone();
                    patch["draft"] = node["draft"].clone();
                }
                patch["inputs"] = node["inputs"].clone();
                patch["expect"] = expect;
            }
            if patch.as_object()?.len() > 1 {
                changes.push(patch);
            }
        }
        let mut frames = vec![];
        for change in array(&body["frames"]) {
            let current = self.frames.iter().find(|f| key(f) == key(change))?;
            let mut patch = json!({"key":key(change)});
            for field in change.as_object()?.keys() {
                patch[field] = current[field].clone();
            }
            frames.push(patch);
        }
        if changes.is_empty() && frames.is_empty() {
            return None;
        }
        back["frames"] = Value::Array(frames);
        back["nodes"] = Value::Array(changes);
        Some(Command::new(Method::PATCH, self.endpoint("nodes"), back))
    }
}
