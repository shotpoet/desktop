//! 图片沿用站内原图，视频每个标注帧只上传一次。提交前校验原始节点、参考素材和单价

use super::*;
use reqwest::multipart::{Form, Part};
use shotpoet_core::api::account::Profile;
use shotpoet_core::api::library::{Upload, UploadFile, UploadSource};
use shotpoet_core::api::models::pricing_key;
use shotpoet_player::{Decoder, Size};

#[derive(Clone, PartialEq)]
pub(super) enum Order {
    Generate { body: Value, times: Vec<f64>, total: i64, assets: Vec<Asset> },
    Frame { asset: Asset, at: f64, label: &'static str, time: String },
}

enum Payload {
    Generate(Form),
    Frame(UploadFile),
}

enum Reply {
    Generate(Value),
    Frame(Box<Upload>),
}

fn unavailable() -> String {
    t("composer.references.unavailable")
}
fn changed() -> String {
    t("canvas.history.changed")
}

impl Marks {
    pub(super) fn current(&self) -> Option<&Model> {
        self.models.iter().find(|m| {
            m.id == self.draft["model"]
                && matches!((m.kind, self.draft["kind"].as_str()), (Kind::Video, Some("video")) | (Kind::Image, Some("image")))
        })
    }

    pub(super) fn clip_mode(&self) -> bool {
        self.video.is_some()
            && self.current().is_some_and(|m| {
                let caps = m.capabilities_of(Some(InputMode::Video));
                m.kind == Kind::Video && caps.max_videos > 0 && !caps.resolutions.is_empty()
            })
    }

    pub(super) fn inputs(&self) -> Value {
        let mut links: Vec<_> = self.assets.iter().map(|asset| json!({"role":if asset.kind=="image"{"ref"}else{&asset.kind}})).collect();
        let frames = self.items.iter().filter_map(|m| m.frame).collect::<HashSet<_>>();
        let clip = self.clip_mode();
        links.extend((0..frames.len().max(usize::from(!clip))).map(|_| json!({"role":"ref"})));
        if clip {
            links.push(json!({"role":"video"}));
        }
        Value::Array(links)
    }

    pub(super) fn normalize(&mut self) {
        if self.current().is_none() {
            params::normalize(&mut self.draft, &json!([{"role":"ref"}]), &self.models);
        }
        let inputs = self.inputs();
        params::normalize(&mut self.draft, &inputs, &self.models);
    }

    pub(super) fn cost(&self, store: &AppStore) -> Result<(i64, i64), String> {
        let d = &self.draft;
        let model = store.model(d["model"].as_str().ok_or_else(unavailable)?).ok_or_else(unavailable)?;
        let inputs = self.inputs();
        let mut checked = d.clone();
        params::normalize(&mut checked, &inputs, std::slice::from_ref(model));
        if checked != *d {
            return Err(changed());
        }
        let mode = params::mode(d, &inputs);
        let specs = model.capabilities_of(Some(mode));
        let count = |role: &str| array(&inputs).iter().filter(|i| i["role"] == role).count() as i64;
        let references = count("ref");
        if references > specs.max_references || references < specs.min_references {
            return Err(t_with(
                "canvasMarks.images",
                &[("min", specs.min_references.to_string()), ("max", specs.max_references.to_string()), ("count", references.to_string())],
            ));
        }
        if specs.resolutions.is_empty() || specs.end_frame_required || count("video") < specs.min_videos {
            return Err(unavailable());
        }
        let issue = |key: &str, value: i64| t_with(&format!("composer.references.{key}"), &[("count", value.to_string())]);
        if count("video") > specs.max_videos {
            return Err(issue("maxVideos", specs.max_videos));
        }
        if count("audio") > specs.max_audios {
            return Err(issue("maxAudios", specs.max_audios));
        }
        let mut extra = 0.;
        let mut audio = 0.;
        if let Some(v) = self.video.as_ref().filter(|_| self.clip_mode()) {
            if v.end <= v.start || self.items.iter().filter_map(|m| m.frame).any(|f| f < v.start || f > v.end) {
                return Err(t("canvasMarks.range"));
            }
            extra = v.seconds(v.end - v.start);
        }
        for file in &self.assets {
            if file.kind == "audio" {
                let span = (file.seconds * 10.).round();
                if span > 0. && span < specs.min_audio_seconds as f64 * 10. {
                    return Err(issue("audioTooShort", specs.min_audio_seconds));
                }
                audio += span;
            }
            if file.kind == "video" {
                if file.seconds <= 0. && specs.video_seconds {
                    return Err(unavailable());
                }
                extra += file.seconds;
            }
            if model.kind == Kind::Image && file.kind != "image" {
                return Err(unavailable());
            }
        }
        if specs.max_audio_seconds > 0 && audio > specs.max_audio_seconds as f64 * 10. {
            return Err(issue("audioTooLong", specs.max_audio_seconds));
        }
        let unit = params::unit_price(model, d, &inputs).filter(|n| *n >= 0).ok_or_else(unavailable)?;
        let seconds = if model.kind == Kind::Video {
            let duration = d["duration"].as_i64().filter(|s| *s > 0).ok_or_else(unavailable)?;
            duration.saturating_add(if specs.video_seconds { (extra - 1e-6).ceil().max(0.) as i64 } else { 0 })
        } else {
            1
        };
        let total = unit.checked_mul(seconds).and_then(|value| value.checked_mul(d["outputs"].as_i64()?)).ok_or_else(unavailable)?;
        self.check_credits(total, store, None)?;
        Ok((unit, total))
    }

    fn check_credits(&self, total: i64, store: &AppStore, fresh: Option<&Profile>) -> Result<(), String> {
        let d = &self.draft;
        let model = store.model(d["model"].as_str().ok_or_else(unavailable)?).ok_or_else(unavailable)?;
        let team = fresh.and_then(|profile| profile.workspace.as_ref());
        let balance = fresh.map_or_else(|| store.generation_balance(), |profile| team.map_or(profile.credits, |t| t.credits));
        if total > balance {
            return Err(t("composer.notEnoughCredits"));
        }
        let tier = pricing_key(d["resolution"].as_str().unwrap_or_default(), d["quality"].as_str().unwrap_or_default());
        let categories = model.free_categories_of(&tier);
        if let Some(profile) = fresh.or(store.acct.profile.as_ref()) {
            let idle = profile.free_credits_by_category.iter().fold(0_i64, |sum, (name, credits)| {
                sum.saturating_add(if categories.contains(&name.as_str()) { credits.saturating_sub(total).max(0) } else { *credits })
            });
            if total > balance.saturating_sub(idle).max(0) {
                return Err(t("canvas.run.freeShort"));
            }
        }
        if total > store.spendable_credits() || team.is_some_and(|t| t.cap.is_some_and(|cap| total > cap.saturating_sub(t.used).max(0))) {
            return Err(t("composer.memberCapShort"));
        }
        Ok(())
    }

    pub(super) fn order(&self, action: Submit, cx: &App) -> Result<Order, String> {
        if !matches!(action, Submit::Generate) {
            let v = self.video.as_ref().filter(|v| self.ready && v.source.is_some()).ok_or_else(|| t("detail.frameUnreadable"))?;
            let (at, label) = match action {
                Submit::First => (0., "detail.frame.nameFirst"),
                Submit::Last => (v.seek_time(v.frames), "detail.frame.nameLast"),
                _ => (v.seek_time(v.cursor), "detail.frame.nameAt"),
            };
            return Ok(Order::Frame { asset: self.source.clone(), at, label, time: video::time(v.seconds(v.cursor)) });
        }
        let (unit, total) = self.cost(self.store.read(cx))?;
        if self.quote != Some((unit, total)) {
            return Err(changed());
        }
        let mut body = self.draft.clone();
        let mut parts = self.parts(cx);
        if let Some((expected, key)) = &self.enhanced
            && *expected == parts
        {
            body["enhancement"] = json!(key);
        }
        let list = parts.as_array_mut().unwrap();
        let length = list.len();
        for (index, part) in list.iter_mut().enumerate() {
            if let Some(text) = part.as_str() {
                let text = if index == 0 { text.trim_start() } else { text.trim_start_matches(|c: char| c != '\n' && c.is_whitespace()) };
                *part = json!(if index + 1 == length { text.trim_end() } else { text });
            }
        }
        list.retain(|v| v != "");
        let text = array(&parts).iter().filter_map(Value::as_str).collect::<String>();
        if text.trim().is_empty() {
            return Err(t("canvas.run.blocked.prompt"));
        }
        let limit = self.current().ok_or_else(unavailable)?.capabilities_of(Some(params::mode(&body, &self.inputs()))).max_prompt;
        if limit > 0 && text.chars().count() > limit as usize {
            return Err(t_with("canvasMarks.tooLong", &[("count", limit.to_string())]));
        }
        let mut times = vec![];
        let mut used = HashSet::new();
        let mut refs = vec![];
        let mut videos = vec![];
        let mut audios = vec![];
        let mut sources = vec![self.source.id.clone()];
        let mut assets = vec![self.source.clone()];
        if let Some(v) = &self.video {
            if !self.ready || v.player.is_none() {
                return Err(t("detail.frameUnreadable"));
            }
            if self.clip_mode() {
                body["clip"] = json!({"video":self.source.path,"start":v.seconds(v.start),"end":v.seconds(v.end)});
            } else if self.items.is_empty() {
                times.push(v.seek_time(v.cursor));
                refs.push(json!({"upload":0}));
            }
        } else if self.items.is_empty() {
            refs.push(json!({"url":self.source.path}));
        }
        let leading = refs.len();
        let video_offset = usize::from(self.clip_mode());
        for asset in &self.assets {
            let files = match asset.kind.as_str() {
                "image" => &mut refs,
                "video" => &mut videos,
                "audio" => &mut audios,
                _ => return Err(changed()),
            };
            files.push(json!({"url":asset.path}));
            if asset.kind != "audio" {
                sources.push(asset.id.clone());
            }
            assets.push(asset.clone());
        }
        for part in parts.as_array_mut().unwrap() {
            if part.is_string() {
                continue;
            }
            let Some(n) = mark_id(part) else {
                let Some((field, offset, files)) = [("ref", leading, &refs), ("video", video_offset, &videos), ("audio", 0, &audios)]
                    .into_iter()
                    .find(|(k, _, _)| part[*k].is_u64())
                else {
                    return Err(changed());
                };
                let i = part[field].as_u64().unwrap() as usize;
                if i == 0 || i > files.len().saturating_sub(if field == "ref" { leading } else { 0 }) {
                    return Err(changed());
                }
                part[field] = json!(i + offset);
                continue;
            };
            let Some(item) = self.items.iter().find(|m| m.id == n).filter(|_| used.insert(n)) else { return Err(changed()) };
            *part = json!({"mark":n,"region":item.region,"point":item.point,"aspect":self.aspect()});
            if let (Some(v), Some(frame)) = (&self.video, item.frame) {
                let time = v.seek_time(frame);
                let upload = times.iter().position(|t| *t == time).unwrap_or_else(|| {
                    times.push(time);
                    times.len() - 1
                });
                part["image"] = json!(format!("upload:{upload}"));
                part["time"] = json!(v.seconds(frame));
            } else {
                part["image"] = json!(self.source.path);
            }
        }
        if used.len() != self.items.len() {
            return Err(changed());
        }
        body["prompt"] = parts;
        body["source"] = json!(self.source.id);
        body["sources"] = json!(sources);
        body["refs"] = Value::Array(refs);
        if !videos.is_empty() {
            body["videos"] = Value::Array(videos);
        }
        if !audios.is_empty() {
            body["audios"] = Value::Array(audios);
        }
        body["maxUnitCredits"] = json!(unit);
        if self.draft["kind"] == "image" {
            body.as_object_mut().unwrap().remove("duration");
            body.as_object_mut().unwrap().remove("sound");
        } else {
            body.as_object_mut().unwrap().remove("transparent");
        }
        Ok(Order::Generate { body, times, total, assets })
    }
}

impl Order {
    fn matches(&self, nodes: &[Value]) -> bool {
        match self {
            Self::Generate { assets, .. } => assets.iter().all(|asset| asset.matches(nodes)),
            Self::Frame { asset, .. } => asset.matches(nodes),
        }
    }

    async fn prepare(self, source: Option<Source>, id: String, name: String) -> Result<Payload, Error> {
        let bad = || Error::Server(t("detail.frameUnreadable"));
        let (mut body, times) = match self {
            Self::Generate { body, times, .. } => (body, times),
            Self::Frame { at, label, time, .. } => {
                let label = t_with(label, &[("name", name), ("time", time)]);
                let file = Original::frame_file(source.ok_or_else(bad)?, Some(at), label).await.map_err(Error::Server)?;
                return Ok(Payload::Frame(file));
            }
        };
        let mut form = Form::new();
        if !times.is_empty() {
            let source = source.ok_or_else(bad)?;
            let files = shotpoet_player::spawn(move || {
                let decoder = Decoder::open(source)?;
                let mut bytes = 0usize;
                let mut files = Vec::new();
                for (i, time) in times.into_iter().enumerate() {
                    let frame = decoder.frame_sized(time, Size::Native)?;
                    let Some(pixels) = image::RgbaImage::from_raw(frame.width, frame.height, Arc::unwrap_or_clone(frame.data)) else {
                        return Ok(None);
                    };
                    let Ok(file) = repaint::image_file(pixels, &format!("mark-{}", i + 1)) else { return Ok(None) };
                    let UploadSource::Bytes(data) = file.source else { return Ok(None) };
                    bytes += data.len();
                    if bytes > 95 << 20 {
                        return Ok(Some(vec![]));
                    }
                    files.push((file.name, file.mime, data));
                }
                Ok(Some(files))
            })
            .await
            .map_err(|_| bad())?
            .ok_or_else(bad)?;
            if files.is_empty() {
                return Err(Error::Server(t_with("agent.composer.tooLarge", &[("size", "95".into())])));
            }
            for (name, mime, bytes) in files {
                let part = Part::bytes(bytes).file_name(name).mime_str(mime.as_deref().unwrap_or("image/png")).map_err(|_| bad())?;
                form = form.part("uploads", part);
            }
        }
        body["requestId"] = json!(id);
        Ok(Payload::Generate(form.text("payload", body.to_string())))
    }
}

impl Canvas {
    pub(super) fn submit_marks(&mut self, editor: Entity<Marks>, action: Submit, cx: &mut Context<Self>) {
        if self.studio.saving
            || self.busy
            || self.closing
            || !self.owner()
            || !matches!(self.studio.editor(), Some(Editor::Marks(e)) if e == editor)
        {
            return;
        }
        let state = editor.read(cx);
        if !state.ready || state.busy || state.enhancing || state.prompt.read(cx).is_composing() {
            return;
        }
        let order = match state.order(action, cx) {
            Ok(order) if order.matches(&self.nodes) => order,
            result => {
                let message = result.err().unwrap_or_else(changed);
                editor.update(cx, |s, cx| {
                    s.error = Some(message);
                    cx.notify()
                });
                return;
            }
        };
        let request = state
            .sent
            .as_ref()
            .filter(|(accepted, _)| accepted == &order)
            .map(|(_, id)| id.clone())
            .unwrap_or_else(|| format!("{}-{}", self.client_key, new_key()));
        let source = state.video.as_ref().and_then(|v| v.source.clone());
        let node = state.source.node.clone();
        let name = self.node(&node).and_then(Original::video).map(|v| v.name).unwrap_or_default();
        let scope = media::Scope::new(self, cx);
        let epoch = self.access_epoch;
        editor.update(cx, |s, cx| {
            s.pause(cx);
            s.busy = true;
            s.menu = None;
            s.error = None;
            if matches!(action, Submit::Generate) {
                s.sent = Some((order.clone(), request.clone()));
            }
            cx.notify();
        });
        self.studio.saving = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let check = order.clone();
            let review = scope.clone();
            let prepared = shotpoet_core::spawn(async move {
                let payload = check.prepare(source, request, name).await?;
                let profile = review.profile().await?;
                Ok((payload, profile, review.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvas.run.startFailed"))));
            let Ok(Some(payload)) = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return None;
                }
                let result = prepared.and_then(|(payload, profile, snapshot)| {
                    this.check_mark_source(&order, snapshot, &node, cx)?;
                    let state = editor.read(cx);
                    if !scope.current(this, cx)
                        || this.closing
                        || this.busy
                        || this.failed
                        || !this.studio.saving
                        || !matches!(this.studio.editor(), Some(Editor::Marks(e)) if e == editor)
                        || state.order(action, cx).as_ref() != Ok(&order)
                    {
                        return Err(Error::Server(changed()));
                    }
                    if let Order::Generate { total, .. } = &order {
                        state.check_credits(*total, this.store.read(cx), Some(&profile)).map_err(Error::Server)?;
                    }
                    Ok(payload)
                });
                match result {
                    Ok(payload) => Some(payload),
                    Err(error) => {
                        this.mark_failed(&editor, error, cx);
                        None
                    }
                }
            }) else {
                return;
            };
            let send = scope.clone();
            let result = shotpoet_core::spawn(async move {
                let reply = match payload {
                    Payload::Frame(file) => Reply::Frame(Box::new(send.client.upload(&file).await?)),
                    Payload::Generate(form) => {
                        let request =
                            send.client.request(Method::POST, "/api/generations")?.header("X-Canvas-Client", &send.key).multipart(form);
                        Reply::Generate(send.client.json::<Value>(request).await?)
                    }
                };
                Ok((reply, send.snapshot().await))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(t("canvas.run.startFailed"))));
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                this.studio.saving = false;
                cx.notify();
                if !scope.current(this, cx) {
                    this.mark_failed(&editor, Error::Server(changed()), cx);
                    return;
                }
                let (reply, snapshot) = match result {
                    Ok(value) => value,
                    Err(error) => return this.mark_failed(&editor, error, cx),
                };
                let check = this.check_mark_source(&order, snapshot, &node, cx);
                if epoch != this.access_epoch {
                    if matches!(check, Err(Error::Unauthorized)) {
                        this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    return;
                }
                let active = matches!(this.studio.editor(), Some(Editor::Marks(e)) if e == editor);
                match reply {
                    Reply::Generate(reply) => {
                        if !this.record_media_result(&reply, cx) {
                            return this.mark_failed(&editor, Error::Server(t("canvas.run.startFailed")), cx);
                        }
                        let Some(snapshot) = check.ok().filter(|_| active) else {
                            if active {
                                this.close_photo(false, cx);
                            }
                            this.cancel_close();
                            toast::error(cx, t("canvasMarks.detached"));
                            return;
                        };
                        let generation = &reply["generation"];
                        let exists = snapshot.content.nodes.iter().chain(&this.nodes).any(|n| n["generation"]["key"] == generation["key"]);
                        this.close_photo(true, cx);
                        if exists {
                            this.load(true, cx);
                        } else {
                            this.place_refinement(generation, &node, cx);
                        }
                    }
                    Reply::Frame(asset) => {
                        if check.is_ok()
                            && active
                            && let Some(original) = this.node(&node).and_then(Original::video)
                        {
                            let nodes = this.extracted_nodes(original, vec![*asset], matches!(action, Submit::Reference), cx);
                            if !nodes.is_empty() {
                                this.studio.saving = true;
                                this.send_marked_still(nodes, cx);
                                return;
                            }
                        }
                        this.mark_failed(&editor, check.err().unwrap_or_else(|| Error::Server(changed())), cx);
                    }
                }
            });
        })
        .detach();
    }

    fn check_mark_source(
        &mut self,
        order: &Order,
        snapshot: Result<Snapshot, Error>,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Result<Snapshot, Error> {
        let snapshot = self.check_media_access(snapshot, cx)?;
        let content = &snapshot.content;
        let current = self.node(node);
        let valid = current.is_some_and(|n| {
            !self.locked(n)
                && content.nodes.iter().any(|remote| {
                    key(remote) == node
                        && remote["frame"] == n["frame"]
                        && !content.frames.iter().any(|f| f["key"] == remote["frame"] && (f["locked"] == true || f["collapsed"] == true))
                })
        });
        if !valid || !order.matches(&content.nodes) || !order.matches(&self.nodes) {
            self.load(true, cx);
            return Err(Error::Server(changed()));
        }
        Ok(snapshot)
    }

    fn mark_failed(&mut self, editor: &Entity<Marks>, error: Error, cx: &mut Context<Self>) {
        self.studio.saving = false;
        self.cancel_close();
        if matches!(error, Error::Unauthorized | Error::WorkspaceGone) {
            if !self.denied {
                self.deny_access(cx);
            }
            if matches!(error, Error::Unauthorized) {
                self.store.update(cx, |_, cx| cx.emit(SessionExpired));
            }
            return;
        }
        if self.denied || !self.owner() {
            return;
        }
        let message = if error.to_string().is_empty() { t("canvas.run.startFailed") } else { translate_server(&error.to_string()) };
        if matches!(self.studio.editor(), Some(Editor::Marks(e)) if &e == editor) {
            editor.update(cx, |s, cx| {
                s.busy = false;
                s.error = Some(message);
                cx.notify();
            });
        } else {
            toast::error(cx, message);
        }
        self.store.update(cx, |s, cx| s.load_profile(cx));
        self.refresh(cx);
        cx.notify();
    }

    pub(in crate::canvas) fn finish_marked_still(&mut self, nodes: &[Value], cx: &mut Context<Self>) -> bool {
        self.studio.saving = false;
        let Some(Editor::Marks(editor)) = self.studio.editor() else { return false };
        editor.update(cx, |state, cx| {
            state.busy = false;
            cx.notify();
        });
        if let Some(draft) = nodes.iter().find(|n| n["kind"] == "draft") {
            self.close_photo(false, cx);
            self.select(vec![key(draft).to_owned()], cx);
            false
        } else {
            if !nodes.is_empty() {
                toast::show(cx, t("detail.frame.addedToCanvas"), true);
            }
            true
        }
    }
}
