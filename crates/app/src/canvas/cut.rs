//! 画布与剪辑台共享资源库和登录会话，方案、播放头和历史记录归当前画布所有

use super::*;
use crate::editors::{Settings, Tool};
use crate::stages::editing::{CutView, EditingStage};
use crate::store::CanvasFilm;
use shotpoet_core::agent::{Output, Upload};
use shotpoet_editor::{Item, Material, MaterialKind};

pub(super) fn label(count: usize, cx: &App) -> String {
    match cx.global::<Settings>().tool {
        Tool::ShotPoet => t_with("canvas.menu.toTimeline", &[("count", count.to_string())]),
        tool => t_with("editors.sendSelected", &[("tool", tool.label()), ("count", count.to_string())]),
    }
}

#[derive(Default)]
pub(super) struct Cut {
    stage: Option<Entity<EditingStage>>,
    store: Option<Entity<AppStore>>,
    queue: Vec<Material>,
    view: CutView,
    height: Option<f32>,
    resize: Option<(f32, f32)>,
    pub(super) closing: bool,
    published: Option<CanvasFilm>,
    sync: Option<Task<()>>,
}

impl Cut {
    pub(super) fn open(&self) -> bool {
        self.view != CutView::Closed
    }
    pub(super) fn full(&self) -> bool {
        self.view == CutView::Full
    }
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
    let index = array(&node["generation"]["outputs"]).iter().position(|o| o["id"] == id).unwrap_or(0);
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
            .or_else(|| posters.get(node).map(|v| v.seconds))
            .or_else(|| node["generation"]["duration"].as_f64())
            .unwrap_or_default()
    };
    Some(Material { kind, item, seconds })
}

fn uploads(record: &Value, outputs: &[Value]) -> impl Iterator<Item = Upload> {
    outputs.iter().filter_map(move |o| {
        let mut out: Output = serde_json::from_value(o.clone()).ok()?;
        if out.id.is_empty() || out.status != "succeeded" || out.deleted_at.is_some() || o["pending"] == true {
            return None;
        }
        if out.kind.is_empty() {
            out.kind = record["kind"].as_str()?.to_owned();
        }
        if out.duration <= 0. {
            out.duration = record["duration"].as_f64().unwrap_or_default();
        }
        let file = out.file.take().filter(|s| !s.is_empty());
        out.file = match out.kind.as_str() {
            "video" => out.video.clone().filter(|s| !s.is_empty()).or(file),
            "image" => file.or_else(|| out.image.clone()),
            _ => file,
        };
        if out.file.as_deref().is_none_or(str::is_empty) {
            return None;
        }
        Some(Upload { title: record["title"].as_str().unwrap_or_default().to_owned(), output: out })
    })
}

fn merge_sources(store: &mut AppStore, items: impl Iterator<Item = Upload>, current: bool, cx: &mut Context<AppStore>) {
    let Some(board) = store.board.as_mut() else { return };
    let mut indices: HashMap<_, _> = board.uploads.iter().enumerate().map(|(i, u)| (u.output.id.clone(), i)).collect();
    for item in items {
        if let Some(&i) = indices.get(&item.output.id) {
            if current {
                board.uploads[i] = item;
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
    pub(crate) fn merge_cut_records(&mut self, records: &Value, cx: &mut Context<Self>) {
        merge_sources(self, array(records).iter().flat_map(|g| uploads(g, array(&g["outputs"]))), false, cx);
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
        entries.sort_by(|a, b| a.1.y.total_cmp(&b.1.y).then_with(|| a.1.x.total_cmp(&b.1.x)));
        let mut from = 0;
        while from < entries.len() {
            let first = entries[from].1;
            let end =
                (from + 1..entries.len()).find(|&i| entries[i].1.y + entries[i].1.h / 2. > first.y + first.h).unwrap_or(entries.len());
            entries[from..end].sort_by(|a, b| a.1.x.total_cmp(&b.1.x));
            from = end;
        }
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

    pub(super) fn refresh_cuts(&self, cx: &mut Context<Self>) {
        if let Some(store) = &self.cut.store {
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
        let Some(store) = &self.cut.store else { return };
        let mut assets = Vec::new();
        let mut missing = HashSet::new();
        for n in &self.nodes {
            let record = if n["kind"] == "asset" { &n["upload"] } else { &n["generation"] };
            let outputs = if n["kind"] == "asset" { std::slice::from_ref(output(n)) } else { array(&record["outputs"]) };
            missing.extend(
                outputs.iter().filter(|out| !out["deletedAt"].is_null() || out["pending"] == true).filter_map(|out| out["id"].as_str()),
            );
            for mut upload in uploads(record, outputs) {
                if upload.title.is_empty() {
                    upload.title = edit::title(n);
                }
                assets.push(upload);
            }
        }
        store.update(cx, |store, cx| {
            store.canvas_clips = self.nodes.iter().filter_map(|n| clip(n, &self.video_posters)).collect();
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
        cx.subscribe(&store, |this, sender, film: &CanvasFilm, cx| {
            if !this.owner() || this.cut.store.as_ref() != Some(&sender) {
                return;
            }
            this.set_cut_view(CutView::Dock, cx);
            this.cut.published = Some(film.clone());
            this.anchor = None;
            this.place(json!({"kind":"asset","asset":film.upload}), cx);
        })
        .detach();
        cx.observe(&store, |this, store, cx| {
            if this.cut.store.as_ref() != Some(&store) {
                return;
            }
            this.drain_clips(cx);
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
        self.cut.stage = Some(stage);
        self.cut.store = Some(store.clone());
        self.sync_clips(cx);
        store.update(cx, |s, cx| {
            s.edit_reload_board(cx);
            s.load_quote(cx);
        });
    }

    pub(super) fn published(&mut self, id: &Value, cx: &mut Context<Self>) {
        if self.cut.published.as_ref().is_some_and(|film| id == &film.upload)
            && let Some(film) = self.cut.published.take()
        {
            toast::show(cx, t_with("canvas.cut.exported", &[("name", film.name)]), true);
        }
    }

    pub(super) fn toggle_cut(&mut self, insert: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_cut(insert.then(|| self.clips()), window, cx);
    }

    pub(super) fn open_cut(&mut self, insert: Option<Vec<Material>>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.owner() {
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
        if !self.cut.open() {
            self.set_cut_view(CutView::Dock, cx);
        }
        if let Some(clips) = insert {
            self.cut.queue.extend(clips);
            self.drain_clips(cx);
        }
        cx.notify();
    }

    fn drain_clips(&mut self, cx: &mut Context<Self>) {
        let Some(store) = &self.cut.store else { return };
        if self.cut.queue.is_empty() || !store.read(cx).editing.cuts_ready || !self.owner() {
            return;
        }
        let queue = std::mem::take(&mut self.cut.queue);
        store.update(cx, |s, cx| s.append_canvas_clips(queue, cx));
    }

    fn set_cut_view(&mut self, view: CutView, cx: &mut Context<Self>) {
        if self.cut.view == view {
            return;
        }
        self.cut.view = view;
        if let Some(stage) = &self.cut.stage {
            stage.update(cx, |stage, cx| {
                stage.cut_view = view;
                cx.notify();
            });
        }
        if view == CutView::Closed {
            self.cut.sync = None;
            self.pause_cut(cx);
        } else if self.cut.sync.is_none() && self.realtime() && self.store.read(cx).account.workspace.is_some() {
            // 剪辑方案的保存不会触发画布节点变更通知
            self.cut.sync = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(15)).await;
                    if this
                        .update(cx, |this, cx| {
                            if let Some(stage) = &this.cut.stage {
                                let stage = stage.read(cx);
                                if stage.renaming.is_some()
                                    || stage.gesture.is_some()
                                    || stage.dialog.is_some()
                                    || stage.store.read(cx).editing.playing
                                {
                                    return;
                                }
                            }
                            this.refresh_cuts(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
            }));
        }
        cx.notify();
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

    pub(super) fn cut_view(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let stage = self.cut.stage.as_ref()?.clone();
        if !self.cut.open() {
            return Some(stage.into_any_element());
        }
        let p = cx.theme();
        let max = (f32::from(window.viewport_size().height) - chrome::TITLE_BAR - 160.).max(240.);
        let height = self.cut.height.unwrap_or(320.).clamp(240., max);
        let mut dock = div().id("canvas-cut").v_flex().relative().w_full().bg(p.surface).occlude();
        if self.cut.full() {
            dock = dock.flex_1().min_h_0();
        } else {
            dock = dock.h(px(height)).flex_none().child(
                div()
                    .id("resize-cut")
                    .h(px(6.))
                    .w_full()
                    .flex_none()
                    .bg(p.alpha1)
                    .cursor_row_resize()
                    .hover(|d| d.bg(p.accent))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            this.cut.resize = Some((e.position.y.into(), height));
                            cx.notify();
                        }),
                    ),
            );
        }
        Some(dock.child(div().flex_1().min_h_0().relative().child(stage)).into_any_element())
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
                .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                    this.cut.height = Some(height + y - f32::from(e.position.y));
                    cx.notify();
                }))
                .on_mouse_up(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.cut.resize = None;
                        cx.notify();
                    }),
                )
                .on_mouse_up_out(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.cut.resize = None;
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }
}
