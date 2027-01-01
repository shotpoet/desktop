//! 画布剪辑方案的画幅、素材与来源替换

use super::material::MaterialView;
use super::widgets::tool_button;
use super::*;
use crate::i18n::t_with;
use crate::store::editing::{SaveIssue, edit_id};
use crate::store::{EditFormat, edit_format};
use crate::ui::{button, dialog};
use shotpoet_core::agent::Workspace;
use shotpoet_editor::{Material, MaterialKind, source_span, speed_of};

pub(crate) const RATIOS: [&str; 8] = ["16:9", "3:2", "4:3", "1:1", "3:4", "2:3", "9:16", "21:9"];
fn ratio(label: &str) -> f64 {
    let (x, y) = label.split_once(':').unwrap_or(("16", "9"));
    x.parse::<f64>().unwrap_or(16.) / y.parse::<f64>().unwrap_or(9.)
}

impl AppStore {
    pub(crate) fn cut_format(&self, board: &Workspace, episode: &str, timeline: &Timeline) -> EditFormat {
        if self.canvas_board.is_none() {
            return edit_format(board, episode);
        }
        let follow = || {
            let Some(first) = timeline
                .main_track()
                .and_then(|t| t.items.first())
                .and_then(|i| board.source_of(i))
                .filter(|o| o.height > 0 && o.width > 0)
            else {
                return "16:9";
            };
            let distance = |id: &str| (ratio(id) * first.height as f64 / first.width as f64).ln().abs();
            RATIOS.into_iter().min_by(|a, b| distance(a).total_cmp(&distance(b))).unwrap_or("16:9")
        };
        let label = timeline.ratio.as_deref().filter(|s| RATIOS.contains(s)).unwrap_or_else(follow);
        EditFormat { ratio: ratio(label), ratio_label: label.into(), resolution: board.project.resolution.clone() }
    }

    pub(super) fn replacements(&self, timeline: &Timeline) -> HashMap<String, Material> {
        let mut changes = HashMap::new();
        let clips: HashMap<_, _> = self.canvas_clips.iter().filter_map(|clip| Some((clip.item.board_node.as_ref()?, clip))).collect();
        for track in &timeline.tracks {
            for item in &track.items {
                let Some(&clip) = item.board_node.as_ref().and_then(|id| clips.get(id)) else { continue };
                if item.upload == clip.item.upload {
                    continue;
                }
                let audio = track.kind == TrackKind::Audio;
                if (audio && clip.kind == MaterialKind::Image) || (!audio && clip.kind == MaterialKind::Audio) {
                    continue;
                }
                changes.insert(item.key.clone(), clip.clone());
            }
        }
        changes
    }

    fn replacement_ready(&self, clip: &Material) -> bool {
        (clip.kind == MaterialKind::Image || clip.seconds > 0.)
            && self.board.as_ref().is_some_and(|board| board.source_of(&clip.item).is_some())
    }

    fn replace_clips(&mut self, key: Option<&str>, cx: &mut Context<Self>) {
        let mut timeline = self.current_timeline();
        let updates = self.replacements(&timeline);
        let mut replaced = false;
        for item in timeline.tracks.iter_mut().flat_map(|t| t.items.iter_mut()) {
            let Some(clip) = updates.get(&item.key) else { continue };
            if key.is_some_and(|key| key != item.key) || !self.replacement_ready(clip) {
                continue;
            }
            replaced = true;
            let (start, end) = source_span(item, self.sources.get(&item.key));
            let length = if end > start { end - start } else { item.duration.unwrap_or_default() };
            item.upload = clip.item.upload.clone();
            item.media = None;
            item.version = clip.item.version;
            item.output_index = clip.item.output_index;
            if clip.kind == MaterialKind::Image {
                item.duration = Some(if length > 0. { length / speed_of(item) } else { 3. });
                item.source_in = None;
                item.source_out = None;
                item.speed = None;
            } else {
                let start = item.source_in.filter(|s| *s < clip.seconds - shotpoet_editor::MIN_LENGTH).unwrap_or(0.);
                item.source_in = Some(start);
                item.source_out = Some(if length > 0. && start + length < clip.seconds - 1. / FPS { start + length } else { 0. });
                item.duration = None;
            }
        }
        if replaced {
            self.change(timeline, None, cx);
        }
    }
}

impl EditingStage {
    fn cut_status(&self, timeline: &Timeline, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let store = self.store.read(cx);
        if !store.editing.cuts_ready {
            return None;
        }
        let row = |message: String| {
            div()
                .h_flex()
                .items_center()
                .gap(px(6.))
                .px(px(12.))
                .h(px(40.))
                .flex_none()
                .bg(p.surface_hover)
                .child(div().flex_1().min_w_0().t_caption().text_color(p.warning).truncate().child(message))
        };
        let Some((id, issue, busy)) = store.cut_issue() else {
            if !store.editing.cuts_failed
                && timeline.tracks.iter().flat_map(|t| &t.items).any(|item| item.upload.is_some() && !store.sources.contains_key(&item.key))
            {
                return Some(
                    row(t("canvasCuts.missingFiles"))
                        .child(button::outline("retry-cut-files", t("common.retry")).small().on_click(cx.listener(|this, _, _, cx| {
                            this.store.update(cx, |s, cx| s.find_cut_files(true, cx));
                        })))
                        .into_any_element(),
                );
            }
            return store.editing.cuts_failed.then(|| {
                row(t("canvasCuts.refreshFailed"))
                    .child(button::outline("cut-refresh", t("common.retry")).small().on_click(cx.listener(|this, _, _, cx| {
                        this.store.update(cx, AppStore::refresh_canvas_cuts);
                    })))
                    .into_any_element()
            });
        };
        let current = store.current_edit()?;
        if edit_id(&current) != id {
            let name = store.scope_edits().into_iter().find(|e| edit_id(e) == id)?.name;
            return Some(
                row(t_with("canvasCuts.other", &[("name", name)]))
                    .child(button::outline("cut-switch-unsaved", t("canvasCuts.switch")).small().on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.store.update(cx, |store, cx| store.choose_edit(&id, cx));
                        },
                    )))
                    .into_any_element(),
            );
        }
        let message = match issue {
            SaveIssue::Changed => "canvasCuts.changed",
            SaveIssue::Missing => "canvasCuts.missing",
            SaveIssue::Rejected => "canvasCuts.failed",
            SaveIssue::Retrying => "canvasCuts.retrying",
            SaveIssue::MissingFiles => "canvasCuts.missingFiles",
            SaveIssue::Incomplete => "canvasCuts.incomplete",
        };
        let copy = matches!(issue, SaveIssue::Changed | SaveIssue::Missing);
        let target = id.clone();
        Some(
            row(t(message))
                .child(button::outline("cut-discard", t("canvasCuts.discard")).small().disabled(busy).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let store = this.store.downgrade();
                        let id = target.clone();
                        dialog::confirm(
                            cx,
                            dialog::Confirm {
                                title: t_with("canvasCuts.discardTitle", &[("name", current.name.clone())]).into(),
                                text: t("canvasCuts.discardBody").into(),
                                ok: t("canvasCuts.discard").into(),
                                danger: true,
                                on_ok: Rc::new(move |_, cx| {
                                    let _ = store.update(cx, |store, cx| store.discard_cut_draft(&id, cx));
                                }),
                            },
                        );
                    },
                )))
                .child(
                    button::dark("cut-resolve", t(if copy { "canvasCuts.copy" } else { "common.retry" })).small().disabled(busy).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.store.update(cx, |store, cx| {
                                if copy {
                                    store.copy_cut_draft(&id, cx);
                                } else if issue == SaveIssue::MissingFiles {
                                    store.find_cut_files(true, cx);
                                } else {
                                    store.retry_cut(&id, cx);
                                }
                            });
                        }),
                    ),
                )
                .into_any_element(),
        )
    }

    pub(super) fn canvas_materials(&self, audio: bool, cx: &App) -> Vec<MaterialView> {
        let store = self.store.read(cx);
        let Some(board) = &store.board else { return vec![] };
        store
            .canvas_clips
            .iter()
            .filter(|m| (m.kind == MaterialKind::Audio) == audio)
            .filter_map(|m| {
                let upload = board.uploads.iter().find(|u| Some(&u.output.id) == m.item.upload.as_ref())?;
                Some(MaterialView {
                    key: m.item.board_node.clone()?,
                    label: store.clip_title(&m.item).unwrap_or_else(|| upload.display_name()).to_owned(),
                    badge: None,
                    version: m.item.version.filter(|&v| v > 1).map(|v| format!("V{v}")),
                    kind: m.kind,
                    poster: upload.output.image.clone(),
                    item: m.item.clone(),
                    seconds: m.seconds,
                })
            })
            .collect()
    }

    pub(super) fn updates_menu(&self, p: Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let store = self.store.read(cx);
        let Some(board) = &store.board else { return vec![] };
        let timeline = store.current_timeline();
        let updates = store.replacements(&timeline);
        let mut rows = vec![div().t_body_strong().p_2().child(t("canvas.cut.updated")).into_any_element()];
        let cover = |item: &shotpoet_editor::Item| {
            let source = board.source_of(item);
            let image = source.as_ref().and_then(|s| store.image(&s.src));
            let mut view =
                div().size(px(42.)).flex_none().flex().items_center().justify_center().rounded(px(6.)).bg(p.alpha1).overflow_hidden();
            if let Some(image) = image {
                view = view.child(img(image).size_full().object_fit(ObjectFit::Cover));
            } else {
                view = view.child(icon(
                    if source.is_some_and(|s| s.kind == shotpoet_editor::SourceKind::Audio) { "music" } else { "type-video" },
                    18,
                    p.secondary,
                ));
            }
            view
        };
        for item in timeline.tracks.iter().flat_map(|t| &t.items) {
            let Some(update) = updates.get(&item.key) else { continue };
            let key = item.key.clone();
            let label = store.clip_title(&update.item).unwrap_or_default().to_owned();
            let ready = store.replacement_ready(update);
            rows.push(
                div()
                    .h_flex()
                    .gap_2()
                    .p_2()
                    .items_center()
                    .child(cover(item))
                    .child(icon("arrow-right", 16, p.secondary))
                    .child(cover(&update.item))
                    .child(div().flex_1().min_w_0().truncate().t_caption().child(label))
                    .child(
                        crate::ui::button::outline(SharedString::from(format!("replace-{key}")), t("canvas.cut.replace"))
                            .small()
                            .disabled(!ready)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.menu = None;
                                this.store.update(cx, |s, cx| s.replace_clips(Some(&key), cx));
                            })),
                    )
                    .into_any_element(),
            );
        }
        if updates.len() > 1 {
            let ready = updates.values().any(|clip| store.replacement_ready(clip));
            rows.push(
                div()
                    .h_flex()
                    .p_2()
                    .justify_end()
                    .child(crate::ui::button::outline("cut-replace-all", t("canvas.cut.replaceAll")).small().disabled(!ready).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.store.update(cx, |s, cx| s.replace_clips(None, cx));
                        }),
                    ))
                    .into_any_element(),
            );
        }
        rows
    }

    pub(super) fn cut_bar(&self, cuts: Option<AnyElement>, export: AnyElement, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let timeline = store.current_timeline();
        let ready = store.editing.cuts_ready;
        let status = self.cut_status(&timeline, p, cx);
        let local = store.local_cuts();
        let changes = store.replacements(&timeline);

        let count = changes.len();
        let ratio_label = store.board.as_ref().map(|b| store.cut_format(b, "", &timeline).ratio_label).unwrap_or_default();
        let mut ratios = vec![(format!("{} · {ratio_label}", t("canvas.cut.ratioFollow")), String::new())];
        ratios.extend(RATIOS.into_iter().map(|s| (s.into(), s.into())));
        let full = self.cut_view == CutView::Full;
        let toggle = if full { CutView::Dock } else { CutView::Full };
        let mut bar = div().h_flex().h(px(52.)).flex_none().px(px(12.)).gap(px(8.)).items_center().border_b_1().border_color(p.alpha2);
        if full {
            bar = bar.child(crate::workspace::chrome::traffic_lights());
        }
        bar = bar.child(icon("agent-editing", 18, p.secondary)).children(cuts);
        if ready {
            let ratio_width = if !local && self.compact_cut_tools() { 152. } else { 208. };
            bar = bar
                .child(div().w(px(ratio_width)).min_w(px(76.)).child(self.select_field(
                    "cut-ratio",
                    ratios,
                    timeline.ratio.unwrap_or_default(),
                    p,
                    |this, value, cx| {
                        this.store.update(cx, |s, cx| {
                            let mut t = s.current_timeline();
                            t.ratio = (!value.is_empty()).then(|| value.to_owned());
                            s.change(t, None, cx);
                        })
                    },
                    cx,
                )))
                .when(!local, |bar| bar.child(self.rough_button(p, cx)).children(self.compare_button(p, cx)));
        }
        if full && ready && !local {
            bar = bar.children(self.erase_button(p, cx));
        }
        if count > 0 {
            let label = t_with("canvas.cut.updates", &[("count", count.to_string())]);
            bar = bar.child(
                super::widgets::pill("cut-updates", matches!(self.menu, Some(Menu::Updates)), p)
                    .child(icon("sync", 16, p.secondary))
                    .child(div().truncate().child(label))
                    .child(self.measure("pill:updates"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.menu = Some(Menu::Updates);
                        cx.notify();
                    })),
            );
        }
        let bar = bar
            .child(div().flex_1().h_full().when(full, |d| d.window_control_area(WindowControlArea::Drag)))
            .when(ready && !local, |d| {
                d.child(tool_button("cut-show", "nav-canvas", t("canvas.cut.showNode"), None, false, false, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.store.update(cx, |s, cx| {
                            s.ensure_canvas_edit(|_, edit, cx| cx.emit(crate::store::ShowCut(edit.key)), cx);
                        });
                    },
                )))
            })
            .child(export)
            .child(
                tool_button(
                    "cut-mode",
                    if full { "fullscreen-exit" } else { "fullscreen" },
                    t(if full { "canvas.cut.dock" } else { "canvas.cut.expand" }),
                    None,
                    false,
                    false,
                    p,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    cx.emit(toggle);
                })),
            )
            .child(
                tool_button("cut-close", "chevron-down", t("canvas.cut.close"), None, false, false, p)
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(CutView::Closed))),
            )
            .when(full, |d| d.child(crate::workspace::chrome::window_controls()));
        div().v_flex().flex_none().child(bar).children(status).into_any_element()
    }
}
