//! 播放器面板：标题行、画面与控制行（时间、剪切点跳转、播放、音量、画幅与全屏）

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{Layout, Timeline};

use super::bar::Action;
use super::draft::timecode;
use super::timeline::duration_label;
use super::widgets::{Tip as _, drop_button, tool_button};
use super::{CutView, EditingStage, panel};
use crate::i18n::t;
use crate::store::PreviewEvent;
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 画面区域的底色
const STAGE: u32 = 0x090909;

/// 播放键：32、圆角 8，`primary` 底
pub(super) fn play_button(playing: bool, disabled: bool, p: Palette) -> Stateful<Div> {
    div()
        .id("preview-play")
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(p.primary)
        .when(disabled, |button| button.opacity(0.48))
        .when(!disabled, |button| button.cursor_pointer().hover(|style| style.opacity(0.9)).active(|style| style.opacity(0.8)))
        .tip(t(if playing { "detail.video.pause" } else { "detail.video.play" }))
        .child(icon(if playing { "pause" } else { "play" }, 20, p.inverse))
}

impl EditingStage {
    /// 播放器面板
    pub(super) fn player(&mut self, p: Palette, timeline: &Timeline, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let (name, muted, playing, position) = {
            let store = self.store.read(cx);

            (
                store.current_edit_ref().map(|edit| edit.name.clone()).unwrap_or_default(),
                store.export.muted,
                store.editing.playing,
                store.editing.playhead,
            )
        };
        let actual = self.preview.read(cx).actual();
        let duration = layout.duration;
        let disabled = duration <= 0.0;
        let canvas = self.cut_view == CutView::Full;
        // 面板变窄时依次收起总时长、画幅与剪切点按钮
        let width = self.bounds_of("player").map_or(f32::MAX, |bounds| bounds.size.width.into());
        let format = {
            let store = self.store.read(cx);

            store.board.as_ref().map(|board| store.cut_format(board, &store.editing_scope(), timeline).ratio_label).unwrap_or_default()
        };
        let header = div()
            .h_flex()
            .h(px(48.))
            .flex_none()
            .pl(px(15.))
            .pr(px(11.))
            .items_center()
            .child(
                div()
                    .flex_none()
                    .t_body_strong()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.primary)
                    .child(t("desktop.cut.player.title")),
            )
            .child(div().mx(px(15.)).w(px(1.)).h(px(14.)).flex_none().bg(p.border))
            .child(div().flex_1().min_w_0().truncate().t_caption().text_color(p.secondary).child(name))
            .child(
                drop_button("player-fit", t(if actual { "desktop.cut.player.actual" } else { "desktop.cut.player.fit" }), false, p)
                    .child(self.measure("player-fit"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let pick = |actual: bool| {
                            move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
                                this.preview.update(cx, |preview, cx| preview.set_actual(actual, cx));
                            }
                        };
                        let rows = vec![
                            Action::new("zoom-focus", t("desktop.cut.player.fit"), pick(false)).checked(!actual),
                            Action::new("expand-line", t("desktop.cut.player.actual"), pick(true)).checked(actual),
                        ];

                        this.open_actions("player-fit", 180., rows, cx);
                    })),
            )
            .child(
                tool_button("player-more", "more", t("common.more"), None, false, false, p)
                    .relative()
                    .child(self.measure("player-more"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let end = this.snapshot(cx).1.duration;
                        let mut rows = vec![
                            Action::new("previous", t("desktop.cut.player.start"), |this, _, cx| {
                                this.store.update(cx, |store, cx| store.seek(0.0, cx));
                            }),
                            Action::new("next", t("desktop.cut.player.end"), move |this, _, cx| {
                                this.store.update(cx, |store, cx| store.seek(end, cx));
                            }),
                        ];

                        if canvas {
                            rows.push(
                                Action::new("dock-bottom", t("desktop.cut.dock"), |this, window, cx| {
                                    this.focus.focus(window, cx);
                                    cx.emit(CutView::Dock);
                                })
                                .apart(),
                            );
                        }

                        this.open_actions("player-more", 220., rows, cx);
                    })),
            );
        let time = div()
            .h_flex()
            .gap(px(12.))
            .t_caption_strong()
            .tabular()
            .whitespace_nowrap()
            .child(div().text_color(p.accent).child(timecode(position.min(duration))))
            .when(width >= 520., |time| {
                time.child(div().text_color(p.secondary).child("/")).child(div().text_color(p.secondary).child(timecode(duration)))
            });
        let transport = div()
            .h_flex()
            .flex_none()
            .gap(px(4.))
            .children((width >= 320.).then(|| {
                tool_button("player-previous", "previous", t("desktop.cut.player.previous"), None, false, disabled, p)
                    .on_click(cx.listener(|this, _, _, cx| this.jump(false, cx)))
            }))
            .child(play_button(playing, disabled, p).on_click(cx.listener(move |this, _, _, cx| {
                if !disabled {
                    this.store.update(cx, |store, cx| store.toggle_play(cx));
                }
            })))
            .children((width >= 320.).then(|| {
                tool_button("player-next", "next", t("desktop.cut.player.next"), None, false, disabled, p)
                    .on_click(cx.listener(|this, _, _, cx| this.jump(true, cx)))
            }));
        let ratio = if self.store.read(cx).canvas_board.is_some() {
            self.ratio_field("player-ratio", timeline, format, false, p, cx)
        } else {
            div().px(px(12.)).t_body().text_color(p.primary).child(format).into_any_element()
        };
        let tools = div()
            .h_flex()
            .flex_1()
            .min_w_0()
            .justify_end()
            .gap(px(4.))
            .child(self.mute_button(muted, p, cx))
            .children((width >= 440.).then_some(ratio))
            .child(self.full_button(p, cx));
        let controls = div()
            .h_flex()
            .h(px(56.))
            .flex_none()
            .pl(px(15.))
            .pr(px(11.))
            .items_center()
            .child(div().flex_1().min_w_0().child(time))
            .child(transport)
            .child(tools);

        panel(p)
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(16.))
            .v_flex()
            .child(self.measure("player"))
            .child(header)
            .child(div().flex_1().min_h_0().bg(rgb(STAGE)).p(px(8.)).child(self.preview_pane()))
            .child(controls)
            .into_any_element()
    }

    /// 停靠时的播放器：画面与一行控件
    pub(super) fn small_player(&mut self, p: Palette, layout: &Layout, cx: &mut Context<Self>) -> AnyElement {
        let (muted, playing, position) = {
            let store = self.store.read(cx);

            (store.export.muted, store.editing.playing, store.editing.playhead)
        };
        let disabled = layout.duration <= 0.0;

        panel(p)
            .size_full()
            .rounded(px(12.))
            .v_flex()
            .child(div().flex_1().min_h_0().rounded_t(px(11.)).bg(rgb(STAGE)).p(px(4.)).child(self.preview_pane()))
            .child(
                div()
                    .h_flex()
                    .h(px(40.))
                    .flex_none()
                    .px(px(4.))
                    .gap(px(4.))
                    .items_center()
                    .child(
                        tool_button(
                            "preview-play",
                            if playing { "pause" } else { "play" },
                            t(if playing { "detail.video.pause" } else { "detail.video.play" }),
                            None,
                            false,
                            disabled,
                            p,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if !disabled {
                                this.store.update(cx, |store, cx| store.toggle_play(cx));
                            }
                        })),
                    )
                    .child(div().flex_1().min_w_0().truncate().t_caption().tabular().text_color(p.secondary).child(format!(
                        "{} / {}",
                        duration_label(position.min(layout.duration).floor()),
                        duration_label(layout.duration)
                    )))
                    .child(self.mute_button(muted, p, cx))
                    .child(self.full_button(p, cx)),
            )
            .into_any_element()
    }

    fn mute_button(&self, muted: bool, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        tool_button(
            "player-mute",
            if muted { "sound-off" } else { "sound" },
            t(if muted { "detail.video.unmute" } else { "detail.video.mute" }),
            None,
            false,
            false,
            p,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.store.update(cx, |store, cx| {
                store.export.muted = !store.export.muted;
                cx.emit(PreviewEvent::Changed);
            });
            cx.notify();
        }))
    }

    fn full_button(&self, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        tool_button("player-full", "expand-line", t("agent.workspace.fullscreen"), None, false, false, p)
            .on_click(cx.listener(|this, _, window, cx| this.preview.update(cx, |preview, cx| preview.toggle_fullscreen(window, cx))))
    }

    /// 跳到播放头之前或之后最近的剪切点（主轨片段的两端）
    fn jump(&mut self, forward: bool, cx: &mut Context<Self>) {
        let (timeline, layout) = self.snapshot(cx);
        let now = self.store.read(cx).editing.playhead;
        let places = timeline.main_track().into_iter().flat_map(|track| &track.items).filter_map(|item| layout.placements.get(&item.key));
        let cuts = places.flat_map(|place| [place.start, place.start + place.length]).chain([0.0, layout.duration]);
        let target = if forward {
            cuts.filter(|time| *time > now + 0.02).min_by(f64::total_cmp)
        } else {
            cuts.filter(|time| *time < now - 0.02).max_by(f64::total_cmp)
        };

        if let Some(time) = target {
            self.store.update(cx, |store, cx| store.seek(time, cx));
        }
    }
}
