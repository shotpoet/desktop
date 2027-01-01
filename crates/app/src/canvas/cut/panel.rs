//! 剪辑节点的画面、节点内播放，以及检查器里的参考、画幅与粗剪要求

use super::*;
use crate::canvas::panels::resources::Item as Resource;
use crate::stages::editing::{RATIOS, RoughDialog};
use crate::ui::{
    menu::{self, MenuView},
    popup::BoundsCell,
    tooltip,
};
use shotpoet_editor::{SourceKind, item_length, remove_items};

/// 节点画面上最多画出的片段数
const SEGMENTS: usize = 16;

/// 检查器正在编辑的方案：`start` 为读到方案后开始播放
#[derive(Default)]
pub(super) struct Bound {
    edit: String,
    form: Option<Entity<RoughDialog>>,
    playing: bool,
    start: bool,
}

impl Bound {
    pub(super) fn playing(&self) -> bool {
        self.playing
    }
}

fn timecode(seconds: f64) -> String {
    let seconds = seconds.round().max(0.) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

impl Canvas {
    /// 当前方案是不是选中的剪辑节点对应的方案
    fn bound_store(&self, edit: &str, cx: &App) -> Option<&Entity<AppStore>> {
        self.cut.store.as_ref().filter(|store| store.read(cx).current_edit_ref().is_some_and(|current| current.key == edit))
    }

    /// 选中剪辑节点时把它的方案设为当前方案，检查器、节点内播放与剪辑台显示同一套方案
    pub(in crate::canvas) fn bind_cut(&mut self, node: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let edit = node["cut"]["edit"].as_str().unwrap_or_default();
        if edit.is_empty() || !self.owner() || self.denied || self.closing || !self.realtime() {
            return;
        }
        if self.cut.bound.edit != edit {
            self.cut.bound = Bound { edit: edit.to_owned(), ..Default::default() };
            if self.cut.stage.is_none() {
                self.init_cut(window, cx);
            }
            if let Some(store) = &self.cut.store {
                store.update(cx, |store, cx| store.open_canvas_cut(edit.to_owned(), cx));
            }
        }
        if self.cut.bound.form.is_none()
            && let Some(store) = self.bound_store(edit, cx).cloned()
        {
            self.cut.bound.form = Some(cx.new(|cx| RoughDialog::new(store, true, window, cx)));
        }
    }

    /// 取消选中、移出视野或展开剪辑台后停止节点内播放
    pub(in crate::canvas) fn sync_cut_node(&mut self, cx: &mut Context<Self>) {
        if self.panel != Some(Panel::Inputs) {
            self.cut.adding = false;
        }
        if self.cut.bound.edit.is_empty() {
            return;
        }
        let edit = self.cut.bound.edit.clone();
        let id = match self.selected.as_slice() {
            [id] if self.node(id).is_some_and(|node| node["cut"]["edit"] == edit.as_str()) => id.clone(),
            _ => {
                self.stop_cut_node(cx);
                self.cut.bound = Bound::default();
                return;
            }
        };
        if !self.cut.bound.playing {
            return;
        }
        if self.cut.open() || !self.playback_ready(cx) || self.shown_size(&id).is_none() {
            return self.stop_cut_node(cx);
        }
        if self.bound_store(&edit, cx).is_none() {
            return;
        }
        let Some(store) = self.cut.store.clone() else { return };
        if std::mem::take(&mut self.cut.bound.start) {
            store.update(cx, |store, cx| {
                if store.cut_finished() {
                    store.editing.playhead = 0.;
                }
                store.toggle_play(cx);
            });
        } else if store.read(cx).cut_finished() {
            return self.stop_cut_node(cx);
        }
        if let Some(stage) = &self.cut.stage {
            stage.update(cx, |stage, cx| stage.sync_inline(cx));
        }
    }

    pub(super) fn stop_cut_node(&mut self, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.cut.bound.playing) {
            return;
        }
        self.pause_cut(cx);
        if let Some(stage) = &self.cut.stage {
            let preview = stage.read(cx).preview.clone();
            preview.update(cx, |preview, cx| preview.set_compact(false, cx));
        }
        cx.notify();
    }

    /// 在节点上播放剪辑方案，剪辑台停靠时在剪辑台里播放
    fn play_cut_node(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.node(id).cloned() else { return };
        if self.space || self.hand || !self.owner() || !self.playback_ready(cx) {
            return;
        }
        self.focus.focus(window, cx);
        self.playback.clear(cx);
        if self.selected.as_slice() != [id] {
            self.select(vec![id.to_owned()], cx);
        }
        self.bind_cut(&node, window, cx);
        let edit = self.cut.bound.edit.clone();
        if self.cut.open() {
            if let Some(store) = self.bound_store(&edit, cx).cloned() {
                store.update(cx, |store, cx| store.toggle_play(cx));
            }
            return;
        }
        let Some(stage) = &self.cut.stage else { return };
        let preview = stage.read(cx).preview.clone();
        preview.update(cx, |preview, cx| preview.set_compact(true, cx));
        self.cut.bound.playing = true;
        self.cut.bound.start = true;
        cx.notify();
    }

    /// 剪辑节点的画面：封面上为播放与打开剪辑台，底部为时间刻度与主轨片段
    pub(in crate::canvas) fn cut_face(&self, node: &Value, (w, h): XY, p: Palette, cx: &Context<Self>) -> AnyElement {
        let id = key(node).to_owned();
        let cut = &node["cut"];
        if self.cut.bound.playing
            && cut["edit"] == self.cut.bound.edit.as_str()
            && let Some(stage) = &self.cut.stage
        {
            return div().id("cut-playback").absolute().inset_0().child(stage.read(cx).preview.clone()).into_any_element();
        }
        let clips = cut["clips"].as_u64().unwrap_or_default() as usize;
        let seconds = cut["seconds"].as_f64().unwrap_or_default();
        let open = self.owner() && self.realtime();
        let roomy = w >= 190. && h >= 112.;
        let layer = div().absolute().inset_0().v_flex().bg(p.overlay_image).text_color(p.on_image);
        if !roomy {
            let side = (w.min(h) * 0.45).clamp(2., 32.) as u32;
            return layer.items_center().justify_center().child(icon("agent-editing", side, p.on_image)).into_any_element();
        }
        let play = (open && clips > 0).then(|| {
            let id = id.clone();
            div()
                .id("cut-play")
                .size(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(p.on_image.opacity(0.18))
                .hover(|d| d.bg(p.on_image.opacity(0.3)))
                .cursor_pointer()
                .child(icon("play", 18, p.on_image))
                .tooltip(tooltip::text(t("detail.video.play")))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.play_cut_node(&id, window, cx)))
        });
        let expand = open.then(|| {
            div()
                .id("cut-expand")
                .h_flex()
                .flex_none()
                .items_center()
                .h(px(32.))
                .px(px(12.))
                .rounded(px(10.))
                .bg(p.on_image.opacity(0.18))
                .hover(|d| d.bg(p.on_image.opacity(0.3)))
                .cursor_pointer()
                .t_small()
                .child(t("canvas.cut.open"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, window, cx| this.open_cut_node(&id, window, cx)))
        });
        let strip = (h * 0.16).clamp(16., 36.);
        let marks = if w >= 360. { 5 } else { 3 };
        let ruler = div()
            .h_flex()
            .justify_between()
            .t_caption()
            .text_color(p.on_image.opacity(0.7))
            .children((0..marks).map(|i| timecode(seconds * i as f64 / (marks - 1) as f64)));
        let lane = div().h_flex().h(px(strip)).gap(px(2.)).children((0..clips.clamp(1, SEGMENTS)).map(|_| {
            div().flex_1().h_full().rounded(px(4.)).map(|d| {
                if clips == 0 { d.border_1().border_dashed().border_color(p.on_image.opacity(0.4)) } else { d.bg(p.on_image.opacity(0.28)) }
            })
        }));
        layer
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .v_flex()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .when(h >= 170., |d| d.child(icon("agent-editing", 28, p.on_image)))
                    .child(div().h_flex().gap(px(8.)).children(play).children(expand)),
            )
            .child(
                div()
                    .flex_none()
                    .v_flex()
                    .gap(px(4.))
                    .px(px(10.))
                    .pb(px(10.))
                    .when(seconds > 0. && h >= 140., |d| d.child(ruler))
                    .child(lane),
            )
            .into_any_element()
    }

    /// 检查器里剪辑节点的参考、画幅、粗剪要求与助手入口
    pub(in crate::canvas) fn cut_inspector(&self, node: &Value, p: Palette, cx: &Context<Self>) -> Div {
        let edit = node["cut"]["edit"].as_str().unwrap_or_default();
        let body = div().v_flex().flex_none().gap(px(14.));
        let Some(store) = self.bound_store(edit, cx) else {
            let failed = self.cut.store.as_ref().is_some_and(|store| store.read(cx).editing.cuts_failed);
            return body
                .child(div().t_small().text_color(p.secondary).child(t(if failed {
                    "canvas.cut.loadFailed"
                } else {
                    "canvas.addTo.loading"
                })))
                .when(failed, |d| {
                    d.child(button::outline("retry-bound-cut", t("common.retry")).small().on_click(cx.listener(|this, _, _, cx| {
                        if let Some(store) = &this.cut.store {
                            store.update(cx, AppStore::edit_reload_board);
                        }
                    })))
                });
        };
        let title = |key: &str| div().t_small().text_color(p.secondary).child(t(key));
        body.child(
            div()
                .v_flex()
                .gap(px(8.))
                .child(
                    div().h_flex().items_center().child(title("canvas.cut.references").flex_1()).child(
                        button::outline("cut-add-reference", t("canvas.cut.addReference"))
                            .small()
                            .icon("plus")
                            .on_click(cx.listener(|this, _, window, cx| this.pick_cut_reference(window, cx))),
                    ),
                )
                .child(self.cut_references(store, p, cx)),
        )
        .child(div().h_flex().items_center().child(title("canvas.cut.ratio").flex_1()).child(self.cut_ratio(store, p, cx)))
        .children(self.cut.bound.form.clone().map(|form| div().v_flex().gap(px(8.)).child(title("canvas.cut.rough")).child(form)))
        .when(self.agent_enabled(cx), |d| {
            d.child(button::outline("cut-assistant", t("canvas.cut.askAgent")).icon("nav-agent").fill().on_click(cx.listener(
                |this, _, _, cx| {
                    if !this.chat_open {
                        this.toggle_assistant(cx);
                    }
                },
            )))
        })
    }

    /// 主轨的片段，按先后编号
    fn cut_references(&self, store: &Entity<AppStore>, p: Palette, cx: &Context<Self>) -> Div {
        let saved = store.read(cx);
        let Some(track) = saved.current_edit_ref().and_then(|edit| edit.timeline.main_track()).filter(|track| !track.items.is_empty())
        else {
            return div().t_caption().text_color(p.tertiary).child(t("canvas.cut.empty"));
        };
        let locked = track.locked == Some(true);
        div().h_flex().flex_wrap().gap(px(6.)).children(track.items.iter().enumerate().map(|(index, item)| {
            let source = saved.sources.get(&item.key);
            let poster = || {
                let node = item.board_node.as_deref().and_then(|id| self.node(id))?;
                Some(ImageSource::from(self.video_posters.get(node)?.image.clone()))
            };
            let image = source.and_then(|source| saved.image(&source.src)).map(ImageSource::from).or_else(poster);
            let glyph = match source.map(|source| source.kind) {
                Some(SourceKind::Image) => "type-image",
                Some(SourceKind::Audio) => "sound",
                _ => "type-video",
            };
            let seconds = item_length(item, source);
            let badge = || div().absolute().px(px(4.)).rounded(px(4.)).bg(p.overlay_image).text_color(p.on_image).t_caption();
            let target = item.key.clone();
            let store = store.clone();
            div()
                .id(SharedString::from(format!("cut-reference-{}", item.key)))
                .group("cut-reference")
                .relative()
                .w(px(88.))
                .h(px(56.))
                .rounded(px(8.))
                .overflow_hidden()
                .bg(p.surface_hover)
                .flex()
                .items_center()
                .justify_center()
                .tooltip(tooltip::text(saved.clip_name(item)))
                .map(|d| match image {
                    Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                    None => d.child(icon(glyph, 20, p.tertiary)),
                })
                .child(badge().top(px(4.)).left(px(4.)).child((index + 1).to_string()))
                .when(seconds > 0., |d| d.child(badge().bottom(px(4.)).right(px(4.)).child(timecode(seconds))))
                .when(!locked, |d| {
                    d.child(
                        div()
                            .id("cut-reference-remove")
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .p(px(2.))
                            .rounded(px(5.))
                            .bg(p.overlay_image)
                            .opacity(0.)
                            .group_hover("cut-reference", |d| d.opacity(1.))
                            .cursor_pointer()
                            .child(icon("close", 12, p.on_image))
                            .tooltip(tooltip::text(t("canvas.cut.removeReference")))
                            .on_click(move |_, _, cx| {
                                store.update(cx, |store, cx| {
                                    let next = remove_items(&store.current_timeline(), &HashSet::from([target.clone()]));
                                    store.change(next, None, cx);
                                });
                            }),
                    )
                })
        }))
    }

    fn cut_ratio(&self, store: &Entity<AppStore>, p: Palette, cx: &Context<Self>) -> AnyElement {
        let saved = store.read(cx);
        let timeline = saved.current_timeline();
        let followed = saved.board.as_ref().map(|board| saved.cut_format(board, "", &timeline).ratio_label).unwrap_or_default();
        let follow = format!("{} · {followed}", t("canvas.cut.ratioFollow"));
        let current = timeline.ratio.unwrap_or_default();
        let label = if current.is_empty() { follow.clone() } else { current.clone() };
        let anchor = BoundsCell::default();
        let store = store.clone();
        div()
            .id("cut-node-ratio")
            .relative()
            .h_flex()
            .items_center()
            .gap(px(6.))
            .h(px(30.))
            .px(px(10.))
            .rounded(px(10.))
            .bg(p.surface_hover)
            .hover(|d| d.bg(p.alpha2))
            .cursor_pointer()
            .t_small()
            .child(label)
            .child(icon("chevron-down", 14, p.secondary))
            .child(anchor.track())
            .on_click(cx.listener(move |this, _, window, cx| {
                let choices = std::iter::once((follow.clone(), String::new())).chain(RATIOS.iter().map(|s| (s.to_string(), s.to_string())));
                let entries = choices
                    .map(|(label, value)| {
                        let store = store.clone();
                        let checked = value == current;
                        menu::Entry::Item(
                            menu::Item::new(label, move |_, cx| {
                                store.update(cx, |store, cx| {
                                    let mut timeline = store.current_timeline();
                                    timeline.ratio = (!value.is_empty()).then(|| value.clone());
                                    store.change(timeline, None, cx);
                                });
                            })
                            .checked(checked),
                        )
                    })
                    .collect();
                let view = cx.new(|_| MenuView::new(entries, 200.).max_height(320.));
                this.show_inspector_menu(anchor.get(), view, window, cx);
            }))
            .into_any_element()
    }

    /// 从画布、资源库和收藏里挑选参考，接在主轨末尾，可以连续挑选
    fn pick_cut_reference(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_panel(Panel::Inputs, window, cx);
        if self.panel == Some(Panel::Inputs) {
            self.cut.adding = true;
            self.anchor = Some(((self.size.0 - self.inspector_width() - 334.).max(8.), 14.));
        }
    }

    pub(in crate::canvas) fn add_cut_reference(&mut self, item: &Resource, cx: &mut Context<Self>) {
        let edit = self.cut.bound.edit.clone();
        let Some(store) = self.bound_store(&edit, cx).cloned() else {
            return toast::show(cx, t("canvas.addTo.loading"), false);
        };
        let placed = self.nodes.iter().find(|node| output(node)["id"] == item.id()).and_then(|node| clip(node, &self.video_posters));
        let material = placed.or_else(|| {
            let kind = match item.kind.as_str() {
                "image" => MaterialKind::Image,
                "video" => MaterialKind::Video,
                "audio" => MaterialKind::Audio,
                _ => return None,
            };
            let record = json!({"kind": item.kind, "title": item.name, "aiGenerated": item.ai_generated});
            let uploads: Vec<_> = outputs_of(&record, std::slice::from_ref(&item.output)).collect();
            if uploads.is_empty() {
                return None;
            }
            store.update(cx, |store, cx| merge_sources(store, uploads.into_iter(), false, cx));
            let image = kind == MaterialKind::Image;
            Some(Material {
                kind,
                item: Item {
                    upload: Some(item.id().to_owned()),
                    duration: image.then_some(3.),
                    source_in: (!image).then_some(0.),
                    ..Default::default()
                },
                seconds: layout::output_seconds(&item.output).unwrap_or_default(),
            })
        });
        let Some(material) = material else { return toast::error(cx, t("canvas.results.unavailable")) };
        store.update(cx, |store, cx| store.append_canvas_clips(vec![material], cx));
    }

    /// 能不能接到剪辑节点
    pub(in crate::canvas) fn can_cut(&self, node: &Value) -> bool {
        self.owner() && self.realtime() && clip(node, &self.video_posters).is_some()
    }

    /// 连线落在剪辑节点上时，把来源接在它的主轨末尾
    pub(in crate::canvas) fn wire_to_cut(&mut self, sources: &[String], target: &str, window: &mut Window, cx: &mut Context<Self>) {
        let clips: Vec<_> = sources.iter().filter_map(|id| clip(self.node(id)?, &self.video_posters)).collect();
        let Some(edit) = self.node(target).and_then(|node| node["cut"]["edit"].as_str()).map(str::to_owned) else { return };
        if clips.is_empty() || !self.owner() || self.denied || self.closing {
            return;
        }
        if self.cut.stage.is_none() {
            self.init_cut(window, cx);
        }
        if let Some(store) = &self.cut.store {
            store.update(cx, |store, cx| store.open_canvas_cut(edit.clone(), cx));
        }
        self.cut.target = Some(edit);
        self.cut.queue.extend(clips);
        self.drain_clips(cx);
        cx.notify();
    }
}
