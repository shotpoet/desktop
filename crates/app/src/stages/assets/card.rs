//! 资产卡网格：资料卡、新建卡、确认框与提示条

use std::{rc::Rc, time::Instant};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Asset, AssetQuote, MediaSource};

use super::cover::{ImageOptions, asset_image, episode_tags, generating_cover, progress_bar, ring_spinner};
use super::kit::{Kind, alpha, ring};
use super::{AssetsStage, Picker, picker};
use crate::i18n::{t, t_with, translate_server};
use crate::store::{
    AppStore,
    assets::{COVER_FADE, FINISH_HOLD, OpenRequest, Toast, asset_episodes, current_version, pending_version, spendable},
};
use crate::theme::{Palette, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{WindowCallback, compact_credits, icon};

/// 网格列的最小宽度与列间距
const MIN_COLUMN: f32 = 232.0;
const GAP: f32 = 16.0;

/// 资产卡生成状态在这一帧的取值
struct Generation {
    /// 生成中（含请求发起中与刚完成停在 100% 的片刻）
    active: bool,
    /// 占位挂载中（生成中与淡出期间）
    covered: bool,
    progress: f32,
    opacity: f32,
    /// 有可以取消的生成中版本
    pending: bool,
    /// 阶段文案切换中：上一阶段的序号与新文案的显现程度
    phase_fade: Option<(usize, f32)>,
    /// 说明区刚写入：真实信息的显现程度，占位随之淡出
    described_mix: Option<f32>,
}

/// 阶段文案与说明区交叉淡化的时长
const CROSSFADE: std::time::Duration = std::time::Duration::from_millis(300);

fn track(store: &AppStore, asset: &Asset, launching: bool) -> Generation {
    let now = Instant::now();
    let pending = pending_version(asset);
    let key = pending.map(|version| version.key.clone());
    let mut tracks = store.assets.tracks.borrow_mut();
    let track = tracks.entry(asset.key.clone()).or_default();

    if key != track.pending {
        if let Some(old) = track.pending.take() {
            let ready = asset.versions.iter().find(|version| version.key == old).is_some_and(|version| version.status == "ready");

            track.finished_at = ready.then_some(now);
        }

        track.pending = key;
    }

    let finished = track.finished_at.is_some_and(|at| now.duration_since(at) < FINISH_HOLD);
    let active = launching || pending.is_some() || finished;
    let value = if finished { 100.0 } else { pending.map_or(0.0, |version| store.version_progress(version)) };

    if active {
        track.active_until = Some(now + COVER_FADE);
        track.last_progress = value;
    }

    let phase = ((track.last_progress / 25.0).floor() as usize).min(3);

    if phase != track.phase {
        track.phase_from = track.phase;
        track.phase = phase;
        track.phase_at = Some(now);
    }

    let phase_fade = track
        .phase_at
        .map(|at| now.duration_since(at))
        .filter(|elapsed| *elapsed < CROSSFADE)
        .map(|elapsed| (track.phase_from, elapsed.as_secs_f32() / CROSSFADE.as_secs_f32()));
    let described = !asset.description.trim().is_empty() || !asset.tags.is_empty();

    if described != track.described {
        // 第一次渲染时已有内容不播放过渡
        if described && !track.described && track.described_at.is_some() {
            track.described_at = Some(now);
        } else if !described {
            track.described_at = Some(Instant::now() - CROSSFADE);
        }

        track.described = described;
    }

    if track.described_at.is_none() {
        track.described_at = Some(now - CROSSFADE);
    }

    let described_mix = track
        .described_at
        .map(|at| now.duration_since(at))
        .filter(|elapsed| *elapsed < CROSSFADE)
        .map(|elapsed| elapsed.as_secs_f32() / CROSSFADE.as_secs_f32());
    let remaining = track.active_until.map(|until| until.saturating_duration_since(now));
    let covered = active || remaining.is_some_and(|left| !left.is_zero());
    let opacity = if active { 1.0 } else { remaining.map_or(0.0, |left| left.as_secs_f32() / COVER_FADE.as_secs_f32()) };

    Generation {
        active,
        covered,
        progress: if active { value } else { track.last_progress },
        opacity,
        pending: pending.is_some(),
        phase_fade,
        described_mix,
    }
}

impl AssetsStage {
    /// 按宽度自动分列的资料卡网格，最后一格为新建卡
    pub(super) fn grid(&mut self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = (self.grid_width.get() - 32.0).max(MIN_COLUMN);
        let columns = (((width + GAP) / (MIN_COLUMN + GAP)).floor() as usize).max(1);
        let card_width = (width - GAP * (columns - 1) as f32) / columns as f32;
        let store = self.store.clone();
        let this = cx.entity();
        let source = store.read(cx);
        let Some(board) = source.board.as_ref() else { return div().into_any_element() };
        let assets: Vec<Asset> = board.assets.iter().filter(|asset| Kind::of(&asset.kind) == self.kind).cloned().collect();
        let episodes = asset_episodes(board);
        let credits = spendable(board);
        let mut fading = false;
        let mut cards: Vec<AnyElement> = Vec::new();

        for asset in &assets {
            let launching = source.assets.launching.contains(&asset.key);
            let state = track(source, asset, launching);

            fading |= (state.covered && !state.active) || state.described_mix.is_some();

            let quote = source.assets.quotes.as_ref().and_then(|quotes| quotes.get(&asset.key)).cloned();

            cards.push(self.asset_card(
                p,
                source,
                asset,
                quote,
                episodes.get(&asset.key).cloned().unwrap_or_default(),
                credits,
                state,
                launching,
                card_width,
                &this,
            ));
        }

        if source.asset_project().is_some() {
            cards.push(self.new_card(p, source.assets.creating, card_width, &this, source, cx));
        }

        if fading {
            window.request_animation_frame();
        }

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut iter = cards.into_iter().peekable();

        while iter.peek().is_some() {
            let row: Vec<AnyElement> = iter.by_ref().take(columns).collect();

            rows.push(div().h_flex().items_stretch().gap(px(GAP)).children(row).into_any_element());
        }

        div().v_flex().gap(px(GAP)).px_4().pt_4().pb(px(24.)).children(rows).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn asset_card(
        &self,
        p: Palette,
        source: &AppStore,
        asset: &Asset,
        quote: Option<AssetQuote>,
        episodes: Vec<i64>,
        credits: i64,
        state: Generation,
        launching: bool,
        width: f32,
        this: &Entity<Self>,
    ) -> AnyElement {
        let kind = Kind::of(&asset.kind);
        let inner = width - 24.0;
        let version = current_version(asset);
        let key = asset.key.clone();
        let group = SharedString::from(format!("asset-{key}"));
        let cancelling = source.assets.cancelling.contains(&key);
        let reason = quote
            .as_ref()
            .and_then(|quote| quote.error.as_ref().map(|error| translate_server(error)))
            .or_else(|| quote.as_ref().filter(|quote| credits < quote.credits).map(|_| t("agent.assets.notEnoughCredits")));
        let generating = launching || state.pending;
        let disabled = generating || reason.is_some() || quote.is_none();
        let label = t(if version.is_some() { "agent.assets.regenerate" } else { "agent.assets.generate" });
        let described = !asset.description.trim().is_empty() || !asset.tags.is_empty();
        let options = ImageOptions { cover_pending: false, ..Default::default() };
        let image = if version.is_some_and(|version| version.status == "pending") {
            div().into_any_element()
        } else {
            asset_image(source, p, asset, &options)
        };
        let this = this.clone();
        let store = self.store.clone();

        let button = div()
            .id(SharedString::from(format!("generate-{key}")))
            .relative()
            .h(px(32.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(8.))
            .rounded(px(10.))
            .border_1()
            .border_color(if disabled { p.border } else { p.accent })
            .t_body_strong()
            .whitespace_nowrap()
            .text_color(if disabled { p.disabled } else { p.accent })
            .when(!disabled, |button| button.cursor_pointer().wash(alpha(p.accent, 0.08)))
            .child(label)
            .when_some(quote.as_ref().filter(|quote| quote.error.is_none() && quote.credits > 0), |button, quote| {
                button.child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(2.))
                        .t_caption()
                        .child(icon("credit", 12, if disabled { p.disabled } else { p.accent }))
                        .child(compact_credits(quote.credits)),
                )
            })
            .when_some(quote.clone().filter(|_| !disabled), |button, quote| {
                let store = store.clone();
                let asset = key.clone();

                button.on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    store.update(cx, |store, cx| store.asset_generate(&asset, quote.credits, cx));
                })
            })
            .when_some(reason.clone(), |button, reason| button.tooltip(move |window, cx| Tooltip::new(reason.clone()).build(window, cx)));

        let bottom = if state.covered {
            let cancel: Option<WindowCallback> = state.pending.then(|| {
                let store = store.clone();
                let asset = key.clone();

                Rc::new(move |_: &mut Window, cx: &mut App| {
                    cx.stop_propagation();
                    store.update(cx, |store, cx| store.asset_cancel(&asset, false, cx));
                }) as WindowCallback
            });

            div().relative().child(div().opacity(0.0).child(button)).child(
                div().absolute().top_0().left_0().opacity(state.opacity).child(progress_bar(p, inner, state.progress, cancelling, cancel)),
            )
        } else {
            div().child(button)
        };

        let info = || {
            div()
                .v_flex()
                .min_w_0()
                .child(div().h(px(16.)).truncate().t_caption().text_color(p.tertiary).child(asset.tags.join(" • ")))
                .child(
                    div()
                        .mt(px(8.))
                        .h(px(48.))
                        .overflow_hidden()
                        .line_clamp(3)
                        .t_small()
                        .text_color(p.secondary)
                        .child(asset.description.clone()),
                )
                .when(!episodes.is_empty(), |block| block.child(div().mt(px(8.)).child(episode_tags(p, &episodes, false, inner))))
        };
        let placeholder = || {
            div().v_flex().child(div().h(px(16.)).truncate().t_caption().text_color(p.tertiary).child(t(kind.pending_key()))).child(
                div()
                    .mt(px(12.))
                    .v_flex()
                    .gap(px(8.))
                    .child(div().h(px(12.)).rounded_full().bg(p.background))
                    .child(div().h(px(12.)).rounded_full().bg(p.background))
                    .child(div().h(px(12.)).w(relative(1. / 3.)).rounded_full().bg(p.background)),
            )
        };
        let describe = div().relative().mt(px(2.)).v_flex().min_w_0().map(|block| match (described, state.described_mix) {
            (true, Some(mix)) => {
                block.min_h(px(80.)).child(info().opacity(mix)).child(placeholder().absolute().top_0().left_0().w_full().opacity(1.0 - mix))
            }
            (true, None) => block.child(info()),
            (false, _) => block.min_h(px(80.)).child(placeholder()),
        });

        let asking = self.asking.as_deref() == Some(key.as_str());
        let mention = format!("asset:{key}");
        let selected = source.selection.contains(&mention);

        div()
            .id(SharedString::from(format!("card-{key}")))
            .group(group.clone())
            .relative()
            .w(px(width))
            .flex_none()
            .v_flex()
            .p(px(12.))
            .rounded(px(16.))
            .bg(p.surface)
            .shadow(if selected { crate::stages::selection_ring(p) } else { ring(p) })
            .cursor_pointer()
            .hover(|card| if selected { card } else { card.shadow(p.tile()) })
            .on_click({
                let this = this.clone();
                let key = key.clone();

                move |_, window, cx| {
                    this.update(cx, |this, cx| this.open_asset(OpenRequest { key: key.clone(), version: None, edit: false }, window, cx))
                }
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(inner / kind.aspect()))
                    .flex_none()
                    .overflow_hidden()
                    .rounded(px(12.))
                    .bg(p.surface_hover)
                    .shadow(ring(p))
                    .child(image)
                    .when(state.covered, |frame| frame.child(generating_cover(p, kind, state.progress, state.opacity, state.phase_fade)))
                    .when_some(version.filter(|version| version.status != "pending"), |frame, version| {
                        frame.child(
                            div()
                                .absolute()
                                .top(px(8.))
                                .right(px(8.))
                                .h(px(24.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(8.))
                                .bg(p.overlay_image)
                                .t_caption_strong()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(p.on_image)
                                .opacity(if state.active { 0.0 } else { 1.0 })
                                .child(t_with("agent.assets.versionTag", &[("number", version.number.to_string())])),
                        )
                    }),
            )
            .child(
                div()
                    .mt(px(12.))
                    .h_flex()
                    .items_center()
                    .min_w_0()
                    .gap(px(4.))
                    .child(crate::stages::pick(store.clone(), mention, selected, p))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .t_heading()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.primary)
                            .child(asset.name.clone()),
                    ),
            )
            .child(describe)
            .child(div().flex_1().min_h(px(12.)))
            .child(div().pt(px(0.)).child(bottom))
            .child(
                div()
                    .id(SharedString::from(format!("ask-{key}")))
                    .absolute()
                    .top(px(20.))
                    .left(px(20.))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(9.))
                    .bg(p.overlay_image)
                    .cursor_pointer()
                    .opacity(if asking { 1.0 } else { 0.0 })
                    .group_hover(group.clone(), |button| button.opacity(1.0))
                    .child(icon("nav-agent", 16, p.on_image))
                    .tooltip(|window, cx| Tooltip::new(t("agent.workspace.askAgent")).build(window, cx))
                    .on_click({
                        let this = this.clone();
                        let key = key.clone();

                        move |_, window, cx| {
                            cx.stop_propagation();
                            this.update(cx, |this, cx| {
                                this.asking = if this.asking.as_deref() == Some(key.as_str()) { None } else { Some(key.clone()) };
                                if this.asking.is_some() {
                                    let input = this.ask_input(window, cx);
                                    input.update(cx, |input, cx| input.focus(window, cx));
                                }
                                cx.notify();
                            });
                        }
                    }),
            )
            .when(asking, |card| card.child(self.ask_popup(p, &this)))
            .with_animation(
                SharedString::from(format!("fade-{key}")),
                Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                |card, delta| card.opacity(delta),
            )
            .into_any_element()
    }

    /// 新建卡：虚线描边，`新建` 空资产并打开详情窗的 AI 修改，`资源库` 选一张图作为第 1 版
    fn new_card(&self, p: Palette, busy: bool, width: f32, this: &Entity<Self>, source: &AppStore, cx: &App) -> AnyElement {
        let kind = self.kind;
        let label = t(kind.new_key());
        let store = self.store.clone();
        let picking = self.picking == Some(Picker::Library);
        let roles = self.picking == Some(Picker::Characters);
        let available = source.assets.characters.items.iter().any(|role| role.cover().is_some());
        let button = |id: &'static str| {
            div()
                .id(id)
                .h(px(36.))
                .self_start()
                .h_flex()
                .items_center()
                .gap(px(8.))
                .pr(px(12.))
                .pl(px(8.))
                .rounded(px(12.))
                .t_body()
                .text_color(p.primary)
                .opacity(if busy { 0.5 } else { 1.0 })
                .when(!busy, |button| button.cursor_pointer().wash(p.alpha1))
        };

        div()
            .relative()
            .w(px(width))
            .flex_none()
            .min_h(px(348.))
            .v_flex()
            .p(px(8.))
            .rounded(px(16.))
            .border_1()
            .border_dashed()
            .border_color(p.border)
            .bg(p.background)
            .child(div().px(px(8.)).pt(px(8.)).pb(px(16.)).t_caption().text_color(p.tertiary).child(label.clone()))
            .child(button("new-asset").child(icon("plus", 20, p.primary)).child(label).on_click(move |_, _, cx| {
                if !busy {
                    store.update(cx, |store, cx| store.asset_create(kind.id(), None, cx));
                }
            }))
            .child(
                div()
                    .relative()
                    .child(
                        button("new-from-library")
                            .when(picking, |button| button.bg(p.alpha1))
                            .child(icon("store", 20, p.primary))
                            .child(t("agent.assets.library"))
                            .on_click({
                                let this = this.clone();

                                move |_, window, cx| {
                                    this.update(cx, |this, cx| {
                                        if !busy && !this.recently_dismissed() {
                                            this.picking = Some(Picker::Library);
                                            window.focus(&this.focus, cx);
                                            this.store.update(cx, |store, cx| store.load_library(cx));
                                            cx.notify();
                                        }
                                    })
                                }
                            }),
                    )
                    .when(picking, |wrapper| {
                        let this = this.clone();
                        let outside = this.clone();

                        wrapper.child(picker::picker(
                            p,
                            &self.store,
                            cx,
                            false,
                            move |_, _, cx| outside.update(cx, |this, cx| this.dismiss(cx)),
                            move |image, _, cx| {
                                let source = MediaSource::Library(image.id.clone());

                                this.update(cx, |this, cx| {
                                    if this.picking.take() != Some(Picker::Library) || this.kind != kind {
                                        return;
                                    }
                                    this.store.update(cx, |store, cx| store.asset_create(kind.id(), Some(source), cx));
                                    cx.notify();
                                });
                            },
                        ))
                    }),
            )
            .when(kind == Kind::Character && (available || roles), |card| {
                let open = this.clone();
                let close = this.clone();
                let select = this.clone();
                card.child(
                    div()
                        .relative()
                        .child(
                            button("new-from-characters")
                                .when(roles, |button| button.bg(p.alpha1))
                                .child(icon("asset-character", 20, p.primary))
                                .child(t("canvasLibrary.title"))
                                .on_click(move |_, window, cx| {
                                    open.update(cx, |this, cx| {
                                        if !busy && !this.recently_dismissed() {
                                            this.picking = Some(Picker::Characters);
                                            window.focus(&this.focus, cx);
                                            this.store.update(cx, |store, cx| store.open_characters(false, cx));
                                            cx.notify();
                                        }
                                    })
                                }),
                        )
                        .when(roles, |wrapper| {
                            wrapper.child(picker::characters(
                                p,
                                &self.store,
                                cx,
                                None,
                                move |_, _, cx| close.update(cx, |this, cx| this.dismiss(cx)),
                                move |role, _, cx| {
                                    select.update(cx, |this, cx| {
                                        if this.picking.take() != Some(Picker::Characters) || this.kind != Kind::Character {
                                            return;
                                        }
                                        if let Some(key) = role {
                                            this.store.update(cx, |store, cx| store.import_character(&key, cx));
                                        }
                                        cx.notify();
                                    })
                                },
                            ))
                        }),
                )
            })
            .when(busy, |card| card.child(div().absolute().top(px(12.)).right(px(12.)).child(ring_spinner(p, 20.0, 1.0))))
            .with_animation(
                SharedString::from(format!("fade-new-{}", kind.id())),
                Animation::new(std::time::Duration::from_millis(220)).with_easing(crate::ui::motion::cubic_out),
                |card, delta| card.opacity(delta),
            )
            .into_any_element()
    }

    /// 取消已发出请求的生成时的确认框
    pub(super) fn confirm_cancel(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.clone();
        let key = self.store.read(cx).assets.confirm_cancel.clone().unwrap_or_default();
        let close = {
            let store = store.clone();

            move |cx: &mut App| {
                store.update(cx, |store, cx| {
                    store.assets.confirm_cancel = None;
                    cx.notify();
                })
            }
        };

        super::kit::confirm(
            p,
            t("agent.assets.cancelStartedTitle"),
            t("agent.assets.cancelStartedText"),
            t("agent.assets.cancelGeneration"),
            true,
            {
                let store = store.clone();
                let close = close.clone();

                move |cx| {
                    close(cx);
                    store.update(cx, |store, cx| store.asset_cancel(&key, true, cx));
                }
            },
            close,
        )
    }

    /// 提示条：窗口底部居中，`surface` 底、弹层阴影，成功带勾选图标
    pub(super) fn toast_view(&self, p: Palette, toast: Toast) -> impl IntoElement {
        div().absolute().bottom(px(16.)).left_0().w_full().flex().justify_center().child(
            div()
                .min_h(px(40.))
                .max_w(px(720.))
                .px_4()
                .py(px(10.))
                .h_flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(12.))
                .bg(p.surface)
                .shadow(p.popover())
                .t_body()
                .text_color(p.primary)
                .when(toast.success, |bar| bar.child(icon("check", 16, p.success)))
                .child(toast.text),
        )
    }

    /// 「问 Agent」弹层：宽 360 的输入框，发出后关闭
    fn ask_popup(&self, p: Palette, this: &Entity<Self>) -> impl IntoElement {
        let this = this.clone();
        let outside = this.clone();
        let input = self.ask_input.clone().expect("the ask input exists while asking");

        deferred(
            div()
                .absolute()
                .top(px(56.))
                .left(px(20.))
                .w(px(360.))
                .on_mouse_down_out(move |_, _, cx| outside.update(cx, |this, cx| this.dismiss(cx)))
                .child(super::kit::composer(p, &input, move |window, cx| this.update(cx, |this, cx| this.send_ask(window, cx)))),
        )
        .with_priority(5)
    }
}
