//! 卡头：标题、同步按钮、生成范围、段落设置锁定、视频模型、画幅与分辨率和全部生成

use std::collections::HashMap;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Episode, ProjectPatch, SegmentQuote, Shot};
use shotpoet_core::api::models::Model;

use super::kit::{MenuRow, Tip, credit_button, dropdown, menu_group, menu_separator, popup_box};
use super::logic::*;
use super::{MenuId, StoryboardStage};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

/// 卡头与面板上的下拉胶囊：无底色，悬停与展开时 `alpha1` 底
pub fn pill(id: impl Into<ElementId>, open: bool, p: Palette) -> Stateful<Div> {
    div().id(id).h_flex().flex_none().items_center().rounded_full().t_body().cursor_pointer().text_color(p.primary).when(open, |el| el.bg(p.alpha1)).hover(|el| el.bg(p.alpha1))
}

/// 模型图标：厂商图标读到前与没有图标时为首字
pub fn model_icon(model: &Model, p: Palette) -> impl IntoElement {
    let initial = model.name.chars().next().map(|c| c.to_string()).unwrap_or_default();

    div().w(px(20.)).h(px(20.)).flex_none().flex().items_center().justify_center().rounded(px(6.)).bg(p.surface_hover).t_caption_strong().text_color(p.secondary).child(initial)
}

impl StoryboardStage {
    pub(super) fn action(&self, cx: &mut Context<Self>, f: impl Fn(&mut Self, &mut Context<Self>) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();

        move |_, cx| {
            let _ = this.update(cx, |this, cx| f(this, cx));
        }
    }

    pub(super) fn render_header(&mut self, episodes: &[Episode], _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let (project, shots, models, quotes, launching, messages, credits, syncing) = {
            let store = self.store.read(cx);
            let Some(board) = store.board.as_ref() else {
                return div().h(px(52.)).into_any_element();
            };
            let credits = board.member_left.map_or(board.credits, |left| left.min(board.credits));

            (board.project.clone(), board.shots.clone(), store.storyboard.models.clone(), store.storyboard.quotes.clone(), store.storyboard.launching.clone(), store.messages.clone(), credits, store.storyboard.syncing)
        };
        let scope = if episodes.iter().any(|episode| episode.key == self.scope) { self.scope.clone() } else { "all".to_owned() };
        let auto = is_auto_model(&project.video_model);
        let model = if auto { None } else { models.iter().find(|item| item.id == project.video_model) };
        let (ratios, resolutions) = segment_options(&models, &project.video_model);

        // 全部生成：范围内还没有视频版本（或最近一次失败）且能报价的段落；不知道报价时照常发起，由服务端校验
        let in_scope: Vec<&Shot> = shots.iter().filter(|shot| shot.status != "skipped" && if scope == "all" { episodes.iter().any(|episode| episode.key == shot.episode) } else { shot.episode == scope }).collect();
        let states: Vec<(&Shot, VideoState)> = in_scope.iter().map(|shot| (*shot, video_state(shot, &messages))).collect();
        let busy = states.iter().any(|(shot, state)| matches!(state, VideoState::Generating) || launching.contains(&shot.key));
        let pending: Vec<&Shot> = states
            .iter()
            .filter(|(shot, state)| {
                let quote = quotes.as_ref().and_then(|list| list.get(&shot.key));

                matches!(state, VideoState::Empty | VideoState::Failed(_)) && (quotes.is_none() || quote.is_some_and(|quote| quote.error.as_deref().is_none_or(str::is_empty)))
            })
            .map(|(shot, _)| *shot)
            .collect();
        let total: i64 = pending.iter().map(|shot| quotes.as_ref().and_then(|list| list.get(&shot.key)).map_or(0, |quote| quote.credits)).sum();
        let short = quotes.is_some() && total > credits;
        let disabled = pending.is_empty() || busy || short;
        let keys: Vec<String> = pending.iter().map(|shot| shot.key.clone()).collect();

        let scope_label = match episodes.iter().find(|episode| episode.key == scope) {
            Some(episode) => episode_tag(episode.number),
            None => t("agent.storyboard.allEpisodes"),
        };

        let scope_pill = div()
            .relative()
            .flex_none()
            .child(
                pill("scope-pill", self.menu == Some(MenuId::Scope), p)
                    .h(px(36.))
                    .pl(px(12.))
                    .pr(px(8.))
                    .gap(px(4.))
                    .tip(t("agent.storyboard.scope"), p)
                    .child(div().max_w(px(160.)).truncate().child(scope_label))
                    .child(icon("chevron-down", 16, p.secondary))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(MenuId::Scope, cx))),
            )
            .when(self.menu == Some(MenuId::Scope), |el| {
                let mut rows: Vec<AnyElement> = vec![MenuRow::new("scope-all", t("agent.storyboard.allEpisodes")).checked(scope == "all").on_select(self.action(cx, |this, cx| {
                    this.scope = "all".to_owned();
                    this.close_menu(cx);
                })).render(p).into_any_element()];

                if !episodes.is_empty() {
                    rows.push(menu_separator(p).into_any_element());
                }

                for episode in episodes {
                    let key = episode.key.clone();
                    let label = if episode.title.is_empty() { episode_tag(episode.number) } else { format!("{} · {}", episode_tag(episode.number), episode.title) };

                    rows.push(
                        MenuRow::new(SharedString::from(format!("scope-{}", episode.key)), label)
                            .checked(scope == episode.key)
                            .on_select(self.action(cx, move |this, cx| {
                                this.scope = key.clone();
                                this.close_menu(cx);
                            }))
                            .render(p)
                            .into_any_element(),
                    );
                }

                let close = self.action(cx, |this, cx| this.close_menu(cx));

                el.child(dropdown(false, true, 36., close, popup_box(p).w(px(256.)).max_h(px(400.)).overflow_hidden().children(rows)))
            });

        let locked = project.segment_locked;
        let lock = div()
            .id("lock-button")
            .w(px(36.))
            .h(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .cursor_pointer()
            .hover(|el| el.bg(p.alpha1))
            .tip(t(if locked { "agent.storyboard.locked" } else { "agent.storyboard.unlocked" }), p)
            .child(icon(if locked { "lock" } else { "unlock" }, 20, p.secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store.update(cx, |store, cx| store.save_video_settings(ProjectPatch { segment_locked: Some(!locked), ..Default::default() }, cx));
            }));

        let model_pill = div()
            .relative()
            .flex_none()
            .child(
                pill("model-pill", self.menu == Some(MenuId::Model), p)
                    .h(px(36.))
                    .pl(px(8.))
                    .pr(px(12.))
                    .gap(px(6.))
                    .tip(t("agent.storyboard.model"), p)
                    .child(match model {
                        Some(model) => model_icon(model, p).into_any_element(),
                        None => icon("sliders", 20, p.primary).into_any_element(),
                    })
                    .child(div().max_w(px(160.)).truncate().child(model.map_or_else(|| t("agent.storyboard.auto"), |model| model.name.clone())))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(MenuId::Model, cx))),
            )
            .when(self.menu == Some(MenuId::Model), |el| {
                let current = if auto { AUTO_MODEL.to_owned() } else { project.video_model.clone() };
                let mut rows: Vec<AnyElement> = vec![
                    MenuRow::new("model-auto", t("agent.storyboard.auto")).leading(icon("sliders", 20, p.primary)).checked(current == AUTO_MODEL).on_select(self.model_choice(AUTO_MODEL.to_owned(), cx)).render(p).into_any_element(),
                    menu_separator(p).into_any_element(),
                ];

                for item in segment_models(&models) {
                    rows.push(
                        MenuRow::new(SharedString::from(format!("model-{}", item.id)), item.name.clone())
                            .leading(model_icon(item, p))
                            .checked(current == item.id)
                            .on_select(self.model_choice(item.id.clone(), cx))
                            .render(p)
                            .into_any_element(),
                    );
                }

                let close = self.action(cx, |this, cx| this.close_menu(cx));

                el.child(dropdown(false, true, 36., close, popup_box(p).w(px(288.)).max_h(px(440.)).overflow_hidden().children(rows)))
            });

        let params_pill = div()
            .relative()
            .flex_none()
            .child(
                pill("params-pill", self.menu == Some(MenuId::Params), p)
                    .h(px(36.))
                    .pl(px(8.))
                    .pr(px(12.))
                    .gap(px(6.))
                    .tip(t("agent.storyboard.settings"), p)
                    .child(icon("sliders", 20, p.primary))
                    .child(div().child(project.ratio.clone()))
                    .child(div().text_color(p.tertiary).child("·"))
                    .child(div().child(project.resolution.clone()))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(MenuId::Params, cx))),
            )
            .when(self.menu == Some(MenuId::Params), |el| {
                let mut rows: Vec<AnyElement> = vec![menu_group(t("agent.storyboard.ratio"), p).into_any_element()];

                for ratio in &ratios {
                    let value = ratio.clone();

                    rows.push(
                        MenuRow::new(SharedString::from(format!("ratio-{ratio}")), ratio.clone())
                            .checked(&project.ratio == ratio)
                            .on_select(self.action(cx, move |this, cx| {
                                this.store.update(cx, |store, cx| store.save_video_settings(ProjectPatch { ratio: Some(value.clone()), ..Default::default() }, cx));
                            }))
                            .render(p)
                            .into_any_element(),
                    );
                }

                rows.push(menu_separator(p).into_any_element());
                rows.push(menu_group(t("agent.storyboard.resolution"), p).into_any_element());

                for resolution in &resolutions {
                    let value = resolution.clone();

                    rows.push(
                        MenuRow::new(SharedString::from(format!("resolution-{resolution}")), resolution.clone())
                            .checked(&project.resolution == resolution)
                            .on_select(self.action(cx, move |this, cx| {
                                this.store.update(cx, |store, cx| store.save_video_settings(ProjectPatch { resolution: Some(value.clone()), ..Default::default() }, cx));
                            }))
                            .render(p)
                            .into_any_element(),
                    );
                }

                let close = self.action(cx, |this, cx| this.close_menu(cx));

                el.child(dropdown(false, true, 36., close, popup_box(p).w(px(224.)).max_h(px(480.)).overflow_hidden().children(rows)))
            });

        let generate = {
            let label = t_with("agent.storyboard.generateAll", &[("count", pending.len().to_string())]);
            let button = credit_button("generate-all", label, quotes.as_ref().map(|_| total), true, disabled, p);
            let button = if disabled {
                button.on_click(|_, _, _| {})
            } else {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    let keys = keys.clone();

                    this.store.update(cx, |store, cx| store.generate_segments(keys, total, cx));
                }))
            };

            if short && !busy { div().id("generate-all-tip").flex_none().tip(t("agent.storyboard.notEnoughCredits"), p).child(button).into_any_element() } else { button.into_any_element() }
        };

        let sync = project.storyboard_stale.then(|| {
            div()
                .id("sync-button")
                .relative()
                .w(px(36.))
                .h(px(36.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .opacity(if syncing { 0.4 } else { 1. })
                .hover(|el| el.bg(p.alpha1))
                .tip(t("agent.storyboard.sync"), p)
                .child(icon("sync", 16, p.tertiary))
                .child(div().absolute().top(px(8.)).right(px(8.)).w(px(6.)).h(px(6.)).rounded_full().bg(p.warning))
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.store.read(cx).storyboard.syncing {
                        this.store.update(cx, |store, cx| store.sync_storyboard(cx));
                    }
                }))
        });

        let _ = HashMap::<String, SegmentQuote>::new();

        div()
            .h(px(52.))
            .flex_none()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .pl(px(16.))
            .pr(px(8.))
            .child(icon("agent-storyboard", 20, p.primary))
            .child(div().min_w_0().truncate().t_body_strong().text_color(p.primary).child(t("agent.storyboard.title")))
            .children(sync)
            .child(
                div()
                    .ml_auto()
                    .flex_none()
                    .min_w_0()
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(scope_pill)
                    .child(lock)
                    .child(model_pill)
                    .child(params_pill)
                    .child(generate),
            )
            .into_any_element()
    }

    /// 选定项目的视频模型：当前比例或分辨率新模型用不了的，一并换成最接近的可选值
    fn model_choice(&self, value: String, cx: &mut Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        self.action(cx, move |this, cx| {
            this.close_menu(cx);

            let (project, models) = {
                let store = this.store.read(cx);
                let Some(board) = store.board.as_ref() else { return };

                (board.project.clone(), store.storyboard.models.clone())
            };

            if value == if is_auto_model(&project.video_model) { AUTO_MODEL } else { project.video_model.as_str() } {
                return;
            }

            let (ratios, resolutions) = segment_options(&models, &value);
            let mut patch = ProjectPatch { video_model: Some(value.clone()), ..Default::default() };

            if !ratios.is_empty() && !ratios.contains(&project.ratio) {
                patch.ratio = Some(pick_ratio(&ratios, &project.ratio));
            }

            if !resolutions.is_empty() && !resolutions.contains(&project.resolution) {
                patch.resolution = Some(nearest_resolution(&resolutions, &project.resolution));
            }

            this.store.update(cx, |store, cx| store.save_video_settings(patch, cx));
        })
    }
}
