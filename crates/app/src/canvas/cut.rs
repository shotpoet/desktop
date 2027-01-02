//! 画布与剪辑台共享资源库和登录会话，方案、播放头和历史记录归当前画布所有

use super::*;

mod node;
mod panel;
use crate::editors::{Settings, Tool};
use crate::stages::editing::{CutView, EditingStage};
use crate::store::{CanvasFilm, PreviewEvent};
use crate::workspace::layout::{CUT_MAX_HEIGHT, CUT_MIN_HEIGHT, Layout};
use shotpoet_core::agent::{Output, Upload};
use shotpoet_editor::{Item, Material, MaterialKind};

pub(super) fn label(count: usize, cx: &App) -> String {
    match cx.global::<Settings>().tool {
        Tool::ShotPoet if count > 1 => t_with("canvas.menu.toCutCount", &[("count", count.to_string())]),
        Tool::ShotPoet => t("canvas.menu.toCut"),
        tool if count > 1 => tool.text("editors.sendSelected", &[("count", count.to_string())]),
        tool => tool.action(),
    }
}

/// 节点工具的名称。送入剪辑跟随所选的剪辑工具
pub(super) fn tool_label(label: &str, cx: &App) -> String {
    if label == "canvas.menu.toCut" { self::label(1, cx) } else { t(label) }
}

#[derive(Default)]
pub(super) struct Cut {
    stage: Option<Entity<EditingStage>>,
    store: Option<Entity<AppStore>>,
    queue: Vec<Material>,
    versions: HashMap<String, i64>,
    pending_refresh: bool,
    preview_playing: bool,
    requested: Option<String>,
    view: CutView,
    /// 浮层正在淡出
    leaving: bool,
    /// 浮层已经完全显示
    settled: bool,
    height: Option<f32>,
    resize: Option<(f32, f32)>,
    pub(super) closing: bool,
    published: Option<CanvasFilm>,
    /// 选中的剪辑节点
    bound: panel::Bound,
    /// 正在为选中的剪辑节点挑选参考
    pub(super) adding: bool,
    /// 队列里的片段要接入的方案，为空时接入当前方案
    target: Option<String>,
    /// 片段保存后在画布上显示的剪辑节点
    placing: bool,
    sync: Option<Task<()>>,
}

impl Cut {
    pub(super) fn open(&self) -> bool {
        self.view != CutView::Closed
    }

    /// 剪辑台铺满窗口，四周只露出边距
    pub(super) fn covers(&self) -> bool {
        self.full() && self.settled
    }

    pub(super) fn full(&self) -> bool {
        self.view == CutView::Full
    }

    pub(super) fn leave_warning(&self, cx: &App) -> Option<String> {
        self.stage.as_ref()?.read(cx).leave_warning()
    }

    fn interacting(&self, cx: &App) -> bool {
        (self.open() || self.bound.playing())
            && self.stage.as_ref().is_some_and(|stage| {
                let stage = stage.read(cx);
                stage.renaming.is_some()
                    || stage.gesture.is_some()
                    || stage.dialog.is_some()
                    || stage.preview.read(cx).dragging()
                    || stage.store.read(cx).editing.playing
            })
    }
}

/// 浮层：遮罩盖住画布，剪辑台与窗口边缘相距 12。`shown` 为淡入进度，`active` 为假时不接收指针
fn cut_overlay(stage: Entity<EditingStage>, shown: f32, active: bool) -> AnyElement {
    let shade = |alpha: f32| -> Hsla { Rgba { a: alpha, ..rgb(0x000000) }.into() };
    let shadow = |alpha: f32, y: f32, blur: f32| BoxShadow {
        color: shade(alpha),
        offset: point(px(0.), px(y)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };

    div()
        .id("canvas-cut")
        .absolute()
        .inset_0()
        .opacity(shown)
        .bg(shade(0.48))
        .when(active, |overlay| overlay.occlude())
        .child(
            div()
                .absolute()
                .left(px(12.))
                .right(px(12.))
                .top(px(12. + 16. * (1. - shown)))
                .bottom(px(12. - 16. * (1. - shown)))
                .rounded(px(20.))
                .bg(crate::theme::Palette::STUDIO.background)
                .shadow(vec![shadow(0.3, 0., 1.), shadow(0.05, 1., 2.), shadow(0.05, 4., 8.)])
                .child(stage),
        )
        .into_any_element()
}

fn same_account(main: &AppStore, cut: &AppStore) -> bool {
    std::sync::Arc::ptr_eq(&main.client, &cut.client)
        && !main.client.workspace_gone()
        && main.account.email == cut.account.email
        && main.account.workspace.as_ref().map(|w| &w.key) == cut.account.workspace.as_ref().map(|w| &w.key)
}

fn clip(node: &Value, posters: &super::posters::Posters) -> Option<Material> {
    let out = output(node);
    let id = out["id"].as_str().filter(|id| !id.is_empty())?;
    if out["status"] != "succeeded" || !out["deletedAt"].is_null() || out["pending"] == true {
        return None;
    }
    let kind = match out["kind"].as_str().filter(|s| !s.is_empty()).unwrap_or_else(|| media(node)) {
        "video" => MaterialKind::Video,
        "image" => MaterialKind::Image,
        "audio" => MaterialKind::Audio,
        _ => return None,
    };
    let file = out["file"].as_str().filter(|s| !s.is_empty());
    let alternate = match kind {
        MaterialKind::Image => out["image"].as_str(),
        MaterialKind::Video => out["video"].as_str(),
        MaterialKind::Audio | MaterialKind::Text => None,
    };
    if file.is_none() && (node["kind"] == "asset" || alternate.is_none_or(str::is_empty)) {
        return None;
    }
    let index = layout::output_index(node);
    let generation = &node["generation"];
    let version = array(&node["versions"]).iter().position(|v| v == &generation["key"] || v == &generation["id"]).unwrap_or(0) + 1;
    let image = kind == MaterialKind::Image;
    let item = Item {
        upload: Some(id.to_owned()),
        board_node: Some(key(node).to_owned()),
        output_index: Some(index),
        version: Some(version),
        duration: image.then_some(3.),
        source_in: (!image).then_some(0.),
        ..Default::default()
    };
    let seconds = if image {
        0.
    } else {
        layout::output_seconds(out)
            .or_else(|| posters.get(node).map(|v| v.seconds).filter(|s| *s > 0.))
            .or_else(|| layout::output_seconds(generation))
            .unwrap_or_default()
    };
    Some(Material { kind, item, seconds })
}

pub(crate) fn outputs_of(record: &Value, outputs: &[Value]) -> impl Iterator<Item = Upload> {
    outputs.iter().filter_map(move |o| {
        let mut out: Output = serde_json::from_value(o.clone()).ok()?;
        if out.id.is_empty() || out.status != "succeeded" || out.deleted_at.is_some() || o["pending"] == true {
            return None;
        }
        if out.kind.is_empty() {
            out.kind = record["kind"].as_str()?.to_owned();
        }
        // 生成记录的产物在 `outputs`，上传记录另带 `aiGenerated`
        out.ai_generated = record["outputs"].is_array() || record["aiGenerated"] == true;
        out.duration = layout::output_seconds(o).or_else(|| layout::output_seconds(record)).unwrap_or_default();
        let file = out.file.take().filter(|s| !s.is_empty());
        out.file = match out.kind.as_str() {
            "video" => out.video.clone().filter(|s| !s.is_empty()).or(file),
            "image" => file.or_else(|| out.image.clone()),
            _ => file,
        };
        if out.file.as_deref().is_none_or(str::is_empty) {
            return None;
        }
        let title = if out.title.is_empty() { record["title"].as_str().unwrap_or_default().to_owned() } else { out.title.clone() };
        Some(Upload { title, output: out })
    })
}

fn merge_sources(store: &mut AppStore, items: impl Iterator<Item = Upload>, current: bool, cx: &mut Context<AppStore>) {
    let Some(board) = store.board.as_mut() else { return };
    let mut indices: HashMap<_, _> = board.uploads.iter().enumerate().map(|(i, u)| (u.output.id.clone(), i)).collect();
    for mut item in items {
        if let Some(&i) = indices.get(&item.output.id) {
            let saved = &mut board.uploads[i];
            if current {
                if item.output.label.is_empty() {
                    item.output.label.clone_from(&saved.output.label);
                }
                if item.output.title.is_empty() {
                    item.output.title.clone_from(&saved.output.title);
                }
                if item.output.duration <= 0. {
                    item.output.duration = saved.output.duration;
                }
                *saved = item;
            } else {
                if saved.output.label.is_empty() {
                    saved.output.label = item.output.label;
                }
                if saved.output.title.is_empty() {
                    saved.output.title = item.output.title;
                }
                if saved.output.duration <= 0. {
                    saved.output.duration = item.output.duration;
                }
            }
        } else {
            indices.insert(item.output.id.clone(), board.uploads.len());
            board.uploads.push(item);
        }
    }
    store.check_local_files(cx);
    store.rebuild_sources();
    store.resume_cut_saves(cx);
    store.prefetch_clip_images(cx);
    cx.notify();
}

impl AppStore {
    pub(crate) fn clip_title(&self, item: &Item) -> Option<&str> {
        item.board_node
            .as_ref()
            .and_then(|key| self.canvas_clip_titles.get(key))
            .map(String::as_str)
            .or_else(|| self.board.as_ref()?.upload_title(item))
    }

    /// 片段素材的名称：段落为编号与名称，其余为素材名
    pub(crate) fn clip_name(&self, item: &Item) -> String {
        if let Some(shot) = item.shot.as_deref().and_then(|key| self.board.as_ref()?.shots.iter().find(|shot| shot.key == key)) {
            return format!("{:02} {}", shot.number, shot.name.trim()).trim_end().to_owned();
        }

        self.clip_title(item).map_or_else(|| t("agent.editing.library"), str::to_owned)
    }

    pub(crate) fn merge_cut_records(&mut self, records: &Value, cx: &mut Context<Self>) {
        merge_sources(self, array(records).iter().flat_map(|g| outputs_of(g, array(&g["outputs"]))), false, cx);
    }
}

impl Canvas {
    pub(super) fn clips(&self) -> Vec<Material> {
        self.clips_for(None)
    }

    pub(super) fn clips_for(&self, frame: Option<&str>) -> Vec<Material> {
        let targets: Vec<_> = if let Some(id) = frame {
            let membership = self.pending_membership();
            self.nodes.iter().filter(|node| manage::member_frame(node, &membership) == Some(id)).collect()
        } else {
            self.selected.iter().filter_map(|id| self.node(id)).collect()
        };
        // 选区和整框都按全部节点展开后的位置排序，位置相同时保留选取顺序
        let expanded =
            (self.auto && targets.len() > 1 && self.nodes.len() != self.boxes.len()).then(|| layout::unfolded(&self.nodes, &self.frames).0);
        let mut sizes = layout::NodeSizes::new(&self.nodes);
        let mut unplaced = None;
        let mut entries: Vec<_> = targets
            .into_iter()
            .filter_map(|node| {
                let material = clip(node, &self.video_posters)?;
                let bounds = if self.auto {
                    expanded.as_ref().unwrap_or(&self.boxes).get(key(node)).copied()
                } else if layout::positioned(node)
                    || self.pending_move(key(node)).is_some_and(|patch| layout::positioned(manage::frames::point_of(patch)))
                {
                    self.placed_rect(node, &mut sizes)
                } else {
                    unplaced.get_or_insert_with(|| layout::unfolded(&self.nodes, &[]).0).get(key(node)).copied()
                }
                .unwrap_or_else(|| sizes.rect(node));
                Some((node, bounds, material))
            })
            .collect();
        let used: HashSet<_> =
            entries.iter().flat_map(|(node, _, _)| array(&node["inputs"]).iter().filter_map(|i| i["node"].as_str())).collect();
        entries.retain(|(n, _, _)| !used.contains(key(n)));
        layout::reading(&mut entries, |entry| entry.1);
        entries.into_iter().map(|(_, _, clip)| clip).collect()
    }

    pub(super) fn sync_cut_library(&self, cx: &mut Context<Self>) {
        let Some(store) = &self.cut.store else { return };
        let main = self.store.read(cx);
        let cut = store.read(cx);
        if !self.owner() || !same_account(main, cut) {
            return;
        }
        let library_changed =
            main.library_revision != cut.library_revision || main.root != cut.root || main.local.is_some() != cut.local.is_some();
        let balance = |s: &AppStore| (s.generation_balance(), s.account.workspace.as_ref().map(|w| (w.cap, w.used)));
        let funds_changed = balance(main) != balance(cut);
        if library_changed || funds_changed {
            let (root, local, revision) = (main.root.clone(), main.local.clone(), main.library_revision);
            let account = main.account.clone();
            store.update(cx, |s, cx| {
                s.account = account;
                if funds_changed {
                    s.editing.quote = None;
                    s.load_quote(cx);
                }
                if library_changed {
                    s.root = root;
                    s.local = local;
                    s.refresh_library(cx);
                    s.library_revision = revision;
                }
                cx.notify();
            });
        }
    }

    pub(super) fn cut_playing(&self, cx: &App) -> bool {
        self.cut.store.as_ref().is_some_and(|store| store.read(cx).editing.playing)
    }

    pub(super) fn pause_cut(&self, cx: &mut Context<Self>) {
        if let Some(store) = &self.cut.store {
            store.update(cx, |store, cx| {
                store.editing.playing = false;
                store.pause_preview(cx);
                store.flush_all(cx);
            });
        }
    }

    /// 合并拖动、重命名、播放期间的更新。已知方案变化时，变化之前发起的读取不能作为最终结果
    pub(super) fn refresh_cuts(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &self.cut.store else { return };
        if self.denied || self.closing || !self.owner() || !same_account(self.store.read(cx), store.read(cx)) {
            return;
        }
        if self.cut.interacting(cx) {
            self.cut.pending_refresh = true;
            return;
        }
        if std::mem::take(&mut self.cut.pending_refresh) {
            store.update(cx, AppStore::edit_reload_board);
        } else {
            store.update(cx, AppStore::refresh_canvas_cuts);
        }
    }

    pub(super) fn sync_clips(&mut self, cx: &mut Context<Self>) {
        if !self.owner() {
            if let Some(store) = &self.cut.store {
                store.read(cx).export.revoke_media();
            }
            self.cut = Cut::default();
            return;
        }
        if self.cut.sync_versions(&self.nodes, cx) {
            self.cut.pending_refresh = true;
            self.refresh_cuts(cx);
        }
        let Some(store) = &self.cut.store else { return };
        let mut assets = Vec::new();
        let mut missing = HashSet::new();
        let mut clips = Vec::new();
        let mut titles = HashMap::new();
        let mut sounds = HashMap::new();
        for n in &self.nodes {
            if let Some(material) = clip(n, &self.video_posters) {
                if material.kind == MaterialKind::Audio
                    && let Some(use_for) =
                        n["generation"]["audio"]["operation"].as_str().or_else(|| n["draft"]["audio"]["operation"].as_str())
                {
                    sounds.insert(key(n).to_owned(), use_for.to_owned());
                }
                if let Some(title) = edit::custom_title(n).or_else(|| edit::display_name(output(n))).or(material.item.upload.as_deref()) {
                    titles.insert(key(n).to_owned(), title.to_owned());
                }
                clips.push(material);
            }
            let record = if n["kind"] == "asset" { &n["upload"] } else { &n["generation"] };
            let outputs = if n["kind"] == "asset" { std::slice::from_ref(output(n)) } else { array(&record["outputs"]) };
            missing.extend(
                outputs.iter().filter(|out| !out["deletedAt"].is_null() || out["pending"] == true).filter_map(|out| out["id"].as_str()),
            );
            for mut upload in outputs_of(record, outputs) {
                if upload.output.kind == "video"
                    && output(n)["id"] == upload.output.id
                    && layout::output_seconds(output(n)).is_none()
                    && let Some(poster) = self.video_posters.get(n)
                    && poster.seconds > 0.
                {
                    upload.output.duration = poster.seconds;
                }
                assets.push(upload);
            }
        }
        store.update(cx, |store, cx| {
            store.canvas_clips = clips;
            store.canvas_clip_titles = titles;
            store.canvas_clip_sounds = sounds;
            if let Some(board) = store.board.as_mut() {
                board.project.name = self.name.clone();
                board.uploads.retain(|u| !missing.contains(u.output.id.as_str()));
            }
            merge_sources(store, assets.into_iter(), true, cx);
        });
    }

    fn init_cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut session = self.store.read(cx).for_canvas(self.board.clone(), self.name.clone());
        if !self.realtime() {
            session.use_local_cuts();
        }
        let store = cx.new(|_| session);
        let stage = cx.new(|cx| EditingStage::new(store.clone(), window, cx));
        cx.observe(&stage, |this, stage, cx| {
            if this.cut.pending_refresh && !this.cut.preview_playing && this.cut.stage.as_ref() == Some(&stage) {
                this.refresh_cuts(cx);
            }
        })
        .detach();
        // 播放头按帧上报，画布仅在播放状态切换时重新检查节点的悬停预览
        cx.subscribe(&store, |this, store, event: &PreviewEvent, cx| {
            if !matches!(event, PreviewEvent::Changed) || this.cut.store.as_ref() != Some(&store) {
                return;
            }
            let playing = store.read(cx).export.preview.playing;
            if this.cut.preview_playing != playing {
                this.cut.preview_playing = playing;
                if !playing && this.cut.pending_refresh {
                    this.refresh_cuts(cx);
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe_in(&stage, window, |this, _, event: &CutView, window, cx| {
            this.set_cut_view(*event, cx);
            if !this.cut.open() {
                this.focus.focus(window, cx);
            }
        })
        .detach();
        cx.subscribe(&store, |this, _, _: &SessionExpired, cx| this.store.update(cx, |_, cx| cx.emit(SessionExpired))).detach();
        cx.subscribe(&store, |this, sender, _: &crate::store::CutCharged, cx| {
            if this.owner() && this.cut.store.as_ref() == Some(&sender) && same_account(this.store.read(cx), sender.read(cx)) {
                this.store.update(cx, AppStore::load_profile);
            }
        })
        .detach();
        cx.subscribe_in(&store, window, |this, sender, event: &crate::store::ShowCut, window, cx| {
            if this.owner() && this.cut.store.as_ref() == Some(sender) && same_account(this.store.read(cx), sender.read(cx)) {
                this.show_cut_node(&event.0, window, cx);
            }
        })
        .detach();
        cx.subscribe_in(&store, window, |this, sender, film: &CanvasFilm, window, cx| {
            if !this.owner()
                || this.denied
                || this.cut.store.as_ref() != Some(sender)
                || !same_account(this.store.read(cx), sender.read(cx))
            {
                return;
            }
            this.dock_for_node(window, cx);
            this.cut.published = Some(film.clone());
            this.anchor = None;
            let mut body = json!({"kind":"asset","asset":film.upload});
            if let Some(source) = film.edit.as_deref().and_then(|edit| this.cut_node(edit)) {
                body["inputs"] = json!([{"node":source,"role":"ref","index":0}]);
            }
            this.place(body, cx);
        })
        .detach();
        cx.subscribe_in(&store, window, |this, sender, event: &crate::store::RoughCut, window, cx| {
            if this.cut.store.as_ref() == Some(sender) && !this.cut.open() {
                this.show_cut_node(&event.0, window, cx);
            }
        })
        .detach();
        cx.observe_in(&store, window, |this, store, window, cx| {
            if this.cut.store.as_ref() != Some(&store) {
                return;
            }
            this.drain_clips(cx);
            this.show_placed_cut(window, cx);
            if this.closing
                && this.cut.closing
                && (store.read(cx).editing.save_retrying() || (!this.cut.queue.is_empty() && store.read(cx).editing.cuts_failed))
            {
                this.cancel_close();
                this.set_cut_view(CutView::Dock, cx);
            } else if this.closing && this.cut.closing && this.cut.queue.is_empty() && !store.read(cx).has_pending_edits() {
                this.cut.closing = false;
                this.close(cx);
            }
            cx.notify();
        })
        .detach();
        cx.on_release(|_, cx| crate::theme::set_studio(false, cx)).detach();
        self.cut.stage = Some(stage);
        self.cut.store = Some(store.clone());
        self.sync_clips(cx);
        store.update(cx, |s, cx| {
            s.edit_reload_board(cx);
            s.load_quote(cx);
        });
    }

    pub(super) fn published(&mut self, id: &Value, cx: &mut Context<Self>) -> bool {
        if self.cut.published.as_ref().is_some_and(|film| id == &film.upload)
            && let Some(film) = self.cut.published.take()
        {
            toast::show(cx, t_with("canvas.cut.exported", &[("name", film.name)]), true);
            return true;
        }
        false
    }

    pub(super) fn toggle_cut(&mut self, insert: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cut(insert.then(|| self.clips()), window, cx);
    }

    pub(super) fn open_cut(&mut self, insert: Option<Vec<Material>>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() || self.denied || self.closing || insert.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        self.panel = None;
        self.anchor = None;
        self.focus.focus(window, cx);
        if self.cut.open() && insert.is_none() {
            self.set_cut_view(CutView::Closed, cx);
            return;
        }
        if self.cut.stage.is_none() {
            self.init_cut(window, cx);
        } else if !self.cut.open() {
            self.refresh_cuts(cx);
        }
        if cx.global::<Settings>().tool != Tool::ShotPoet
            && let Some(clips) = insert
        {
            if let Some(stage) = &self.cut.stage {
                stage.update(cx, |stage, cx| stage.request_editor(Some(clips), cx));
            }
            cx.notify();
            return;
        }
        if let Some(clips) = insert {
            self.cut.queue.extend(clips);
            self.cut.placing = !self.cut.open();
            self.drain_clips(cx);
        } else if !self.cut.open() {
            self.set_cut_view(CutView::Full, cx);
            if let Some(stage) = &self.cut.stage {
                let focus = stage.read(cx).focus.clone();
                focus.focus(window, cx);
            }
        }
        cx.notify();
    }

    fn drain_clips(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &self.cut.store else { return };
        if self.cut.queue.is_empty() || !store.read(cx).editing.cuts_ready || !self.owner() {
            return;
        }
        if let Some(target) = &self.cut.target {
            let saved = store.read(cx);
            if saved.current_edit_ref().is_none_or(|edit| &edit.key != target) {
                // 读取方案后仍然找不到时，方案已被删除
                if !saved.board.as_ref().is_some_and(|board| board.edits.iter().any(|edit| &edit.key == target)) && !saved.opening_cut() {
                    self.cut.queue.clear();
                    self.cut.target = None;
                }
                return;
            }
        }
        self.cut.target = None;
        let queue = std::mem::take(&mut self.cut.queue);
        store.update(cx, |s, cx| s.append_canvas_clips(queue, cx));
    }

    /// 剪辑台收起时送入片段，保存后在画布上显示剪辑节点：已有节点时只提示，没有时新建并定位
    fn show_placed_cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cut.placing || !self.cut.queue.is_empty() {
            return;
        }
        let Some(store) = self.cut.store.as_ref().map(|store| store.read(cx)) else { return };
        let Some(edit) = store.current_edit_ref().filter(|edit| !edit.key.is_empty() && !store.has_pending_edits()) else { return };
        let (id, name) = (edit.key.clone(), edit.name.clone());
        self.cut.placing = false;
        let placed = self.cut_node(&id).map(str::to_owned);
        if placed.is_some_and(|node| self.shown_size(&node).is_some()) {
            toast::show(cx, t_with("canvas.cut.added", &[("name", name)]), true);
        } else {
            self.show_cut_node(&id, window, cx);
        }
    }

    fn set_cut_view(&mut self, view: CutView, cx: &mut Context<Self>) {
        if self.cut.view == view {
            return;
        }
        self.stop_cut_node(cx);
        // 浮层淡出期间剪辑台保持原来的布局，淡出后再收起
        self.cut.leaving = self.cut.full() && view == CutView::Closed;
        self.cut.view = view;
        if !self.cut.leaving {
            self.show_cut_stage(view, cx);
        }
        if view == CutView::Closed {
            self.cut.resize = None;
            self.cut.height = None;
            self.cut.sync = None;
            self.pause_cut(cx);
        } else if self.cut.sync.is_none() && self.realtime() && self.store.read(cx).account.workspace.is_some() {
            // 未放置节点的方案也需要同步新建、改名和删除
            self.cut.sync = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(15)).await;
                    if this.update(cx, |this, cx| this.refresh_cuts(cx)).is_err() {
                        break;
                    }
                }
            }));
        }
        cx.notify();
    }

    /// 剪辑台换成 `view` 的布局与色板
    fn show_cut_stage(&self, view: CutView, cx: &mut Context<Self>) {
        crate::theme::set_studio(view == CutView::Full, cx);
        if let Some(stage) = &self.cut.stage {
            stage.update(cx, |stage, cx| {
                stage.cut_view = view;
                stage.preview.update(cx, |_, cx| cx.notify());
                cx.notify();
            });
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn cut_unsaved(&self, cx: &App) -> bool {
        self.cut.store.as_ref().is_some_and(|store| {
            let s = store.read(cx);
            !self.cut.queue.is_empty()
                || s.export.job.as_ref().is_some_and(|job| job.busy())
                || s.editing.roughing
                || s.editing.submitting_erasures > 0
                || s.editing.uploading > 0
                || s.has_pending_edits()
        })
    }

    pub(super) fn wait_for_cut(&mut self, destination: &close::Destination, cx: &mut Context<Self>) -> bool {
        let Some(store) = &self.cut.store else { return false };
        let s = store.read(cx);
        if s.export.job.as_ref().is_some_and(|job| job.busy())
            || s.editing.roughing
            || s.editing.submitting_erasures > 0
            || s.editing.uploading > 0
        {
            self.set_cut_view(CutView::Full, cx);
            return true;
        }
        if !self.cut.queue.is_empty() {
            if s.editing.cuts_failed {
                self.set_cut_view(CutView::Dock, cx);
                let destination = destination.clone();
                self.confirm_close(
                    t("canvasCuts.cancelQueue"),
                    t("canvasCuts.queue"),
                    t("canvasCuts.cancelAdd"),
                    move |this, cx| {
                        this.cut.queue.clear();
                        this.request_close(destination.clone(), None, cx);
                    },
                    cx,
                );
            } else {
                self.cut.closing = true;
                self.after_save(destination.clone());
            }
            return true;
        }
        if s.has_pending_edits() {
            if s.editing.save_retrying() {
                self.set_cut_view(CutView::Dock, cx);
                return true;
            }
            self.cut.closing = true;
            store.update(cx, AppStore::flush_all);
            self.after_save(destination.clone());
            return true;
        }
        false
    }

    fn dock_for_node(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.set_cut_view(CutView::Dock, cx);
        self.sync_dock_area(window, cx);
    }

    /// 停靠后用本轮停靠高度定位方案和成片
    pub(super) fn sync_dock_area(&mut self, window: &Window, cx: &App) {
        if self.cut.view == CutView::Dock {
            let available = f32::from(window.viewport_size().height);
            self.size.1 = (available - chrome::TITLE_BAR - frame::INSET - self.dock_height(available, cx)).max(1.);
        }
    }

    fn dock_height(&self, available: f32, cx: &App) -> f32 {
        let limit = (available - chrome::TITLE_BAR - 160.).clamp(CUT_MIN_HEIGHT, CUT_MAX_HEIGHT);
        self.cut.height.unwrap_or_else(|| Layout::get(cx).cut_height).clamp(CUT_MIN_HEIGHT, limit)
    }

    /// 浮层打开的进度：0 为关闭，1 为打开
    fn cut_shown(&self, window: &mut Window) -> f32 {
        ui::motion::tween(window, "canvas-cut", if self.cut.full() { 1. } else { 0. }, 360, ui::motion::cubic_out)
    }

    /// macOS 窗口按钮的位置
    pub(crate) fn lights(&self, window: &mut Window) -> Point<Pixels> {
        chrome::canvas_lights(self.cut_shown(window))
    }

    /// 剪辑台：盖在画布上的浮层，或停靠在画布下方
    pub(super) fn cut_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let stage = self.cut.stage.as_ref()?.clone();
        let full = self.cut.full();
        let shown = self.cut_shown(window);
        self.cut.settled = full && shown >= 1.;
        if self.cut.leaving && shown < 0.01 {
            self.cut.leaving = false;
            cx.defer_in(window, |this, _, cx| {
                if !this.cut.open() {
                    this.show_cut_stage(CutView::Closed, cx);
                    cx.notify();
                }
            });
            // 剪辑台在下一帧才换成收起的布局，这一帧不参与排版
            return None;
        }
        if full || self.cut.leaving {
            return Some(cut_overlay(stage, shown, full));
        }
        if !self.cut.open() {
            return Some(stage.into_any_element());
        }
        let p = cx.theme();
        let height = self.dock_height(window.viewport_size().height.into(), cx);
        let grip = div()
            .id("resize-cut")
            .group("cut-grip")
            .h(px(10.))
            .w_full()
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_row_resize()
            .child(div().w(px(40.)).h(px(4.)).rounded_full().bg(p.border).group_hover("cut-grip", |d| d.bg(p.tertiary)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if e.click_count == 2 {
                        this.cut.resize = None;
                        this.cut.height = None;
                        this.set_cut_view(CutView::Full, cx);
                        if let Some(stage) = &this.cut.stage {
                            let focus = stage.read(cx).focus.clone();
                            focus.focus(window, cx);
                        }
                    } else {
                        this.cut.resize = Some((e.position.y.into(), height));
                        cx.notify();
                    }
                }),
            );
        Some(
            div()
                .id("canvas-cut")
                .v_flex()
                .relative()
                .w_full()
                .h(px(height))
                .flex_none()
                .bg(p.surface)
                .occlude()
                .child(grip)
                .child(div().flex_1().min_h_0().relative().child(stage))
                .into_any_element(),
        )
    }

    fn finish_cut_resize(&mut self, cx: &mut Context<Self>) {
        self.cut.resize = None;
        if let Some(height) = self.cut.height.take() {
            Layout::set_cut_height(height, cx);
        }
        cx.notify();
    }

    pub(super) fn resize_cut(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (y, height) = self.cut.resize?;
        Some(
            div()
                .id("cut-drag")
                .absolute()
                .inset_0()
                .occlude()
                .cursor_row_resize()
                .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, window, cx| {
                    let dy = f32::from(e.position.y) - y;
                    let limit = (f32::from(window.viewport_size().height) - chrome::TITLE_BAR - 160.).clamp(CUT_MIN_HEIGHT, CUT_MAX_HEIGHT);
                    this.cut.height = Some((height - dy).round().clamp(CUT_MIN_HEIGHT, limit));
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.finish_cut_resize(cx);
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.finish_cut_resize(cx);
                    }),
                )
                .into_any_element(),
        )
    }
}
