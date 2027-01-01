//! 分集条与段落缩略图条：选择、横向滚动、拖动排序、插入与删除

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Episode, Shot};

use super::kit::{Tip, alpha, blob, body_bg, progress_ring};
use super::logic::*;
use super::{DragGhost, DragItem, DragKind, StoryboardStage, Strips};
use crate::images::Thumb;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

const EP_W: f32 = 180.;
const SEG_W: f32 = 64.;
const GAP: f32 = 8.;

impl StoryboardStage {
    /// 缩略图条的纵向位置：随卡身滚动，到顶后吸在顶部
    pub(super) fn strip_top(&self, _episodes: &[Episode], _any: bool) -> Pixels {
        let scrolled = -self.scroll.offset().y;

        (px(16. + 64.) - scrolled).max(px(0.))
    }

    pub(super) fn render_strips(
        &mut self,
        episodes: &[Episode],
        shots: &[Shot],
        current: &str,
        picked: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Strips {
        let p = cx.theme();

        if self.revealed != picked {
            self.revealed = picked.to_owned();
            if let Some(index) = shots.iter().position(|shot| shot.key == picked) {
                cx.on_next_frame(window, move |this, _, cx| this.reveal_thumb(index, cx));
            }
        }

        Strips { episodes: self.episode_strip(episodes, current, p, cx), segments: self.segment_strip(shots, current, picked, p, cx) }
    }

    /// 把选中的缩略图滚进可见范围，两端各留 40 给渐隐
    fn reveal_thumb(&self, index: usize, cx: &mut Context<Self>) {
        let left = px(index as f32 * (SEG_W + GAP) - 40.);
        let right = left + px(SEG_W + 80.) - self.seg_scroll.bounds().size.width;
        let offset = self.seg_scroll.offset();
        let target = if left < -offset.x {
            left
        } else if right > -offset.x {
            right
        } else {
            return;
        };
        let x = -target.clamp(px(0.), self.seg_scroll.max_offset().x);
        if x != offset.x {
            self.seg_scroll.set_offset(point(x, offset.y));
            cx.notify();
        }
    }

    fn episode_strip(&mut self, episodes: &[Episode], current: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let keys: Vec<String> = episodes.iter().map(|episode| episode.key.clone()).collect();
        let order: Vec<&Episode> = match &self.drag {
            Some((DragKind::Episode, key, index)) => {
                move_key(&keys, key, *index).iter().filter_map(|key| episodes.iter().find(|episode| &episode.key == key)).collect()
            }
            _ => episodes.iter().collect(),
        };
        let dragging = self.drag.as_ref().filter(|(kind, _, _)| *kind == DragKind::Episode).map(|(_, key, _)| key.clone());
        let mut row: Vec<AnyElement> = Vec::new();

        for (position, episode) in order.iter().enumerate() {
            let key = episode.key.clone();
            let selected = episode.key == current;
            let is_dragging = dragging.as_deref() == Some(episode.key.as_str());
            let tag = episode_tag(episode.number);

            if position > 0 {
                row.push(
                    self.gap_slot(
                        SharedString::from(format!("ep-gap-{position}")),
                        24.,
                        16.,
                        t_key("agent.storyboard.insertEpisode"),
                        p,
                        cx.listener(move |this, _, _, cx| this.insert_episode(position, cx)),
                    )
                    .into_any_element(),
                );
            }

            let item = DragItem { kind: DragKind::Episode, key: key.clone(), label: tag.clone(), image: None, size: (EP_W, 64.) };
            let ghost = item.clone();
            let group = SharedString::from(format!("ep-{}", episode.key));
            let delete_key = episode.key.clone();
            let delete_tag = tag.clone();
            let delete_count = 0usize;
            let _ = delete_count;

            row.push(
                div()
                    .id(SharedString::from(format!("ep-{}", episode.key)))
                    .group(group.clone())
                    .relative()
                    .w(px(EP_W))
                    .h(px(64.))
                    .flex_none()
                    .opacity(if is_dragging { 0.35 } else { 1. })
                    .child(
                        div()
                            .id(SharedString::from(format!("ep-button-{}", episode.key)))
                            .size_full()
                            .v_flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .px(px(24.))
                            .rounded(px(18.))
                            .cursor_pointer()
                            .when(selected, |el| el.bg(p.primary).text_color(p.inverse))
                            .when(!selected, |el| el.bg(p.background).text_color(p.primary).hover(|el| el.bg(p.surface_hover)))
                            .child(div().t_body_strong().font_weight(FontWeight::SEMIBOLD).child(tag))
                            .when(!episode.title.is_empty(), |el| {
                                el.child(
                                    div()
                                        .max_w_full()
                                        .truncate()
                                        .t_caption()
                                        .text_color(if selected { p.inverse } else { p.secondary })
                                        .child(episode.title.clone()),
                                )
                            })
                            .on_drag(item, move |_, _, _, cx| {
                                let ghost = ghost.clone();

                                cx.new(|_| DragGhost { item: ghost, palette: p })
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected = Some(key.clone());
                                cx.notify();
                            })),
                    )
                    .when(!selected, |el| {
                        let key = delete_key.clone();
                        let tag = delete_tag.clone();

                        el.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(4.))
                                .flex()
                                .items_center()
                                .opacity(0.)
                                .group_hover(group.clone(), |el| el.opacity(1.))
                                .child(icon("grip", 16, p.tertiary)),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("ep-delete-{}", delete_key)))
                                .absolute()
                                .top(px(4.))
                                .right(px(4.))
                                .w(px(16.))
                                .h(px(16.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(5.))
                                .bg(p.tertiary)
                                .cursor_pointer()
                                .opacity(0.)
                                .group_hover(group.clone(), |el| el.opacity(1.))
                                .tip(t_key("agent.storyboard.deleteEpisode"), p)
                                .child(icon("close", 12, p.on_image))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let count = this
                                        .store
                                        .read(cx)
                                        .board
                                        .as_ref()
                                        .map_or(0, |board| board.shots.iter().filter(|shot| shot.episode == key).count());

                                    this.confirm = Some(super::Confirm::Episode { key: key.clone(), tag: tag.clone(), shots: count });
                                    cx.notify();
                                })),
                        )
                    })
                    .into_any_element(),
            );
        }

        let count = order.len();

        row.push(
            div()
                .id("ep-add")
                .w(px(EP_W))
                .h(px(64.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(18.))
                .bg(p.background)
                .border_1()
                .border_color(p.alpha2)
                .cursor_pointer()
                .hover(|el| el.bg(p.surface_hover))
                .when(count > 0, |el| el.ml(px(GAP)))
                .tip(t_key("agent.storyboard.addEpisode"), p)
                .child(icon("plus", 20, p.tertiary))
                .on_click(cx.listener(move |this, _, _, cx| this.insert_episode(count, cx)))
                .into_any_element(),
        );

        let pitch = EP_W + GAP;
        let handle = self.ep_scroll.clone();
        let total = keys.len();

        div()
            .relative()
            .h(px(64.))
            .flex_none()
            .child(
                div()
                    .id("ep-strip")
                    .size_full()
                    .h_flex()
                    .overflow_x_scroll()
                    .track_scroll(&self.ep_scroll)
                    .on_drag_move::<DragItem>(cx.listener(move |this, event: &DragMoveEvent<DragItem>, _, cx| {
                        this.drag_over(event, DragKind::Episode, pitch, EP_W, total, cx)
                    }))
                    .on_drop::<DragItem>(cx.listener(|this, item: &DragItem, _, cx| this.drop_item(item, DragKind::Episode, cx)))
                    .children(row),
            )
            .child(scroll_edge("ep", &handle, true, body_bg(p), p, cx))
            .child(scroll_edge("ep", &handle, false, body_bg(p), p, cx))
            .into_any_element()
    }

    fn segment_strip(&mut self, shots: &[Shot], current: &str, picked: &str, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let keys: Vec<String> = shots.iter().map(|shot| shot.key.clone()).collect();
        let order: Vec<&Shot> = match &self.drag {
            Some((DragKind::Segment, key, index)) => {
                move_key(&keys, key, *index).iter().filter_map(|key| shots.iter().find(|shot| &shot.key == key)).collect()
            }
            _ => shots.iter().collect(),
        };
        let dragging = self.drag.as_ref().filter(|(kind, _, _)| *kind == DragKind::Segment).map(|(_, key, _)| key.clone());
        let handle = self.store.clone();
        let store = handle.read(cx);
        let board = store.board.as_ref();
        let index = VideoIndex::build(&store.messages);
        let launching = &store.storyboard.launching;
        let images = store.images.clone();
        let mut row: Vec<AnyElement> = Vec::new();
        let episode = current.to_owned();

        // 只渲染可见范围前后的格子，其余用等宽的占位撑开
        let pitch_px = SEG_W + GAP;
        let total_items = order.len();
        let viewport = f32::from(self.seg_scroll.bounds().size.width).max(640.);
        let scrolled = (-f32::from(self.seg_scroll.offset().x)).max(0.);
        let first = ((scrolled / pitch_px).floor() as usize).min(total_items).saturating_sub(6);
        let end = (((scrolled + viewport) / pitch_px).ceil() as usize + 6).min(total_items);

        if first > 0 {
            row.push(div().w(px(first as f32 * pitch_px - GAP)).h(px(112.)).flex_none().into_any_element());
        }

        for (position, shot) in order.iter().enumerate().skip(first).take(end.saturating_sub(first)) {
            let key = shot.key.clone();
            let selected = shot.key == picked;
            let is_dragging = dragging.as_deref() == Some(shot.key.as_str());
            let state = video_state(shot, &index);
            let generating = matches!(state, VideoState::Generating) || launching.contains(&shot.key);
            let media = match &state {
                VideoState::Video(media) | VideoState::Candidate(media) if !generating => Some(media.clone()),
                _ => None,
            };
            let view = media.as_ref().and_then(|media| board.and_then(|board| media_view(board, media, &store.assets.paths)));
            let poster = view.as_ref().and_then(|view| view.poster.clone());
            let image = poster.as_deref().and_then(|path| images.get(path)).and_then(|thumb| match thumb {
                Thumb::Ready(image) => Some(ImageSource::Image(image)),
                _ => None,
            });
            let covered = view.as_ref().is_some_and(|view| view.video) && (image.is_some() || poster.is_some());
            let failed = matches!(state, VideoState::Failed(_)) && !generating;
            let empty = !covered && !generating && !failed;
            let label = shot_label(shot);
            let group = SharedString::from(format!("seg-{}", shot.key));
            let text = if empty {
                p.tertiary
            } else if covered {
                p.on_image
            } else {
                p.primary
            };
            let item = DragItem {
                kind: DragKind::Segment,
                key: key.clone(),
                label: shot.number.to_string(),
                image: image.clone(),
                size: (SEG_W, 112.),
            };
            let ghost = item.clone();

            if position > 0 {
                row.push(
                    self.gap_slot(
                        SharedString::from(format!("seg-gap-{position}")),
                        24.,
                        24.,
                        t_key("agent.storyboard.insertSegment"),
                        p,
                        cx.listener({
                            let episode = episode.clone();

                            move |this, _, _, cx| this.add_segment(&episode, position, cx)
                        }),
                    )
                    .into_any_element(),
                );
            }

            let delete_key = shot.key.clone();
            let cell = div()
                .id(SharedString::from(format!("seg-{}", shot.key)))
                .group(group.clone())
                .relative()
                .w(px(SEG_W))
                .h(px(112.))
                .flex_none()
                .opacity(if is_dragging {
                    0.35
                } else if shot.status == "skipped" {
                    0.6
                } else {
                    1.
                })
                .child(
                    div()
                        .id(SharedString::from(format!("seg-button-{}", shot.key)))
                        .relative()
                        .size_full()
                        .rounded(px(6.))
                        .overflow_hidden()
                        .cursor_pointer()
                        .text_color(text)
                        .when(empty, |el| el.bg(p.background).border_1().border_color(p.alpha2))
                        .when(!empty, |el| el.bg(p.surface_hover))
                        .when_some(image.filter(|_| covered), |el, source| el.child(img(source).size_full().object_fit(ObjectFit::Cover)))
                        .when(covered, |el| el.child(div().absolute().inset_0().bg(p.overlay_image)))
                        .when(generating, |el| {
                            el.child(
                                blob(
                                    SharedString::from(format!("blob-a-{}", shot.key)),
                                    p.accent,
                                    px(45.),
                                    Some(px(5.)),
                                    Some(px(18.)),
                                    0.,
                                )
                                .into_any_element(),
                            )
                            .child(
                                blob(
                                    SharedString::from(format!("blob-b-{}", shot.key)),
                                    p.warning,
                                    px(45.),
                                    Some(px(14.)),
                                    Some(px(49.)),
                                    0.5,
                                )
                                .into_any_element(),
                            )
                            .child(div().absolute().top(px(8.)).right(px(8.)).child(progress_ring(
                                SharedString::from(format!("ring-{}", shot.key)),
                                16.,
                                p.accent,
                            )))
                        })
                        .when(failed, |el| el.child(div().absolute().top(px(8.)).right(px(8.)).child(icon("info", 16, p.warning))))
                        .child(
                            div()
                                .absolute()
                                .top(px(6.))
                                .left(px(6.))
                                .t_body_strong()
                                .font_weight(FontWeight::SEMIBOLD)
                                .opacity(1.)
                                .group_hover(group.clone(), |el| el.opacity(0.))
                                .child(shot.number.to_string()),
                        )
                        .child(
                            div()
                                .absolute()
                                .bottom(px(6.))
                                .left(px(6.))
                                .t_caption()
                                .text_color(if !covered && !empty { p.secondary } else { text })
                                .child(duration_label(shot.seconds)),
                        )
                        .on_drag(item, move |_, _, _, cx| {
                            let ghost = ghost.clone();

                            cx.new(|_| DragGhost { item: ghost, palette: p })
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.strip_focus, cx);
                            this.jump(key.clone(), true, cx)
                        })),
                )
                .child(div().absolute().inset_0().rounded(px(6.)).opacity(if selected { 1. } else { 0. }).shadow(vec![
                    BoxShadow {
                        color: p.surface.into(),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(2.),
                        inset: true,
                    },
                    BoxShadow {
                        color: p.accent.into(),
                        offset: point(px(0.), px(0.)),
                        blur_radius: px(0.),
                        spread_radius: px(1.),
                        inset: true,
                    },
                ]))
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(32.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .pl(px(0.))
                        .opacity(0.)
                        .group_hover(group.clone(), |el| el.opacity(1.))
                        .child(icon("grip", 16, if covered { p.on_image } else { p.tertiary })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("seg-delete-{}", shot.key)))
                        .absolute()
                        .top(px(-3.))
                        .right(px(-3.))
                        .w(px(16.))
                        .h(px(16.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .bg(p.tertiary)
                        .shadow(vec![BoxShadow {
                            color: p.surface.into(),
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(2.),
                            inset: false,
                        }])
                        .cursor_pointer()
                        .opacity(0.)
                        .group_hover(group.clone(), |el| el.opacity(1.))
                        .tip(t_key("agent.storyboard.deleteSegment"), p)
                        .child(icon("close", 12, p.surface))
                        .on_click(cx.listener(move |this, _, _, cx| this.ask_delete_segment(&delete_key, cx))),
                );

            let _ = label;
            row.push(cell.into_any_element());
        }

        if end < total_items {
            row.push(div().w(px((total_items - end) as f32 * pitch_px)).h(px(112.)).flex_none().into_any_element());
        }

        let count = order.len();
        let add_episode = episode.clone();

        row.push(
            div()
                .id("seg-add")
                .w(px(SEG_W))
                .h(px(112.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(p.background)
                .border_1()
                .border_dashed()
                .border_color(p.border)
                .cursor_pointer()
                .hover(|el| el.bg(p.surface_hover))
                .when(count > 0, |el| el.ml(px(GAP)))
                .tip(t_key("agent.storyboard.addSegment"), p)
                .child(icon("plus", 20, p.tertiary))
                .on_click(cx.listener(move |this, _, _, cx| this.add_segment(&add_episode, count, cx)))
                .into_any_element(),
        );

        let pitch = SEG_W + GAP;
        let handle = self.seg_scroll.clone();
        let total = keys.len();

        div()
            .id("seg-strip-frame")
            .track_focus(&self.strip_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.strip_key(event.keystroke.key.as_str(), cx)))
            .w_full()
            .px(px(16.))
            .py(px(16.))
            .bg(body_bg(p))
            .child(
                div()
                    .relative()
                    .h(px(112.))
                    .child(
                        div()
                            .id("seg-strip")
                            .size_full()
                            .h_flex()
                            .overflow_x_scroll()
                            .track_scroll(&self.seg_scroll)
                            .on_drag_move::<DragItem>(cx.listener(move |this, event: &DragMoveEvent<DragItem>, _, cx| {
                                this.drag_over(event, DragKind::Segment, pitch, SEG_W, total, cx)
                            }))
                            .on_drop::<DragItem>(cx.listener(|this, item: &DragItem, _, cx| this.drop_item(item, DragKind::Segment, cx)))
                            .children(row),
                    )
                    .child(scroll_edge("seg", &handle, true, body_bg(p), p, cx))
                    .child(scroll_edge("seg", &handle, false, body_bg(p), p, cx)),
            )
            .into_any_element()
    }

    /// 两项之间的插入位：悬停显示 `+`
    fn gap_slot(
        &self,
        id: SharedString,
        height: f32,
        width: f32,
        tip: String,
        p: Palette,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let group = id.clone();
        let group_id = id.clone();

        div().id(id).group(group.clone()).relative().w(px(GAP)).h_full().flex_none().child(
            div()
                .id(SharedString::from(format!("{}-plus", group)))
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(GAP / 2. - width / 2.))
                .w(px(width))
                .flex()
                .items_center()
                .justify_center()
                .opacity(0.)
                .group_hover(group, |el| el.opacity(1.))
                .child(
                    div()
                        .id(SharedString::from(format!("{}-btn", group_id)))
                        .w(px(width))
                        .h(px(height))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(if width < 24. { 5. } else { 8. }))
                        .bg(p.tertiary)
                        .cursor_pointer()
                        .tip(tip, p)
                        .child(icon("plus", 12, p.on_image))
                        .on_click(on_click),
                ),
        )
    }

    /// 拖动中指针所在的位置：中线在指针之前的其余项数；靠近两端 32 以内时自动滚动
    fn drag_over(&mut self, event: &DragMoveEvent<DragItem>, kind: DragKind, pitch: f32, width: f32, total: usize, cx: &mut Context<Self>) {
        let item = event.drag(cx).clone();

        if item.kind != kind {
            return;
        }

        let handle = if kind == DragKind::Episode { &self.ep_scroll } else { &self.seg_scroll };
        let bounds = event.bounds;
        let position = event.event.position.x;
        let delta = if position < bounds.left() + px(32.) {
            8.
        } else if position > bounds.right() - px(32.) {
            -8.
        } else {
            0.
        };

        if delta != 0. {
            let offset = handle.offset();
            let min = -handle.max_offset().x;

            handle.set_offset(point((offset.x + px(delta)).clamp(min, px(0.)), offset.y));
        }

        let content_x = f32::from(position - bounds.left() - handle.offset().x);
        let current = match &self.drag {
            Some((_, key, index)) if *key == item.key => *index,
            _ => usize::MAX,
        };
        let others = total.saturating_sub(1);
        let mut index = 0;

        for other in 0..others {
            let shifted = if current != usize::MAX && other >= current { other + 1 } else { other };
            let center = shifted as f32 * pitch + width / 2.;

            if content_x > center {
                index += 1;
            }
        }

        if current == usize::MAX {
            // 第一次移动：按它原来的位置起算
            index = index.min(others);
        }

        if self.drag.as_ref().map(|(_, key, at)| (key.as_str(), *at)) != Some((item.key.as_str(), index)) {
            self.drag = Some((kind, item.key.clone(), index));
            cx.notify();
        }
    }

    fn drop_item(&mut self, item: &DragItem, target: DragKind, cx: &mut Context<Self>) {
        let Some((kind, key, index)) = self.drag.take() else { return };

        if kind != target || key != item.key {
            return;
        }

        let store = self.store.read(cx);
        let Some(board) = store.board.as_ref() else { return };

        match kind {
            DragKind::Episode => {
                let mut episodes = board.episodes.clone();

                episodes.sort_by_key(|episode| episode.number);

                let keys: Vec<String> = episodes.iter().map(|episode| episode.key.clone()).collect();
                let order = move_key(&keys, &key, index);

                if order != keys {
                    self.store.update(cx, |store, cx| store.sb_reorder_episodes(order, cx));
                }
            }
            DragKind::Segment => {
                let Some(shot) = board.shots.iter().find(|shot| shot.key == key) else { return };
                let episode = shot.episode.clone();
                let mut list: Vec<&Shot> = board.shots.iter().filter(|item| item.episode == episode).collect();

                list.sort_by_key(|item| item.number);

                let keys: Vec<String> = list.iter().map(|item| item.key.clone()).collect();
                let order = move_key(&keys, &key, index);

                if order != keys {
                    self.store.update(cx, |store, cx| store.reorder_shots(&episode, order, cx));
                }
            }
        }

        cx.notify();
    }
}

fn t_key(key: &str) -> String {
    crate::i18n::t(key)
}

/// 一端的渐隐（宽 40）与 24 x 32 的翻页按钮，滚到这一端时淡出
fn scroll_edge(
    prefix: &str,
    handle: &ScrollHandle,
    start: bool,
    color: Rgba,
    p: Palette,
    cx: &mut Context<StoryboardStage>,
) -> impl IntoElement {
    let offset = handle.offset().x;
    let max = handle.max_offset().x;
    let shown = if start { offset < px(-1.) } else { -offset < max - px(1.) && max > px(1.) };
    let clear = alpha(color, 0.);
    let handle = handle.clone();
    let id = SharedString::from(format!("{}-{}", prefix, if start { "edge-start" } else { "edge-end" }));

    div()
        .absolute()
        .top_0()
        .bottom_0()
        .w(px(40.))
        .flex()
        .items_center()
        .when(start, |el| el.left_0().justify_start().bg(linear_gradient(90., linear_color_stop(color, 0.), linear_color_stop(clear, 1.))))
        .when(!start, |el| el.right_0().justify_end().bg(linear_gradient(270., linear_color_stop(color, 0.), linear_color_stop(clear, 1.))))
        .opacity(if shown { 1. } else { 0. })
        .when(!shown, |el| el.invisible())
        .child(
            div()
                .id(id)
                .w(px(24.))
                .h(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .bg(p.surface)
                .shadow(p.popover())
                .cursor_pointer()
                .hover(|el| el.bg(p.surface_hover))
                .child(icon(if start { "chevron-left" } else { "chevron-right" }, 16, p.primary))
                .on_click(cx.listener(move |_, _, _, cx| {
                    let offset = handle.offset();
                    let width = handle.bounds().size.width;
                    let delta = width * 0.8 * if start { 1. } else { -1. };

                    handle.set_offset(point((offset.x + delta).clamp(-handle.max_offset().x, px(0.)), offset.y));
                    cx.notify();
                })),
        )
}
