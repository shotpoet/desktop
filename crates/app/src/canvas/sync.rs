//! 同一画布的写入按序提交。增量读取与写入交错时从原游标重读，拖动期间保留本机坐标

mod arrange;
mod batch;
mod cover;
mod creation;
mod cuts;
mod dependents;
mod document;
mod jobs;
mod movement;
mod written;

use super::*;
pub(super) use cover::{Coverage, Offsets};
pub(super) use jobs::Job;

pub(super) fn editable(client: &shotpoet_core::api::Client, content: &Content) -> bool {
    client.has_session()
        && if client.is_canvas_guest() {
            content.access.as_deref() == Some("edit")
        } else {
            content.access.as_deref().is_none_or(|s| s.is_empty() || s == "own")
        }
}

pub(super) fn save_retry_delay(error: &Error, failures: u8) -> Option<Duration> {
    let seconds = match error {
        Error::RateLimited { retry_after, .. } => retry_after.unwrap_or(60).max(1),
        Error::Network(_) | Error::Status { status: 408 | 500..=599, .. } => (2_u64 << failures.min(4)).min(30),
        _ => return None,
    };
    Some(Duration::from_secs(seconds))
}

#[derive(Clone)]
pub(super) struct Command {
    method: Method,
    path: String,
    body: Value,
    stills: Vec<inspector::stills::Still>,
    guard: Option<Box<Guard>>,
    on_success: Option<Box<Completion>>,
    move_attempt: Option<u8>,
    arrangement: Option<Box<arrange::Arrangement>>,
    /// 同一步里切换的分镜组设置
    regrid: Option<Box<manage::grids::Switch>>,
}

pub(super) enum Queued {
    Write(Command, Direction),
    History { undo: bool },
}

pub(super) enum PendingHistory {
    Verify { command: std::sync::Arc<Command>, inverse: Command, direction: Direction },
    RetryEdit { command: std::sync::Arc<Command>, direction: Direction },
    Resume,
}

impl Queued {
    fn command(&self) -> Option<&Command> {
        match self {
            Self::Write(cmd, _) => Some(cmd),
            Self::History { .. } => None,
        }
    }
}

#[derive(Clone)]
pub(super) enum Placement {
    Append,
    Continuation,
    First,
    Version(String),
    Import,
}

fn order_first_branch(node: &mut Value, nodes: &[Value]) {
    let Some(id) = layout::parent(node) else { return };
    let order = nodes.iter().filter(|n| layout::parent(n) == Some(id)).filter_map(|n| n["order"].as_i64()).min();
    if let Some(order) = order {
        node["order"] = json!(order.saturating_sub(1));
    }
}

#[derive(Clone)]
enum Guard {
    Group(Value),
    Members(manage::groups::Changes),
    Frame(manage::frames::Guard),
    FrameDrag(manage::frames::DragGuard),
    Cover { keys: HashSet<String>, retried: bool },
    Tidy(edit::Tidy),
    Placement { frames: Vec<Value>, auto: bool, source: Option<String>, inputs: Option<inspector::Launch>, placement: Placement },
    Derive(media::Derivative),
    Replacement(media::Replacement),
    Redirect(media::Redirect),
    Director(director::output::Source),
    Choice(results::Choice),
    Bypass(inspector::Bypass),
    Launch(inspector::Launch),
    Written(written::Written),
    Removal(edit::Members),
    Batch(batch::History),
}

impl Guard {
    fn matches(&self, snapshot: &Snapshot, body: &Value) -> bool {
        let content = &snapshot.content;
        match self {
            Self::Frame(guard) => guard.matches(content),
            Self::FrameDrag(guard) => guard.matches(snapshot),
            Self::Cover { keys, .. } => {
                snapshot.board["mode"] == "free" && cover::changes(&content.frames, &content.nodes, keys).as_ref() == Some(body)
            }
            Self::Tidy(guard) => guard.matches(snapshot),
            Self::Placement { frames, auto, source, inputs, .. } => {
                *auto == (snapshot.board["mode"] == "auto")
                    && inputs.as_ref().is_none_or(|review| review.matches(&content.nodes))
                    && frames.iter().all(|frame| {
                        content.frames.iter().any(|f| {
                            key(f) == key(frame)
                                && f["locked"] != true
                                && f["collapsed"] != true
                                && (*auto || ["x", "y", "w", "h"].iter().all(|field| f[*field].as_f64() == frame[*field].as_f64()))
                        })
                    })
                    && source.as_deref().is_none_or(|id| {
                        let Some(node) = content.nodes.iter().find(|n| key(n) == id) else { return false };
                        let frame =
                            content.frames.iter().find(|f| node["frame"] == f["key"] && f["locked"] != true && f["collapsed"] != true);
                        !*auto || frame.map(key) == frames.first().map(key)
                    })
            }
            Self::Derive(source) => source.matches(snapshot),
            Self::Replacement(expected) => expected.matches(snapshot),
            Self::Redirect(redirect) => redirect.matches(snapshot),
            Self::Director(source) => source.matches(snapshot),
            Self::Choice(choice) => choice.matches(content),
            Self::Bypass(guard) => guard.matches(&content.nodes),
            Self::Launch(review) => review.matches(&content.nodes),
            Self::Written(written) => written.matches(&content.nodes),
            Self::Removal(members) => members.matches(content),
            Self::Batch(batch) => batch.matches(content),
            Self::Group(group) => content.groups.iter().any(|g| manage::groups::same_group(group, g)),
            Self::Members(changes) => changes.matches(content),
        }
    }
}

#[derive(Clone)]
pub(super) enum Completion {
    AgentRun(Value),
    InitialDraft,
    Script {
        session: std::sync::Arc<()>,
        output: String,
        retried: bool,
    },
    Draft {
        retried: bool,
    },
    Version(EntityId, Value),
    Attach(imports::Attachment),
    Link(imports::Attachment),
    Imported,
    Uploaded(u64),
    MarkedStill,
    Story(Box<inspector::script::batch::Created>),
    /// 空白的脚本节点换成已有镜头的脚本，值为要移除的节点
    Board(String),
}

#[derive(PartialEq, Clone, Copy)]
pub(super) enum Direction {
    Normal,
    Inspector(EntityId),
    ForkName,
    Undo,
    Redo,
}

impl Command {
    fn project_rename(&self) -> Option<(&str, &str, &str)> {
        if self.method != Method::PATCH {
            return None;
        }
        let project = self.path.strip_prefix("/api/canvas/projects/")?;
        Some((project, self.body["expectName"].as_str()?, self.body["name"].as_str()?))
    }

    fn retain_rename(&self, notes: &mut guest::Notes) {
        if let Some((_, _, name)) = self.project_rename() {
            notes.project = Some(name.to_owned());
        } else if let Some((panel, id, name)) = self.rename_draft() {
            notes.names.insert((panel, id), name);
        }
    }

    fn rename_draft(&self) -> Option<(Panel, String, String)> {
        if self.method != Method::PATCH {
            return None;
        }
        if let Some(id) = self.path.strip_prefix("/api/canvas/groups/") {
            return Some((Panel::Groups, id.to_owned(), self.body["name"].as_str()?.to_owned()));
        }
        if let Some(id) = self.path.strip_prefix("/api/canvas/templates/") {
            return Some((Panel::Templates, id.to_owned(), self.body["name"].as_str()?.to_owned()));
        }
        let [frame] = array(&self.body["frames"]) else { return None };
        frame["expect"]["title"].as_str()?;
        Some((Panel::Frame, key(frame).to_owned(), frame["title"].as_str()?.to_owned()))
    }

    fn members(path: String, changes: manage::groups::Changes) -> Self {
        Self::new(Method::PUT, path, Value::Null).guarded(Guard::Members(changes))
    }

    fn choice(choice: results::Choice) -> Self {
        let (path, body) = choice.request();
        Self::new(Method::PATCH, path, body).guarded(Guard::Choice(choice))
    }

    fn redirect(path: String, redirect: media::Redirect) -> Self {
        Self::new(Method::PATCH, path, Value::Null).guarded(Guard::Redirect(redirect))
    }

    fn frame(path: String, guard: manage::frames::Guard) -> Self {
        let (method, path, body) = guard.request(path);
        Self::new(method, path, body).guarded(Guard::Frame(guard))
    }

    fn new(method: Method, path: String, body: Value) -> Self {
        Self { method, path, body, stills: vec![], guard: None, on_success: None, move_attempt: None, arrangement: None, regrid: None }
    }

    fn guarded(mut self, guard: Guard) -> Self {
        if matches!(guard, Guard::FrameDrag(_)) {
            self.move_attempt = Some(0);
        }
        self.guard = Some(Box::new(guard));
        self
    }
}

enum Read {
    Snapshot(Snapshot),
    Delta(Delta),
}

impl Read {
    fn content(&self) -> &Content {
        match self {
            Self::Snapshot(snapshot) => &snapshot.content,
            Self::Delta(delta) => &delta.content,
        }
    }
}

impl Canvas {
    pub(super) fn endpoint(&self, part: &str) -> String {
        format!("/api/canvas/boards/{}/{part}", self.board)
    }

    pub(super) fn realtime(&self) -> bool {
        self.at > 0
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
    }

    pub(super) fn retry_board(&mut self, cx: &mut Context<Self>) {
        if self.legacy_layout {
            self.failed = false;
        }
        self.load(true, cx);
    }

    pub(super) fn deny_access(&mut self, cx: &mut Context<Self>) {
        self.keep_unsaved_text(cx);
        self.failed = true;
        self.denied = true;
        self.transfer = None;
        self.guest_notes = Default::default();
        self.read_only = true;
        self.sign_in = false;
        self.refresh_pending = false;
        self.full_pending = false;
        self.requested_asset = None;
        self.board.clear();
        self.name.clear();
        self.title = Default::default();
        self.at = 0;
        self.legacy_layout = false;
        self.room = Default::default();
        self.video_posters.clear(cx);
        self.member_view = None;
        self.watch = None;
        self.viewport_dirty = false;
        self.viewport_timer = None;
        self.nodes.clear();
        self.node_index.clear();
        self.frames.clear();
        self.groups.clear();
        self.reset_editors(cx);
        if self.guest {
            self.store.update(cx, |store, _| store.images = Default::default());
        }
        self.relayout();
        self.sync_photo(cx);
        self.sync_clips(cx);
        cx.notify();
    }

    fn reset_editors(&mut self, cx: &mut Context<Self>) {
        self.studio = Default::default();
        self.samples.clear();
        self.segments.clear();
        self.stop_gallery(cx);
        self.viewer = None;
        self.public_share = None;
        self.playback.reset(cx);
        self.access_epoch += 1;
        self.busy = false;
        self.loading = false;
        self.slots = Default::default();
        self.cancel_close();
        if self.guest && ui::dialog::current(cx).is_some() {
            ui::dialog::cancel(cx);
        }
        self.anchor = None;
        self.sources.clear();
        self.copy = Default::default();
        self.imports.clear(cx);
        self.director = None;
        self.director_job = None;
        self.director_thumbs.borrow_mut().clear();
        self.active_write = None;
        self.pending_history = None;
        self.writes.clear();
        self.jobs.clear();
        self.undo.clear();
        self.redo.clear();
        self.drag = None;
        self.cutter = Default::default();
        self.panel = None;
        self.manage = Default::default();
        self.removal = None;
        self.breakdown = Default::default();
        self.mode_change = None;
        self.chat_open = false;
        self.results = None;
        self.assistant = Default::default();
        self.library = Default::default();
        self.eraser = Default::default();
        self.inspector = Default::default();
        self.reshoot_pending.clear();
    }

    pub(super) fn downgrade(&mut self, cx: &mut Context<Self>) {
        self.retain_guest_text(cx);
        self.read_only = true;
        self.reset_editors(cx);
        self.update_live_access(cx);
        cx.notify();
    }

    pub(super) fn load(&mut self, full: bool, cx: &mut Context<Self>) {
        if self.loading || (!self.guest && self.busy) {
            self.refresh_pending = true;
            self.full_pending |= full;
            return;
        }
        // 旧版坐标必须整板换算，不能直接合并未换算的增量
        let full = std::mem::take(&mut self.full_pending) || full || self.legacy_layout;
        self.refresh_pending = false;
        self.loading = true;
        let client = self.store.read(cx).client.clone();
        let id = self.client_key.clone();
        let slug = self.slug.clone();
        let team = self.store.read(cx).account.workspace.as_ref().map(|team| team.key.clone());
        let member = self.store.read(cx).account.email.clone();
        let board = self.board.clone();
        let since = self.at;
        let revision = self.revision;
        let epoch = self.access_epoch;
        let model_revision = self.assistant.model_revision();
        let initial = board.is_empty();
        cx.spawn(async move |this, cx| {
            let reply = shotpoet_core::spawn(async move {
                if full || board.is_empty() || since == 0 {
                    client.canvas_snapshot_for(&id, &slug, team.as_deref(), &member).await.map(Read::Snapshot)
                } else {
                    client.canvas_delta(&id, &board, since).await.map(Read::Delta)
                }
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if epoch != this.access_epoch {
                    return;
                }
                this.loading = false;
                // 即使有未完成的写入，也立即处理访问权限变化
                match &reply {
                    Ok(Err(Error::Status { status: 403 | 404, .. })) => return this.deny_access(cx),
                    Ok(Err(Error::Unauthorized)) => {
                        this.deny_access(cx);
                        return this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                    }
                    Ok(Ok(data)) if !this.read_only && !editable(&this.client(cx), data.content()) => {
                        let interrupted = this.drag.is_some() || this.busy || this.revision != revision;
                        this.downgrade(cx);
                        if interrupted {
                            this.retain_rename(Some(data.content()), cx);
                            return this.load(true, cx);
                        }
                    }
                    _ => {}
                }
                if this.busy {
                    this.refresh_pending = true;
                    this.full_pending |= full;
                    return;
                }
                if this.revision != revision {
                    this.load(full, cx);
                    return;
                }
                match reply {
                    Ok(Ok(Read::Snapshot(snapshot))) => this.apply_snapshot(snapshot, model_revision, cx),
                    Ok(Ok(Read::Delta(delta))) => {
                        this.apply_delta(delta, cx);
                    }
                    result => {
                        this.failed = true;
                        if !initial && let Ok(Err(err)) = result {
                            this.retry_live(full, err, cx);
                        }
                        if this.closing && this.writes_stalled() {
                            this.close(cx);
                        }
                    }
                }
                if this.refresh_pending && !this.failed {
                    this.refresh(cx);
                } else if !this.failed && !this.loading && this.realtime() {
                    this.poll_disconnected(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_snapshot(&mut self, mut snapshot: Snapshot, model_revision: u64, cx: &mut Context<Self>) {
        let first = self.board.is_empty();
        let board = key(&snapshot.board);
        if board.is_empty() || (!first && board != self.board) {
            self.failed = true;
            return;
        }
        if !self.guest {
            self.assistant.read_models(&snapshot.board, model_revision);
        }
        self.title.linked = serde_json::from_value(snapshot.project["agent"].clone()).ok();
        let name = snapshot.project["name"].as_str().unwrap_or_default();
        if !first
            && !self.legacy_layout
            && !self.realtime()
            && snapshot.content.at == 0
            && !self.failed
            && !self.guest
            && self.name == name
            && self.auto == (snapshot.board["mode"] == "auto")
            && snapshot.content.access.is_none()
            && !self.read_only
            && snapshot.content.frames.is_empty()
            && self.frames.is_empty()
            && self.store.read(cx).account.workspace.is_some()
            && self.nodes == snapshot.content.nodes
            && self.groups == snapshot.content.groups
        {
            self.poll_snapshot(cx);
            return;
        }
        let changed = self.drag_target_changed(&snapshot.content.nodes, snapshot.board["mode"] == "auto");
        self.note_moves(&snapshot.content.nodes, &snapshot.content.frames);
        self.name = name.to_owned();
        self.title.project = key(&snapshot.project).to_owned();
        self.board = board.to_owned();
        self.member_view = snapshot.member_view;
        self.room.member_tag = snapshot.board["memberTag"].as_str().unwrap_or_default().to_owned();
        self.auto = snapshot.board["mode"] == "auto";
        let viewport = &snapshot.board["viewport"];
        let upgrade = snapshot.board["layoutVersion"].as_u64().is_some_and(|version| version < u64::from(LAYOUT_VERSION));
        let may_upgrade = upgrade && editable(&self.client(cx), &snapshot.content);
        let retry_required = may_upgrade && self.legacy_layout && self.failed;
        self.legacy_layout = upgrade;
        let ratio = if upgrade { 622_f64 / 220. } else { 1. };
        let saved = first
            && !self.guest
            && num(&viewport["scale"]) > 0.
            && ["x", "y", "scale"].iter().all(|field| viewport[*field].is_number() && num(&viewport[*field]).is_finite());
        if saved {
            self.scale = (num(&viewport["scale"]) / ratio as f32).clamp(0.05, 8.);
            self.camera = (num(&viewport["x"]), num(&viewport["y"]));
        }
        self.nodes = std::mem::take(&mut snapshot.content.nodes);
        self.reindex_nodes();
        self.settle_run_nodes(true);
        let positions = |nodes: &[Value]| {
            nodes
                .iter()
                .filter(|n| layout::positioned(n))
                .map(|n| (key(n).to_owned(), json!([n["x"], n["y"]])))
                .collect::<serde_json::Map<_, _>>()
        };
        let expected = (may_upgrade && !retry_required).then(|| positions(&self.nodes));
        if upgrade {
            layout::upgrade(&mut self.nodes, ratio);
        }
        self.finish_read(snapshot.content, changed, cx);
        if retry_required {
            self.failed = true;
        }
        if let Some(expected) = expected {
            let mut body = json!({
                "positions":positions(&self.nodes), "layoutVersion":LAYOUT_VERSION, "upgrade":true,
                "expectPositions":expected, "expectMode":snapshot.board["mode"]
            });
            if viewport.is_object() && self.member_view.is_none() && !self.guest {
                body["viewport"] = self.viewport();
            }
            self.enqueue(Command::new(Method::PUT, self.endpoint("layout"), body), Direction::Normal, cx);
        }
        if first {
            // 只有创建项目的客户端添加首张草稿，其他成员打开空画布时不写入
            let created = matches!(std::mem::replace(&mut self.opening, Opening::Normal), Opening::Created);
            if created && self.nodes.is_empty() && self.owner() && self.realtime() && self.auto && !self.closing {
                use shotpoet_core::api::models::{Kind, default_model};
                let models = &self.store.read(cx).acct.models;
                let video_only = default_model(models, Kind::Image).is_none() && default_model(models, Kind::Video).is_some();
                let mut body = self.continuation_draft(&[], if video_only { "video" } else { "image" }, None, cx);
                body["key"] = json!(new_key());
                body["layoutVersion"] = json!(LAYOUT_VERSION);
                let mut command = Command::new(Method::POST, self.endpoint("nodes"), body);
                command.on_success = Some(Box::new(Completion::InitialDraft));
                self.enqueue(command, Direction::Normal, cx);
            }
            if !saved && self.nodes.is_empty() && self.frames.is_empty() {
                self.opening = Opening::WaitingForContent;
            }
            if let Some(asset) = self.requested_asset.take()
                && self.selected.is_empty()
                && let Some(node) = self.nodes.iter().find(|n| {
                    self.boxes.contains_key(key(n))
                        && array(&n["generation"]["outputs"])
                            .iter()
                            .chain(std::iter::once(&n["upload"]["output"]))
                            .any(|out| out["id"] == asset || out["slug"] == asset)
                })
            {
                self.selected.push(key(node).to_owned());
            }
            if !self.selected.is_empty() {
                self.fit(true);
            } else if self.guest {
                self.fit(false);
            } else if !saved || !self.opening_view_visible() {
                self.fit_tree();
            }
        }
        if self.realtime() {
            self.join_room(cx);
        } else if self.guest || self.store.read(cx).account.workspace.is_some() {
            self.poll_snapshot(cx);
        }
    }

    // 只在首次打开时核对成员保存的视口，折叠画框按收起后的范围计算
    fn opening_view_visible(&self) -> bool {
        let (width, height) = self.visible_size();
        let view = Rect::between(self.world(0., 0.), self.world(width, height));
        self.boxes.values().any(|rect| view.overlaps(*rect))
            || self.frames.iter().any(|frame| {
                (frame["collapsed"] == true || self.boxes.is_empty())
                    && self.frame_boxes.get(key(frame)).is_some_and(|rect| view.overlaps(*rect))
            })
    }

    pub(super) fn apply_delta(&mut self, mut delta: Delta, cx: &mut Context<Self>) -> bool {
        if self.legacy_layout || delta.content.at < self.at {
            self.load(true, cx);
            return false;
        }
        let removed: HashSet<_> = delta.removed.iter().map(String::as_str).collect();
        let mut keys = HashSet::with_capacity(delta.content.nodes.len());
        if delta.content.nodes.iter().any(|n| key(n).is_empty() || !keys.insert(key(n)) || removed.contains(key(n)))
            || self.nodes.iter().filter(|n| !removed.contains(key(n)) && !keys.contains(key(n))).count() + keys.len() != delta.total
        {
            self.load(true, cx);
            return false;
        }
        let changed = self.drag_target_changed(&delta.content.nodes, delta.mode == "auto");
        self.note_moves(&delta.content.nodes, &delta.content.frames);
        self.name = delta.name;
        self.auto = delta.mode == "auto";
        if !removed.is_empty() {
            self.nodes.retain(|n| !removed.contains(key(n)));
            self.reindex_nodes();
        }
        for node in std::mem::take(&mut delta.content.nodes) {
            self.merge_node(node);
        }
        self.settle_run_nodes(false);
        self.finish_read(delta.content, changed, cx);
        true
    }

    fn finish_read(&mut self, content: Content, target_changed: bool, cx: &mut Context<Self>) {
        if self.panel == Some(Panel::Mode) && self.mode_change.as_ref().is_some_and(|change| (change["expectMode"] == "auto") != self.auto)
        {
            self.panel = None;
            self.mode_change = None;
            toast::error(cx, t("canvas.history.changed"));
        }
        let editable = editable(&self.client(cx), &content);
        if !editable && !self.read_only {
            self.downgrade(cx);
        }
        if self.guest_notes.project.as_ref() == Some(&self.name) {
            self.guest_notes.project = None;
        }
        self.retain_rename(Some(&content), cx);
        self.at = content.at;
        self.groups = content.groups;
        self.frames = content.frames;
        // 升级成功后重新读取整张画布，换算完成前不允许用新版坐标修改旧版布局
        let was_read_only = self.read_only;
        self.read_only = !editable || self.legacy_layout;
        self.denied = false;
        self.sign_in = self.guest && content.sign_in && !editable;
        self.update_live_access(cx);
        self.failed = false;
        self.finish_fork(cx);
        self.settle_jobs(cx);
        self.confirm_history(cx);
        self.relayout();
        self.grow_frames(cx);
        // 加入时还没有节点，首次收到队友添加的内容时居中
        if matches!(self.opening, Opening::WaitingForContent) && !(self.boxes.is_empty() && self.frame_boxes.is_empty()) {
            self.opening = Opening::Normal;
            if self.drag.is_none() && self.panel.is_none() {
                self.fit(false);
            }
        }
        if (target_changed || !self.drag_valid()) && self.cancel_drag(cx) {
            toast::error(cx, t("canvas.history.changed"));
        }
        self.sync_photo(cx);
        self.director_sync(cx);
        if self.owner() {
            if was_read_only {
                self.fetch_refinement(cx);
            }
            self.refresh_run(cx);
            self.watch_outputs(cx);
        } else {
            self.watch = None;
        }
        self.sync_media(cx);
        self.settle_imports(cx);
    }

    fn sync_media(&mut self, cx: &mut Context<Self>) {
        self.video_posters.retain(&self.nodes, cx);
        self.sync_clips(cx);
        let paths = self.nodes.iter().filter_map(preview).map(str::to_owned).collect();
        self.store.update(cx, |store, cx| store.ensure_images(paths, cx));
        if self.owner()
            && let Some(local) = &self.store.read(cx).local
        {
            local.saver.observe_canvas(&self.name, &self.nodes);
        }
    }

    pub(super) fn refresh_after_cancel(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        self.refresh_pending = true;
        self.full_pending = true;
        self.store.update(cx, |s, cx| s.load_profile(cx));
        self.watch_outputs(cx);
        self.run_next(cx);
        cx.notify();
    }

    /// 生成进度按生成记录查询，节点切换版本后丢弃上个版本的响应
    fn watch_outputs(&mut self, cx: &mut Context<Self>) {
        use futures::{StreamExt as _, stream};
        if self.watch.is_some() || !self.owner() {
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
                if !this.owner() || this.denied || this.client(cx).workspace_gone() {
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
                        Err(Error::Status { status: 403 | 404, .. }) => {
                            this.forget_cancellation(&id, cx);
                            continue;
                        }
                        Err(_) => {
                            retry = true;
                            continue;
                        }
                    };
                    let next = &body["generation"];
                    if key(next) != id
                        || !next["outputs"].is_array()
                        || !this.nodes.iter().any(|n| key(&n["generation"]) == id && pending(n))
                    {
                        this.forget_cancellation(&id, cx);
                        continue;
                    }
                    this.remember_generation(next, cx);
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
                    this.grow_frames(cx);
                    if this.drag.is_none() {
                        this.relayout();
                    }
                    this.sync_media(cx);
                    this.store.update(cx, |s, cx| s.load_profile(cx));
                    cx.notify();
                }
                if retry || changed {
                    this.watch_outputs(cx);
                }
            });
        }));
    }

    fn viewport(&self) -> Value {
        let (camera, scale) = self.focus_glide.as_ref().map_or((self.camera, self.scale), |glide| glide.to);
        json!({"x":camera.0,"y":camera.1,"scale":scale})
    }

    pub(super) fn viewport_changed(&mut self, cx: &mut Context<Self>) {
        self.opening = Opening::Normal;
        self.stop_following(cx);
        cx.notify();
        if !self.owner() {
            return;
        }
        self.viewport_dirty = true;
        self.viewport_timer = Some(cx.spawn(async |this, cx| {
            cx.background_executor().timer(Duration::from_millis(500)).await;
            let _ = this.update(cx, |this, cx| this.save_viewport(cx));
        }));
    }

    pub(super) fn save_viewport(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.viewport_dirty) && self.owner() && !self.board.is_empty() {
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
        let mut command = Command::new(method, path, body);
        if command.method == Method::PATCH
            && command.body["hidden"].is_boolean()
            && let Some(id) = command.path.strip_prefix("/api/canvas/groups/")
        {
            let Some(group) = self.groups.iter().find(|g| key(g) == id) else {
                return toast::error(cx, t("canvas.history.changed"));
            };
            command = command.guarded(Guard::Group(group.clone()));
        }
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_replacement(&mut self, node: &str, asset: String, expected: media::Replacement, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.board.is_empty() || self.in_run(node) {
            return;
        }
        let path = format!("/api/canvas/nodes/{node}/content");
        let command = Command::new(Method::PUT, path, json!({"asset":asset})).guarded(Guard::Replacement(expected));
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_group_changes(&mut self, changes: manage::groups::Changes, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        let command = Command::members(self.endpoint("groups"), changes);
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_removal(&mut self, body: Value, members: edit::Members, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        let mut command = Command::new(Method::POST, self.endpoint("removals"), body);
        if self.realtime() {
            command = command.guarded(Guard::Removal(members));
        }
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_bypass(&mut self, changes: Vec<Value>, cx: &mut Context<Self>) {
        let guard = inspector::Bypass::capture(self, &changes);
        let body = json!({"nodes":changes,"layoutVersion":LAYOUT_VERSION});
        let command = Command::new(Method::PATCH, self.endpoint("nodes"), body).guarded(Guard::Bypass(guard));
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_placed_node(
        &mut self,
        mut node: Value,
        frame: Option<Value>,
        source: Option<String>,
        placement: Placement,
        cx: &mut Context<Self>,
    ) {
        if self.realtime() && matches!(node["kind"].as_str(), Some("draft" | "text" | "script")) && key(&node).is_empty() {
            node["key"] = json!(new_key());
        }
        let template = if let Placement::Version(id) = &placement { self.node(id) } else { None };
        let inputs = inspector::Launch::inputs(self, &node, template);
        if frame.is_none() && (inputs.is_none() || !self.realtime()) {
            if matches!(placement, Placement::First) {
                order_first_branch(&mut node, &self.nodes);
            }
            return self.send(Method::POST, self.endpoint("nodes"), node, cx);
        }
        let (path, body) = if frame.is_some() {
            (self.endpoint("nodes/batch"), json!({"nodes":[node],"frames":[],"layoutVersion":LAYOUT_VERSION}))
        } else {
            (self.endpoint("nodes"), node)
        };
        let command = Command::new(Method::POST, path, body).guarded(Guard::Placement {
            frames: frame.into_iter().collect(),
            auto: self.auto,
            source,
            inputs,
            placement,
        });
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_choice(&mut self, choice: results::Choice, cx: &mut Context<Self>) {
        if self.read_only || self.board.is_empty() {
            return;
        }
        self.enqueue(Command::choice(choice), Direction::Normal, cx);
    }

    pub(super) fn send_redirect(&mut self, redirect: media::Redirect, cx: &mut Context<Self>) {
        self.enqueue(Command::redirect(self.endpoint("nodes"), redirect), Direction::Normal, cx);
    }

    pub(super) fn send_frame(&mut self, guard: manage::frames::Guard, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() || self.board.is_empty() {
            return;
        }
        self.enqueue(Command::frame(self.endpoint("frames"), guard), Direction::Normal, cx);
    }

    pub(super) fn send_frame_drag(&mut self, body: Value, guard: manage::frames::DragGuard, cx: &mut Context<Self>) {
        if self.read_only || !self.realtime() || self.board.is_empty() {
            return;
        }
        let command = Command::new(Method::PATCH, self.endpoint("nodes"), body).guarded(Guard::FrameDrag(guard));
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_edit(&mut self, id: EntityId, patch: Value, cx: &mut Context<Self>) {
        let edit = if let Some(session) = self.script_session(id, &patch) {
            self.node(key(&patch)).map(|n| Completion::Script {
                session,
                output: n["output"].as_str().unwrap_or_default().to_owned(),
                retried: false,
            })
        } else if patch["draft"].is_object()
            && patch["inputs"].is_array()
            && patch["expect"].is_object()
            && patch.as_object().is_some_and(|p| p.len() == 4)
        {
            Some(Completion::Draft { retried: false })
        } else {
            None
        };
        let path = self
            .node(key(&patch))
            .and_then(|n| n["cut"]["edit"].as_str())
            .map_or_else(|| self.endpoint("nodes"), |id| format!("/api/canvas/edits/{id}"));
        let body = json!({"nodes":[patch], "layoutVersion":LAYOUT_VERSION});
        let mut command = Command::new(Method::PATCH, path, body);
        command.on_success = edit.map(Box::new);
        self.enqueue(command, Direction::Inspector(id), cx);
    }

    pub(super) fn send_launch(
        &mut self,
        path: String,
        body: Value,
        review: inspector::Launch,
        completion: Option<Completion>,
        cx: &mut Context<Self>,
    ) {
        self.send_generation(path, body, vec![], review, completion, cx);
    }

    pub(super) fn send_generation(
        &mut self,
        path: String,
        body: Value,
        stills: Vec<inspector::stills::Still>,
        review: inspector::Launch,
        completion: Option<Completion>,
        cx: &mut Context<Self>,
    ) {
        if !self.owner() || self.denied || self.board.is_empty() {
            return;
        }
        let mut command = Command::new(Method::POST, path, body).guarded(Guard::Launch(review));
        command.stills = stills;
        command.on_success = completion.map(Box::new);
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn retain_pending_renames(&mut self) {
        for command in self.active_write.as_deref().into_iter().chain(self.writes.iter().filter_map(Queued::command)) {
            command.retain_rename(&mut self.guest_notes);
        }
    }

    /// 有内容修改正在保存或排队，只记录视口的请求除外
    #[cfg(target_os = "macos")]
    pub(super) fn writing_content(&self) -> bool {
        let content = |command: &Command| command.body["viewport"].is_null();
        (self.busy && self.active_write.as_deref().is_none_or(content))
            || self.writes.iter().any(|entry| entry.command().is_none_or(content))
    }

    pub(super) fn saving_title(&self) -> bool {
        self.active_write
            .as_deref()
            .into_iter()
            .chain(self.writes.iter().filter_map(Queued::command))
            .any(|cmd| cmd.project_rename().is_some())
    }

    /// 连续添加时，排队中和等待回执的节点也占据画布位置
    pub(super) fn pending_nodes(&self) -> impl Iterator<Item = &Value> {
        self.active_write.as_deref().into_iter().chain(self.writes.iter().filter_map(Queued::command)).flat_map(|command| {
            if command.method == Method::POST && command.path.ends_with("/nodes/batch") {
                array(&command.body["nodes"])
            } else if command.method == Method::POST && command.path.ends_with("/nodes") {
                std::slice::from_ref(&command.body)
            } else {
                &[]
            }
        })
    }

    pub(super) fn pending_frames(&self) -> impl Iterator<Item = &Value> {
        self.active_write.as_deref().into_iter().chain(self.writes.iter().filter_map(Queued::command)).flat_map(|command| {
            if command.method == Method::POST && command.path.ends_with("/nodes/batch") {
                array(&command.body["frames"])
            } else if command.method == Method::POST && command.path.ends_with("/frames") {
                std::slice::from_ref(&command.body)
            } else {
                &[]
            }
        })
    }

    pub(super) fn send_pieces(&mut self, nodes: Vec<Value>, frames: Vec<Value>, cx: &mut Context<Self>) {
        self.enqueue_import(nodes, frames, None, None, cx);
    }

    pub(super) fn send_import(&mut self, nodes: Vec<Value>, attachment: Option<imports::Attachment>, cx: &mut Context<Self>) {
        self.enqueue_import(nodes, vec![], Some(attachment.map_or(Completion::Imported, Completion::Attach)), None, cx);
    }

    pub(super) fn send_upload(&mut self, node: Value, batch: u64, cx: &mut Context<Self>) {
        self.enqueue_import(vec![node], vec![], Some(Completion::Uploaded(batch)), None, cx);
    }

    pub(super) fn send_story(
        &mut self,
        nodes: Vec<Value>,
        frames: Vec<Value>,
        created: inspector::script::batch::Created,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_import(nodes, frames, Some(Completion::Story(Box::new(created))), None, cx);
    }

    pub(super) fn send_board(&mut self, node: Value, old: String, cx: &mut Context<Self>) {
        self.enqueue_import(vec![node], vec![], Some(Completion::Board(old)), None, cx);
    }

    /// 移除被替换的空白节点，保持当前选择
    fn drop_blank(&mut self, old: String, cx: &mut Context<Self>) {
        let chosen = std::mem::replace(&mut self.selected, vec![old]);
        self.removal = self.confirm_removal(cx);
        self.selected = chosen;
        self.remove(false, cx);
    }

    pub(super) fn send_link(&mut self, patch: Value, link: imports::Attachment, cx: &mut Context<Self>) {
        let body = json!({"nodes":[patch],"layoutVersion":LAYOUT_VERSION});
        let mut command = Command::new(Method::PATCH, self.endpoint("nodes"), body);
        command.on_success = Some(Box::new(Completion::Link(link)));
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn send_derived(
        &mut self,
        nodes: Vec<Value>,
        frames: Vec<Value>,
        source: media::Derivative,
        marked: bool,
        cx: &mut Context<Self>,
    ) {
        self.enqueue_import(nodes, frames, marked.then_some(Completion::MarkedStill), Some(Guard::Derive(source)), cx);
    }

    pub(super) fn send_director_outputs(&mut self, nodes: Vec<Value>, source: director::output::Source, cx: &mut Context<Self>) {
        self.enqueue_import(nodes, vec![], None, Some(Guard::Director(source)), cx);
    }

    fn enqueue_import(
        &mut self,
        nodes: Vec<Value>,
        frames: Vec<Value>,
        completion: Option<Completion>,
        source: Option<Guard>,
        cx: &mut Context<Self>,
    ) {
        let mut ids: HashSet<_> = nodes.iter().filter_map(|n| n["frame"].as_str().filter(|id| !id.is_empty())).collect();
        for frame in &frames {
            ids.remove(key(frame));
        }
        let body = json!({"nodes":nodes,"frames":frames,"layoutVersion":LAYOUT_VERSION});
        let mut command = Command::new(Method::POST, self.endpoint("nodes/batch"), body);
        if let Some(source) = source {
            command = command.guarded(source);
        } else if !ids.is_empty() && self.realtime() {
            let frames: Vec<_> = self.frames.iter().filter(|f| ids.contains(key(f))).cloned().collect();
            if frames.len() != ids.len() {
                if matches!(completion, Some(Completion::MarkedStill)) {
                    self.finish_marked_still(&[], cx);
                }
                return toast::error(cx, t("canvas.history.changed"));
            }
            command =
                command.guarded(Guard::Placement { frames, auto: self.auto, source: None, inputs: None, placement: Placement::Import });
        }
        command.on_success = completion.map(Box::new);
        self.enqueue(command, Direction::Normal, cx);
    }

    pub(super) fn name_fork(&mut self, key: String, name: String, cx: &mut Context<Self>) {
        self.name_nodes(&[(key, name)], cx);
    }

    /// 为刚建立的节点补写名称，与建立节点合为一次撤销
    pub(super) fn name_nodes(&mut self, names: &[(String, String)], cx: &mut Context<Self>) {
        if names.is_empty() {
            return;
        }
        let nodes: Vec<_> = names.iter().map(|(key, name)| json!({"key":key,"name":name,"expectName":""})).collect();
        let body = json!({"nodes":nodes,"layoutVersion":LAYOUT_VERSION});
        let command = Command::new(Method::PATCH, self.endpoint("nodes"), body);
        self.writes.push_front(Queued::Write(command, Direction::ForkName));
        self.run_next(cx);
    }

    fn enqueue(&mut self, command: Command, direction: Direction, cx: &mut Context<Self>) {
        self.writes.push_back(Queued::Write(command, direction));
        self.run_next(cx);
    }

    pub(super) fn history(&mut self, undo: bool, cx: &mut Context<Self>) {
        if self.read_only || self.closing || self.denied || self.board.is_empty() || self.retry_pending_text(cx) {
            return;
        }
        self.flush_inspector(cx);
        self.writes.push_back(Queued::History { undo });
        self.run_next(cx);
    }

    // 之前的写入成功后才有对应的逆操作
    fn history_command(&mut self, undo: bool, cx: &mut Context<Self>) -> Option<(Command, Direction)> {
        let mut command = loop {
            let Some(mut command) = (if undo { self.undo.pop() } else { self.redo.pop() }) else {
                toast::error(cx, t(if undo { "canvas.history.noUndo" } else { "canvas.history.noRedo" }));
                return None;
            };
            if !command.skip_launched(&self.nodes) {
                break command;
            }
        };
        let queued = match command.guard.as_deref() {
            Some(Guard::Choice(choice)) => choice.queued(self),
            Some(Guard::Redirect(redirect)) => redirect.queued(self),
            Some(Guard::Bypass(guard)) => guard.queued(self),
            Some(Guard::Written(written)) => written.queued(self),
            _ => command.draft_queued(self),
        };
        if queued {
            (if undo { &mut self.undo } else { &mut self.redo }).push(command);
            toast::error(cx, t("canvas.run.locked"));
            return None;
        }
        let pending = match command.guard.as_deref() {
            Some(Guard::Batch(group)) => group.pending(self),
            Some(Guard::Removal(members)) => members.pending(self),
            Some(Guard::Redirect(redirect)) => redirect.pending(self),
            _ => false,
        };
        if pending {
            (if undo { &mut self.undo } else { &mut self.redo }).push(command);
            toast::error(cx, t("canvas.history.changed"));
            return None;
        }
        if command.path.ends_with("/layout") && command.body["clearPositions"] == true {
            command.include_new_positions(self);
        }
        if !command.prepare_history(self, cx) {
            self.cancel_pending_history();
            toast::error(cx, t("canvas.history.conflict"));
            return None;
        }
        Some((command, if undo { Direction::Undo } else { Direction::Redo }))
    }

    fn next_write(&mut self, cx: &mut Context<Self>) -> Option<(Command, Direction)> {
        while let Some(entry) = self.writes.pop_front() {
            match entry {
                Queued::Write(command, direction) if command.arrangement.is_some() => {
                    if let Some(command) = self.settle_arrangement(command, cx) {
                        return Some((command, direction));
                    }
                }
                Queued::Write(command, direction) => return Some((command, direction)),
                Queued::History { undo } => {
                    if let Some(next) = self.history_command(undo, cx) {
                        return Some(next);
                    }
                }
            }
        }
        None
    }

    fn cancel_pending_history(&mut self) {
        self.writes.retain(|entry| matches!(entry, Queued::Write(..)));
    }

    /// 写入在等待连接恢复，关闭画布时不再等候
    pub(super) fn writes_stalled(&self) -> bool {
        self.failed && !self.busy && self.pending_history.is_some()
    }

    pub(super) fn unsaved_writes(&self) -> bool {
        !self.imports.ready.is_empty()
            || self.writes.iter().filter_map(Queued::command).any(|command| !command.body["viewport"].is_object())
    }

    pub(super) fn run_next(&mut self, cx: &mut Context<Self>) {
        self.settle_imports(cx);
        if self.busy {
            return;
        }
        if self.arrangement_outdated() {
            self.pending_history = Some(Box::new(PendingHistory::Resume));
        }
        if self.pending_history.is_some() {
            if !self.loading {
                self.load(true, cx);
            }
            return;
        }
        let Some((command, direction)) = self.next_write(cx) else {
            if self.closing && !self.slots.active() && !self.imports.uploading() {
                self.close(cx);
            } else if self.refresh_pending {
                self.refresh(cx);
            }
            return;
        };
        self.busy = true;
        self.revision += 1;
        let epoch = self.access_epoch;
        cx.notify();
        let client = self.store.read(cx).client.clone();
        let id = self.client_key.clone();
        let realtime = self.realtime();
        let since = self.at;
        let slug = self.slug.clone();
        let board = self.board.clone();
        let team = self.store.read(cx).account.workspace.as_ref().map(|team| team.key.clone());
        let collaborative = team.is_some() || self.guest || self.has_peers();
        let mut command = std::sync::Arc::new(command);
        self.active_write = Some(command.clone());
        if command.arrangement.is_some() {
            self.relayout();
        }
        let queued_name = self.queue_cut_name(&command, cx);
        let replay = match command.guard.as_deref() {
            Some(Guard::Members(changes)) if matches!(direction, Direction::Undo | Direction::Redo) => {
                Some(changes.replay(self, &command.path, cx))
            }
            _ => None,
        };
        cx.spawn(async move |this, cx| {
            let rename = if let Some((store, ready)) = queued_name {
                let saved = ready.await;
                let resume = this.update(cx, |this, cx| {
                    if this.denied || this.access_epoch != epoch {
                        return false;
                    }
                    if saved.is_err() || this.cut_name_store(cx).as_ref() != Some(&store) {
                        this.cut_name_blocked(&command, direction, cx);
                        return false;
                    }
                    true
                });
                if !matches!(resume, Ok(true)) {
                    return;
                }
                saved.ok().map(|edit| (store, edit))
            } else {
                None
            };
            let request = command.clone();
            let write = async move {
                if manage::templates::is_template(&request.path) {
                    return manage::templates::write(&client, &id, request.method.clone(), &request.path, &request.body).await;
                }
                // 取帧较慢，在核对节点之前完成
                let attached = if request.stills.is_empty() {
                    None
                } else {
                    Some(inspector::stills::attach(request.body.clone(), request.stills.clone()).await)
                };
                let mut ordered = None;
                let mut occupied = None;
                if request.move_attempt.is_some_and(|attempt| attempt > 0) {
                    let snapshot = client.canvas_snapshot(&id, &slug, team.as_deref()).await?;
                    if !editable(&client, &snapshot.content) || snapshot.content.at == 0 {
                        return Err(Error::Status { status: 403, message: String::new() });
                    }
                    if key(&snapshot.board) != board || snapshot.board["mode"] != "free" {
                        return Err(Error::Status { status: 409, message: String::new() });
                    }
                    let saved = request.move_confirmed(&snapshot.content.nodes, &snapshot.content.frames)?;
                    if let Some(Guard::FrameDrag(guard)) = request.guard.as_deref() {
                        let matches = if saved { guard.reversed().matches(&snapshot) } else { guard.matches(&snapshot) };
                        if !matches {
                            return Err(Error::Status { status: 409, message: String::new() });
                        }
                    }
                    if saved {
                        return Ok((200, Value::Null));
                    }
                } else if let Some(guard) = request.guard.as_deref() {
                    let snapshot = client.canvas_snapshot(&id, &slug, team.as_deref()).await?;
                    let live = matches!(
                        guard,
                        Guard::Frame(_)
                            | Guard::FrameDrag(_)
                            | Guard::Cover { .. }
                            | Guard::Placement { .. }
                            | Guard::Batch(_)
                            | Guard::Bypass(_)
                            | Guard::Redirect(_)
                            | Guard::Removal(_)
                    );
                    let owner = matches!(
                        guard,
                        Guard::Launch(_)
                            | Guard::Written(_)
                            | Guard::Derive(_)
                            | Guard::Director(_)
                            | Guard::Replacement(_)
                            | Guard::Redirect(_)
                    );
                    if (owner && client.is_canvas_guest())
                        || (live || owner || matches!(guard, Guard::Choice(_) | Guard::Tidy(_) | Guard::Group(_) | Guard::Members(_)))
                            && (!editable(&client, &snapshot.content) || (live && snapshot.content.at == 0))
                    {
                        return Err(Error::Status { status: 403, message: String::new() });
                    }
                    if key(&snapshot.board) != board || !guard.matches(&snapshot, &request.body) {
                        return Err(Error::Status { status: 409, message: String::new() });
                    }
                    if let Guard::Placement { placement: Placement::First, .. } = guard {
                        let mut body = request.body.clone();
                        let node = if body["nodes"].is_array() { &mut body["nodes"][0] } else { &mut body };
                        order_first_branch(node, &snapshot.content.nodes);
                        ordered = Some(body);
                    } else if collaborative && matches!(guard, Guard::Placement { placement: Placement::Continuation, .. }) {
                        occupied = Some(snapshot.content.nodes);
                    }
                }
                if let Some(edit) = request.cut_edit() {
                    ordered = Some(request.rename_cut(edit, &client, &id, &slug, team.as_deref(), &board).await?);
                }
                if let Some((project, before, name)) = request.project_rename() {
                    let current = client.canvas_projects().await?;
                    let saved = |items: &[shotpoet_core::api::canvas_projects::CanvasProject]| {
                        items.iter().any(|p| p.key == project && p.name == name)
                    };
                    if saved(&current) {
                        return Ok((200, json!({"name":name})));
                    }
                    if !current.iter().any(|p| p.key == project && p.name == before) {
                        return Err(Error::Status { status: 409, message: String::new() });
                    }
                    let result = client.canvas_write(&id, Method::PATCH, &request.path, &json!({"name":name})).await;
                    if matches!(result, Err(Error::Network(_) | Error::Status { status: 408 | 500..=599, .. }))
                        && let Ok(items) = client.canvas_projects().await
                        && saved(&items)
                    {
                        return Ok((200, json!({"name":name})));
                    }
                    return result;
                }
                if let Some(Guard::Choice(choice)) = request.guard.as_deref() {
                    return choice.write(&client, &id, &board, &slug, team.as_deref()).await;
                }
                if let Some(Guard::Redirect(redirect)) = request.guard.as_deref() {
                    return redirect.write(&client, &id, &board, &slug, team.as_deref()).await;
                }
                if let Some(Guard::Members(changes)) = request.guard.as_deref() {
                    return changes.write(&client, &id, &request.path).await;
                }
                // 核对通过后转到队列外等待结果
                if realtime && request.model_work().is_some() {
                    return Ok((202, Value::Null));
                }
                if let Some((body, files)) = attached {
                    return client.canvas_generate(&id, &body, &files).await;
                }
                if realtime {
                    let body = ordered.as_ref().unwrap_or(&request.body);
                    let mut result = request.send(&client, &id, body).await;
                    if request.method == Method::POST {
                        request.confirm_creation(&client, &id, &board, since, occupied, &mut result).await;
                    }
                    // 回执丢失后按本次写入的字段确认，保留这一步的撤销记录和后续队列
                    if matches!(result, Err(Error::Network(_) | Error::Status { status: 408 | 500..=599, .. }))
                        && let Some(patch) = request.edit_patch(direction)
                        && let Ok(delta) = client.canvas_delta(&id, &board, since).await
                        && delta.content.at >= since
                        && editable(&client, &delta.content)
                        && !delta.removed.iter().any(|id| id == key(patch))
                        && Command::edit_confirmed(patch, &delta.content.nodes)
                    {
                        let node = delta.content.nodes.iter().find(|n| key(n) == key(patch));
                        let saved = if request.cut_edit().is_some() {
                            node.map(|n| n["cut"].clone()).unwrap_or_default()
                        } else {
                            json!({"nodes":node.into_iter().collect::<Vec<_>>()})
                        };
                        return Ok((200, saved));
                    }
                    if let Some(Guard::Written(written)) = request.guard.as_deref() {
                        match &result {
                            // 旧版本已从节点中删除
                            Err(Error::Status { status: 404, .. }) => {
                                return Err(Error::Status { status: 409, message: String::new() });
                            }
                            Err(Error::Network(_) | Error::Status { status: 408 | 500..=599, .. }) => {
                                if let Ok(delta) = client.canvas_delta(&id, &board, since).await
                                    && editable(&client, &delta.content)
                                    && let Some(saved) = written.confirmed(&delta.content.nodes)
                                {
                                    return Ok((200, saved));
                                }
                            }
                            _ => {}
                        }
                    }
                    let mut reply = result?;
                    if let Some(Guard::Batch(group)) = request.guard.as_deref() {
                        group.finish(&client, &id, &slug, team.as_deref(), &board, &mut reply.1).await;
                    }
                    if let Some(Guard::Frame(guard)) = request.guard.as_deref()
                        && let Some(body) = guard.restore()
                    {
                        client.canvas_write(&id, Method::PATCH, &format!("/api/canvas/boards/{board}/nodes"), &body).await?;
                    }
                    Ok(reply)
                } else {
                    client.snapshot_write(&id, &slug, request.method.clone(), &request.path, &request.body).await
                }
            };
            let result = if let Some(replay) = replay {
                shotpoet_core::spawn(replay).await.map(|result| {
                    result.map(|(prepared, reply)| {
                        command = std::sync::Arc::new(Command::members(command.path.clone(), prepared));
                        (200, reply)
                    })
                })
            } else {
                shotpoet_core::spawn(write).await
            }
            .unwrap_or_else(|_| Err(Error::Server(t("canvas.layout.saveFailed"))));
            let _ = this.update(cx, |this, cx| {
                if this.denied || this.access_epoch != epoch {
                    return;
                }
                if let Some((store, edit)) = rename
                    && this.cut_name_store(cx).as_ref() == Some(&store)
                {
                    let saved = result.as_ref().ok().and_then(|(_, value)| value["name"].as_str().zip(value["revision"].as_i64()));
                    store.update(cx, |store, cx| store.finish_cut_name(edit, saved, cx));
                }
                if let Err(err) = &result {
                    // 协作端可能已经调整过画框。重新读取落点，保留队列里的编辑与撤销请求
                    if let Some(Guard::Cover { keys, retried }) = command.guard.as_deref() {
                        this.busy = false;
                        this.active_write = None;
                        this.relayout();
                        if matches!(err, Error::Unauthorized) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        } else {
                            if !retried && matches!(err, Error::Status { status: 409, .. }) {
                                this.manage.cover.retry = Some((keys.clone(), command.body.clone()));
                            }
                            this.full_pending = true;
                            this.refresh_pending = true;
                            this.run_next(cx);
                        }
                        cx.notify();
                        return;
                    }
                    if this.retry_move(&command, direction, err, cx) {
                        return;
                    }
                    if matches!(err, Error::Status { status: 409, .. })
                        && matches!(direction, Direction::Undo | Direction::Redo)
                        && matches!(
                            command.on_success.as_deref(),
                            Some(Completion::Script { retried: false, .. } | Completion::Draft { retried: false })
                        )
                    {
                        this.busy = false;
                        this.active_write = None;
                        this.pending_history = Some(Box::new(PendingHistory::RetryEdit { command, direction }));
                        this.load(true, cx);
                        return;
                    }
                    // 保存失败后，排队的撤销不能落到更早的编辑上
                    this.cancel_pending_history();
                    if direction == Direction::Normal {
                        command.retain_rename(&mut this.guest_notes);
                    }
                }
                this.busy = false;
                this.active_write = None;
                if result.is_err() && command.arrangement.is_some() {
                    this.relayout();
                }
                match result {
                    Ok((_, ref reply))
                        if matches!(command.guard.as_deref(), Some(Guard::Members(_)))
                            && matches!(direction, Direction::Undo | Direction::Redo)
                            && array(reply).is_empty() =>
                    {
                        this.writes.push_front(Queued::History { undo: direction == Direction::Undo });
                        this.refresh_pending = true;
                        this.run_next(cx);
                    }
                    Ok(_) if realtime && command.model_work().is_some() => {
                        this.start_job(&command, cx);
                        this.run_next(cx);
                    }
                    Ok((code, reply)) => {
                        if let Direction::Inspector(id) = direction {
                            this.inspector_result(id, None);
                        }
                        this.complete(&command, direction, code, &reply, cx);
                        this.run_next(cx);
                    }
                    Err(Error::Status { status: 409, .. }) if command.move_attempt.is_some() => {
                        this.move_conflict(&command, direction, cx);
                    }
                    Err(err) if manage::templates::is_template(&command.path) => {
                        this.cancel_close();
                        this.template_error(&command.method, &err, cx);
                        if !matches!(err, Error::Unauthorized) {
                            this.run_next(cx);
                        }
                    }
                    Err(Error::Status { status: 409, .. })
                        if direction == Direction::Normal
                            && let Some((panel, id, value)) = command.rename_draft() =>
                    {
                        this.keep_rename(panel, id, value, cx);
                        this.cancel_close();
                        this.full_pending = true;
                        this.refresh_pending = true;
                        this.run_next(cx);
                    }
                    Err(Error::Network(_) | Error::Status { status: 408 | 409 | 500..=599, .. })
                        if !this.closing
                            && let Some(Completion::Link(link)) = command.on_success.as_deref()
                            && let Some(link) = link.again() =>
                    {
                        this.imports.ready.push(link);
                        this.pending_history = Some(Box::new(PendingHistory::Resume));
                        this.run_next(cx);
                    }
                    Err(err)
                        if matches!(command.guard.as_deref(), Some(Guard::Group(_) | Guard::Members(_)))
                            && !matches!(err, Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 403, .. }) =>
                    {
                        this.cancel_close();
                        let history = matches!(direction, Direction::Undo | Direction::Redo);
                        let conflict = matches!(err, Error::Status { status: 404 | 409, .. });
                        if history && !conflict {
                            let stack = if direction == Direction::Undo { &mut this.undo } else { &mut this.redo };
                            stack.push(std::sync::Arc::unwrap_or_clone(command));
                        }
                        let message = if conflict {
                            t(if history { "canvas.history.conflict" } else { "canvas.history.changed" })
                        } else {
                            t("canvasGroups.unconfirmed")
                        };
                        toast::error(cx, message);
                        this.refresh_pending = true;
                        this.full_pending = true;
                        this.run_next(cx);
                    }
                    Err(err) => {
                        if this.legacy_layout && command.body["upgrade"] == true {
                            this.failed = true;
                        }
                        if command.body["onlyUnplaced"] == true && command.body["mode"].is_null() {
                            match err {
                                Error::Unauthorized => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                                Error::Status { status: 403 | 404 | 409, .. } => this.load(true, cx),
                                _ => this.retry_live(true, err, cx),
                            }
                            this.run_next(cx);
                            cx.notify();
                            return;
                        }
                        this.cancel_close();
                        let conflict = matches!(err, Error::Status { status: 409, .. });
                        let project_conflict = conflict && command.project_rename().is_some();
                        let rename_unconfirmed = direction == Direction::Normal
                            && matches!(err, Error::Network(_) | Error::Status { status: 408 | 500..=599, .. })
                            && (command.project_rename().is_some() || command.rename_draft().is_some());
                        let group_denied = matches!(err, Error::Status { status: 403, .. })
                            && (command.path.starts_with("/api/canvas/groups/") || command.path == this.endpoint("groups"));
                        let launch_conflict = conflict && matches!(command.guard.as_deref(), Some(Guard::Launch(_)));
                        let replacement_failure = if let Some(Guard::Replacement(expected)) = command.guard.as_deref() {
                            match &err {
                                Error::Status { status: 403, .. } => Some("errors.http.forbidden"),
                                Error::Status { status: 404, .. } => Some("canvas.node.replaceFailed"),
                                Error::Status { status: 409, .. } => Some(expected.conflict()),
                                Error::Network(_) | Error::Status { status: 408 | 500..=599, .. } => Some("canvasReplace.unconfirmed"),
                                _ => None,
                            }
                        } else {
                            None
                        };
                        let uploaded = matches!(command.on_success.as_deref(), Some(Completion::Uploaded(_)))
                            .then(|| key(&command.body["nodes"][0]).to_owned());
                        let derived = matches!(command.guard.as_deref(), Some(Guard::Derive(_) | Guard::Director(_)))
                            && command.body["nodes"][0]["kind"] == "asset";
                        // 权限变化和整板升级失败时，队列中的写入都不能再提交
                        let fatal = matches!(err, Error::Unauthorized | Error::WorkspaceGone | Error::Status { status: 403, .. })
                            || (this.legacy_layout && command.body["upgrade"] == true);
                        let dropped = if fatal {
                            std::mem::take(&mut this.writes)
                                .into_iter()
                                .filter_map(|entry| match entry {
                                    Queued::Write(command, direction) => Some((command, direction)),
                                    Queued::History { .. } => None,
                                })
                                .collect()
                        } else {
                            dependents::take(&mut this.writes, &command, direction)
                        };
                        let failed = || std::iter::once(command.as_ref()).chain(dropped.iter().map(|(command, _)| command));
                        let sent = match direction {
                            Direction::Inspector(id) => Some((id, &command.body["nodes"][0])),
                            _ => None,
                        };
                        let edits = sent.is_some() || dropped.iter().any(|(_, origin)| matches!(origin, Direction::Inspector(_)));
                        let retry = edits && this.retry_inspector(&err, sent, cx);
                        if realtime
                            && matches!(err, Error::Network(_) | Error::Status { status: 408 | 500..=599, .. })
                            && (command.move_attempt.is_some() || command.edit_patch(direction).is_some())
                            && let Some(inverse) = this.inverse(&command, 200, &Value::Null)
                        {
                            this.pending_history = Some(Box::new(PendingHistory::Verify { command: command.clone(), inverse, direction }));
                        } else if !this.writes.is_empty()
                            && matches!(err, Error::Network(_) | Error::Decode(_) | Error::Status { status: 404 | 408 | 500..=599, .. })
                        {
                            // 连接恢复并读到最新画布后再提交其余写入
                            this.pending_history = Some(Box::new(PendingHistory::Resume));
                        }
                        if failed().any(|command| this.saves_director(command)) {
                            this.director_error(&err, array(&command.body["nodes"]), cx);
                        }
                        if failed().any(|command| matches!(command.on_success.as_deref(), Some(Completion::MarkedStill))) {
                            this.finish_marked_still(&[], cx);
                        }
                        if let Some(first) = this.reshoot_pending.first()
                            && failed().any(|command| key(&command.body["nodes"][0]) == first)
                        {
                            this.reshoot_pending.clear();
                        }
                        let edit_conflict = conflict && matches!(direction, Direction::Inspector(_));
                        let launch_dropped = dropped.iter().any(|(command, _)| matches!(command.guard.as_deref(), Some(Guard::Launch(_))));
                        for (pending, origin) in dropped.iter().rev() {
                            pending.retain_rename(&mut this.guest_notes);
                            if let Direction::Inspector(id) = origin {
                                this.inspector_result(*id, Some((&pending.body, retry)));
                            }
                        }
                        match direction {
                            Direction::Inspector(id) => this.inspector_result(id, Some((&command.body, retry))),
                            Direction::Undo | Direction::Redo if !conflict && this.pending_history.is_none() => {
                                let history = if direction == Direction::Undo { &mut this.undo } else { &mut this.redo };
                                history.push(std::sync::Arc::unwrap_or_clone(command));
                            }
                            _ => {}
                        }
                        if matches!(err, Error::Unauthorized) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                        let message = if group_denied {
                            t(if this.guest { "canvasCollab.shareChanged" } else { "errors.http.forbidden" })
                        } else if project_conflict {
                            t("canvas.history.renameConflict")
                        } else if rename_unconfirmed {
                            t("canvasCollab.renameUnconfirmed")
                        } else if let Some(key) = replacement_failure {
                            t(key)
                        } else if derived && !matches!(err, Error::Unauthorized | Error::WorkspaceGone) {
                            t("canvas.extract.detached")
                        } else if launch_conflict {
                            t("canvas.run.reason.changed")
                        } else if conflict {
                            t(if !matches!(direction, Direction::Undo | Direction::Redo) {
                                "canvas.history.changed"
                            } else {
                                "canvas.history.conflict"
                            })
                        } else if err.to_string().is_empty() {
                            t("canvas.layout.saveFailed")
                        } else {
                            translate_server(&err.to_string())
                        };
                        if retry && matches!(direction, Direction::Inspector(_)) {
                            if launch_dropped {
                                toast::show(cx, t("canvasInspector.retrying"), false);
                            }
                            if this.pending_history.is_none() && !this.writes.is_empty() {
                                this.run_next(cx);
                            }
                            cx.notify();
                            return;
                        }
                        if let Some(id) = uploaded {
                            this.imports.refuse(&id, &message);
                        }
                        if !edit_conflict {
                            toast::error(cx, message);
                        } else if launch_dropped {
                            toast::error(cx, t("canvas.run.reason.changed"));
                        }
                        if this.writes.is_empty() {
                            this.load(true, cx);
                        } else {
                            this.refresh_pending = true;
                            this.full_pending = true;
                            this.run_next(cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn complete(&mut self, command: &Command, direction: Direction, code: u16, reply: &Value, cx: &mut Context<Self>) {
        if matches!(command.guard.as_deref(), Some(Guard::Cover { .. })) {
            self.adjust_frame_history(&command.body);
        }
        if let Some(Completion::Version(id, value)) = command.on_success.as_deref() {
            self.submitted_version(*id, value);
        }
        // 另存和命名作为一次撤销，删除副本时也要核对名称
        if direction == Direction::ForkName
            && let Some(undo) = self.undo.last_mut()
            && let Some(nodes) = undo.body.get_mut("expect").and_then(|v| v.get_mut("nodes"))
            && array(&command.body["nodes"]).iter().all(|named| nodes.get(key(named)).is_some())
        {
            for named in array(&command.body["nodes"]) {
                nodes[key(named)]["name"] = named["name"].clone();
            }
        } else if !matches!(command.on_success.as_deref(), Some(Completion::InitialDraft))
            && let Some(inverse) = self.inverse(command, code, reply)
        {
            self.record_history(command, inverse, direction);
        }
        let path = &command.path;
        if let Some(Completion::AgentRun(expected)) = command.on_success.as_deref() {
            self.accept_agent_run(expected, &reply["card"], cx);
            self.run_written(&reply["run"], cx);
        } else if path == &self.endpoint("runs") || (path.starts_with("/api/canvas/runs/") && path.ends_with("/stop")) {
            self.run_written(reply, cx);
        }
        if let Some(Guard::Frame(guard)) = command.guard.as_deref() {
            self.frame_saved(guard, reply, direction == Direction::Normal);
        }
        if let Some(Guard::Choice(choice)) = command.guard.as_deref() {
            choice.apply(&mut self.nodes);
            self.relayout();
            self.sync_media(cx);
        }
        if let Some(Guard::Redirect(redirect)) = command.guard.as_deref() {
            if reply["partial"] == true {
                self.cancel_pending_history();
            }
            redirect.apply(self, reply, cx);
            self.sync_media(cx);
            self.grow_frames(cx);
            self.refresh_pending = true;
            return;
        }
        if let Some(Guard::Members(changes)) = command.guard.as_deref() {
            changes.apply(&mut self.groups, reply);
            if let Some(rest) = changes.remaining(reply) {
                self.cancel_pending_history();
                if matches!(direction, Direction::Undo | Direction::Redo) {
                    let stack = if direction == Direction::Undo { &mut self.undo } else { &mut self.redo };
                    stack.push(Command::members(path.clone(), rest));
                }
                self.cancel_close();
                self.full_pending = true;
                toast::error(cx, t_with("canvasGroups.partial", &[("count", array(reply).len().to_string())]));
            }
            self.relayout();
        } else if path == &self.endpoint("groups") || path.starts_with("/api/canvas/groups/") {
            if command.method == Method::POST && direction == Direction::Normal && !key(reply).is_empty() {
                self.manage.created = Some(key(reply).to_owned());
            }
            if !key(reply).is_empty() && reply["members"].is_array() {
                self.groups.retain(|g| g["key"] != reply["key"]);
                self.groups.push(reply.clone());
                self.groups.sort_by_key(|g| g["sort"].as_i64());
            }
            self.relayout();
        }
        if manage::templates::is_template(path) {
            self.template_changed(&command.method, path, reply, cx);
            return;
        }
        if path.starts_with("/api/canvas/projects/")
            && let Some(name) = reply["name"].as_str()
        {
            self.name = name.to_owned();
        }
        if path.ends_with("/layout") && command.body["viewport"].is_object() && command.body["upgrade"].is_null() {
            return;
        }
        if path.ends_with("/layout") {
            if let Some(mode) = command.body["mode"].as_str() {
                self.auto = mode == "auto";
            }
            for n in &mut self.nodes {
                if let Some(point) = command.body["positions"].get(key(n)) {
                    n["x"] = point[0].clone();
                    n["y"] = point[1].clone();
                } else if command.body["clearPositions"] == true {
                    n["x"] = Value::Null;
                    n["y"] = Value::Null;
                }
            }
            for patch in array(&command.body["frames"]) {
                if let Some(f) = self.frames.iter_mut().find(|f| key(f) == key(patch)) {
                    for field in ["x", "y", "w", "h"] {
                        f[field] = patch[field].clone();
                    }
                }
            }
            self.relayout();
        }
        if matches!(command.guard.as_deref(), Some(Guard::Written(_)))
            && let Some(node) = self.nodes.iter_mut().find(|node| key(node) == key(&reply["node"]))
        {
            jobs::merge(node, &reply["node"]);
            self.relayout();
        }
        if let Some(Guard::Replacement(expected)) = command.guard.as_deref() {
            self.apply_replacement(expected, &command.body["asset"], reply, cx);
        }
        if let Some(edit) = command.cut_edit()
            && let Some(n) = self.nodes.iter_mut().find(|node| node["cut"]["edit"] == edit)
        {
            n["cut"]["name"] = reply["name"].clone();
            n["cut"]["revision"] = reply["revision"].clone();
            self.sync_clips(cx);
        }
        if command.method == Method::PATCH && path.ends_with("/nodes") {
            // 批量接口可以只返回状态码。下一次撤销和连续拖动都使用本次已保存的值
            for (field, items) in [("nodes", &mut self.nodes), ("frames", &mut self.frames)] {
                for patch in array(&command.body[field]) {
                    let Some(item) = items.iter_mut().find(|v| key(v) == key(patch)) else { continue };
                    if patch["text"].is_string() && item["script"].is_object() && item["broken"].is_null() {
                        item["broken"] = json!(item["text"].as_str().unwrap_or_default());
                    }
                    if let Some(fields) = patch.as_object() {
                        for (name, value) in fields {
                            if !name.starts_with("expect") && !matches!(name.as_str(), "key" | "unplaced" | "unsized") {
                                item[name] = value.clone();
                            }
                        }
                    }
                    if patch["unplaced"] == true {
                        item["x"] = Value::Null;
                        item["y"] = Value::Null;
                    }
                    if patch["unsized"] == true {
                        item["width"] = Value::Null;
                        item["height"] = Value::Null;
                    }
                }
            }
            for updated in array(&reply["nodes"]) {
                if updated["kind"].is_string()
                    && let Some(&i) = self.node_index.get(key(updated))
                {
                    self.nodes[i] = updated.clone();
                }
            }
            for patch in array(&command.body["nodes"]) {
                self.director_saved(patch, cx);
            }
            let switch = command.regrid.as_deref().filter(|_| matches!(direction, Direction::Undo | Direction::Redo));
            let before = switch.map(|switch| {
                self.manage.grids.switch(switch);
                (self.boxes.clone(), self.frame_boxes.clone())
            });
            if self.drag.is_none() {
                self.relayout();
                if let Some(before) = before {
                    self.note_tidied(before);
                    self.tidied_quietly();
                }
            }
        }
        let added = if (command.method == Method::POST && path.ends_with("/nodes")) || command.placing_cut() {
            Some((&command.body, reply))
        } else if matches!(
            command.guard.as_deref(),
            Some(Guard::Placement { placement: Placement::Append | Placement::First | Placement::Version(_), .. })
        ) {
            Some((&command.body["nodes"][0], &reply["nodes"][0]))
        } else {
            None
        };
        if let Some((input, reply)) = added.filter(|(_, node)| !key(node).is_empty()) {
            let film = self.published(&input["asset"], cx);
            let id = key(reply).to_owned();
            self.merge_node(reply.clone());
            self.relayout();
            if let Some(node) = self.boxes.get(&id).copied() {
                let keep_library = self.panel == Some(Panel::Library) && matches!(input["kind"].as_str(), Some("asset" | "generation"));
                self.select(vec![id.clone()], cx);
                if keep_library {
                    self.panel = Some(Panel::Library);
                }
                if film || command.placing_cut() {
                    self.locate_node(node);
                    self.viewport_changed(cx);
                } else if matches!(command.on_success.as_deref(), Some(Completion::InitialDraft)) {
                    self.fit(true);
                } else {
                    self.bring_into_view();
                }
                if reply["scene"].is_object() {
                    self.open_director(id, cx);
                }
            }
        } else if let Some(Guard::Batch(group)) = command.guard.as_deref() {
            group.apply(self, reply, cx);
        } else if path.ends_with("/removals") {
            if array(&command.body["nodes"]).iter().any(|gone| self.selected.iter().any(|id| gone == id)) {
                self.selected.clear();
            }
        } else if path.ends_with("/nodes/batch") || path.ends_with("/restore") {
            let reshoot = self.reshoot_pending.first().is_some_and(|id| id == key(&command.body["nodes"][0]));
            let mut attaching = if let Some(Completion::Attach(link)) = command.on_success.as_deref() {
                self.imports.ready.push(link.clone());
                true
            } else if matches!(command.on_success.as_deref(), Some(Completion::MarkedStill | Completion::Uploaded(_)))
                || (matches!(command.on_success.as_deref(), Some(Completion::Imported)) && !self.selected.is_empty())
                || matches!(command.guard.as_deref(), Some(Guard::Derive(source)) if !reshoot && !source.watched(self))
            {
                true
            } else {
                self.selected = array(&reply["nodes"]).iter().map(|n| key(n).to_owned()).collect();
                false
            };
            if path.ends_with("/nodes/batch") {
                self.frames.extend_from_slice(array(&command.body["frames"]));
                for node in array(&reply["nodes"]) {
                    self.merge_node(node.clone());
                }
                if matches!(command.on_success.as_deref(), Some(Completion::MarkedStill)) {
                    attaching = self.finish_marked_still(array(&reply["nodes"]), cx);
                }
                self.finish_fork(cx);
                self.relayout();
                if let Some(Completion::Story(created)) = command.on_success.as_deref() {
                    self.story_created(created, cx);
                } else if let Some(Completion::Board(old)) = command.on_success.as_deref() {
                    self.drop_blank(old.clone(), cx);
                } else if !attaching {
                    self.bring_into_view();
                }
                if reshoot {
                    self.reshoot_pending.clear();
                    self.close_photo(true, cx);
                    if matches!(command.guard.as_deref(), Some(Guard::Derive(source)) if source.current(self)) {
                        self.request_run(cx);
                    } else {
                        toast::error(cx, t("canvas.run.reason.changed"));
                    }
                }
            }
        }
        if self.owner()
            && (path.ends_with("/launch")
                || path.starts_with("/api/generations")
                || path.ends_with("/runs")
                || matches!(command.on_success.as_deref(), Some(Completion::AgentRun(_))))
            && let Some(local) = &self.store.read(cx).local
        {
            if let Some(generation) = reply["generation"]["key"].as_str() {
                local.saver.canvas_result(&self.name, generation);
            }
            let run = if reply["run"].is_object() { &reply["run"] } else { reply };
            for member in array(&run["members"]) {
                if let Some(generation) = member["generation"].as_str() {
                    local.saver.canvas_result(&self.name, generation);
                }
            }
            local.saver.now();
            self.store.update(cx, |s, cx| s.load_profile(cx));
        }
        self.refresh_pending = true;
        self.grow_frames(cx);
    }

    /// 只撤回当前操作写过的字段。文本与草稿保留服务端的并发检查
    fn inverse(&self, cmd: &Command, code: u16, reply: &Value) -> Option<Command> {
        if matches!(cmd.guard.as_deref(), Some(Guard::Cover { .. })) {
            return None;
        }
        let path = &cmd.path;
        let body = &cmd.body;
        let remove = |nodes: &[Value], batch: Option<batch::History>| {
            if nodes.is_empty() || nodes.iter().any(|node| key(node).is_empty() || !node["kind"].is_string()) {
                return None;
            }
            let ids: Vec<_> = nodes.iter().map(key).collect();
            let expected = self.removal_state(nodes.iter(), array(&reply["changed"]), false);
            let mut command = Command::new(Method::POST, self.endpoint("removals"), json!({"nodes":ids,"subtree":false,"expect":expected}));
            if let Some(batch) = batch {
                command = command.guarded(Guard::Batch(batch));
            } else if self.realtime() {
                command = command.guarded(Guard::Removal(edit::Members::capture(nodes.iter(), array(&reply["groups"]))));
            }
            Some(command)
        };
        if let Some(Guard::Frame(guard)) = cmd.guard.as_deref() {
            return Some(Command::frame(self.endpoint("frames"), guard.reversed(reply)));
        }
        if let Some(Guard::Choice(choice)) = cmd.guard.as_deref() {
            return choice.reverse().map(Command::choice);
        }
        if let Some(Guard::Written(written)) = cmd.guard.as_deref() {
            return Some(written.reversed().command());
        }
        if let Some(Guard::Redirect(redirect)) = cmd.guard.as_deref() {
            if reply["onlyAdded"] == true {
                return remove(std::slice::from_ref(&reply["target"]), None);
            }
            return Some(Command::redirect(path.clone(), redirect.reverse(self, reply)));
        }
        if let Some(Guard::Members(changes)) = cmd.guard.as_deref() {
            return Some(Command::members(path.clone(), changes.inverse(reply)));
        }
        if cmd.method == Method::POST && path == &self.endpoint("groups") && !key(reply).is_empty() && !array(&reply["members"]).is_empty()
        {
            return Some(Command::members(path.clone(), manage::groups::Changes::dissolve(reply)));
        }
        if path.starts_with("/api/canvas/groups/") {
            let id = path.split('/').nth(4)?;
            let group = self.groups.iter().find(|g| key(g) == id)?;
            return match cmd.method {
                Method::PATCH if body["name"].is_string() => {
                    Some(Command::new(Method::PATCH, path.clone(), json!({"name":group["name"],"expectName":body["name"]})))
                }
                _ => None,
            };
        }
        if let Some(Guard::Batch(group)) = cmd.guard.as_deref() {
            if path.ends_with("/removals") {
                let token = reply["removal"].as_str()?;
                let inverse = Command::new(Method::POST, format!("{path}/{token}/restore"), Value::Null);
                return Some(inverse.guarded(Guard::Batch(group.reversed())));
            }
            return remove(array(&reply["nodes"]), Some(group.reversed()));
        }
        if path.ends_with("/removals") {
            let token = reply["removal"].as_str()?;
            return Some(Command::new(Method::POST, format!("{path}/{token}/restore"), Value::Null));
        }
        if self.realtime() && path.ends_with("/nodes/batch") && !array(&body["frames"]).is_empty() {
            let group = batch::History::capture(array(&body["frames"]), array(&reply["nodes"]))?;
            return remove(array(&reply["nodes"]), Some(group));
        }
        if path.ends_with("/restore") || path.ends_with("/nodes/batch") {
            return remove(array(&reply["nodes"]), None);
        }
        if cmd.cut_edit().is_some() {
            return Some(cmd.reverse_cut());
        }
        if (path.ends_with("/nodes") || cmd.placing_cut()) && cmd.method == Method::POST && code == 201 {
            return remove(std::slice::from_ref(reply), None);
        }
        if path.ends_with("/layout") {
            let mut back = json!({"layoutVersion":LAYOUT_VERSION, "mode":body["expectMode"], "expectMode":body["mode"]});
            match body["mode"].as_str()? {
                "free" => {
                    back["clearPositions"] = json!(true);
                    back["expectPositions"] = body["positions"].clone();
                }
                "auto" => {
                    back["positions"] = body["expectPositions"].clone();
                    back["expectPositions"] = json!({});
                    if self.realtime() && !self.frames.is_empty() {
                        back["frames"] = Value::Array(
                            self.frames.iter().map(|f| manage::frames::geometry(f, Some(manage::frames::bounds(f)))).collect(),
                        );
                    }
                }
                _ => return None,
            }
            return Some(Command::new(Method::PUT, path.clone(), back));
        }
        if cmd.method != Method::PATCH || (!path.ends_with("/nodes") && !path.starts_with("/api/canvas/nodes/")) {
            return None;
        }
        let mut back = json!({"layoutVersion":LAYOUT_VERSION});
        let batch = path.ends_with("/nodes");
        let drafts: HashMap<_, _> = array(&reply["nodes"]).iter().filter_map(|n| Some((key(n), n.get("draft")?))).collect();
        let mut changes = vec![];
        for change in if batch { array(&body["nodes"]) } else { std::slice::from_ref(body) } {
            let id = if batch { key(change) } else { path.rsplit('/').next()? };
            let node = self.node(id)?;
            let mut patch = json!({"key":id});
            for field in ["scene", "script", "name", "order", "text", "frame", "bypass", "draft", "inputs", "category"] {
                if change.get(field).is_none() {
                    continue;
                }
                patch[field] = if node[field].is_null() {
                    match field {
                        "bypass" => json!(false),
                        "inputs" => json!([]),
                        "text" | "name" | "frame" | "category" => json!(""),
                        _ => return None,
                    }
                } else {
                    node[field].clone()
                };
            }
            for (field, expected) in [
                ("text", "expectText"),
                ("name", "expectName"),
                ("frame", "expectFrame"),
                ("script", "expectScript"),
                ("category", "expectCategory"),
            ] {
                if let Some(value) = change.get(field) {
                    patch[expected] = value.clone();
                }
            }
            if let Some(scene) = change.get("scene") {
                patch["expectScene"] = scene.clone();
            }
            if change["expectSize"].is_object() {
                patch["expectSize"] = json!({"width":change["width"],"height":change["height"]});
                if change["expectSize"]["width"].is_number() {
                    patch["width"] = change["expectSize"]["width"].clone();
                    patch["height"] = change["expectSize"]["height"].clone();
                } else {
                    patch["unsized"] = json!(true);
                }
            }
            // 仅移动时核对归属，仅改变归属时也核对当时的位置
            if let Some(frame) = change.get("expectFrame").filter(|_| change.get("frame").is_none()) {
                patch["expectFrame"] = frame.clone();
            }
            if let Some(position) = change.get("expectPosition").filter(|_| !layout::positioned(change) && change["unplaced"] != true) {
                patch["expectPosition"] = position.clone();
            }
            if layout::positioned(change) || change["unplaced"] == true {
                patch["expectPosition"] = json!({"x":change["x"],"y":change["y"]});
                if layout::positioned(node) {
                    patch["x"] = node["x"].clone();
                    patch["y"] = node["y"].clone();
                } else if self.realtime() {
                    patch["unplaced"] = json!(true);
                } else {
                    return None;
                }
            }
            if change["bypass"].is_boolean() && change["expect"].is_object() {
                patch["expect"] = change["expect"].clone();
            }
            if change["bypass"].is_boolean() && change["expectBypass"].is_boolean() {
                patch["expectBypass"] = change["bypass"].clone();
            }
            if change.get("draft").is_some() || change.get("inputs").is_some() {
                let mut expect = json!({"inputs":change.get("inputs").unwrap_or(&node["inputs"])});
                if node["draft"].is_object() {
                    expect["draft"] = drafts.get(id).copied().or_else(|| change.get("draft")).unwrap_or(&node["draft"]).clone();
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
            let mut patch = json!({"key":key(change),"expect":change["expect"]});
            for field in change.as_object()?.keys().filter(|field| !matches!(field.as_str(), "key" | "expect")) {
                patch[field] = current[field].clone();
                patch["expect"][field] = change[field].clone();
            }
            frames.push(patch);
        }
        if changes.is_empty() && frames.is_empty() {
            return None;
        }
        back["frames"] = Value::Array(frames);
        back["nodes"] = Value::Array(changes);
        let mut inverse = Command::new(Method::PATCH, self.endpoint("nodes"), back);
        if cmd.move_attempt.is_some() && array(&inverse.body["nodes"]).iter().all(layout::positioned) {
            inverse.move_attempt = Some(0);
        }
        if let Some(Guard::Tidy(guard)) = cmd.guard.as_deref() {
            inverse = inverse.guarded(Guard::Tidy(guard.clone()));
        } else if let Some(Guard::FrameDrag(guard)) = cmd.guard.as_deref() {
            inverse = inverse.guarded(Guard::FrameDrag(guard.reversed()));
        } else if let Some(Guard::Bypass(guard)) = cmd.guard.as_deref() {
            inverse = inverse.guarded(Guard::Bypass(guard.reversed()));
        }
        inverse.regrid = cmd.regrid.as_ref().map(|switch| Box::new(switch.reversed()));
        Some(inverse)
    }
}
