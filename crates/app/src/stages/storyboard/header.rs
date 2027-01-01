//! 卡头：标题、同步按钮、生成范围、段落设置锁定、视频模型、画幅与分辨率和全部生成

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Episode, ProjectPatch, Shot};

use super::kit::{MenuRow, Tip, credit_button, dropdown, menu_group, menu_separator, popup_box, quote_hint};
use super::logic::*;
use super::{MenuId, StoryboardStage};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::model_icon::model_icon;

#[derive(Default)]
pub(super) struct Header {
    pub sync: Option<AnyElement>,
    pub actions: Vec<AnyElement>,
    pub settings_row: Option<AnyElement>,
}

/// 卡头与面板上的下拉按钮：圆角 10、无底色，悬停与展开时 `alpha1` 底
pub fn pill(id: impl Into<ElementId>, open: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h_flex()
        .flex_none()
        .items_center()
        .rounded(px(10.))
        .t_body()
        .cursor_pointer()
        .text_color(p.primary)
        .when(open, |el| el.bg(p.alpha1))
        .hover(|el| el.bg(p.alpha1))
}

impl StoryboardStage {
    pub(super) fn action(
        &self,
        cx: &Context<Self>,
        f: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();

        move |_, cx| {
            let _ = this.update(cx, |this, cx| f(this, cx));
        }
    }

    /// 卡头的内容：标题右侧紧挨的同步按钮与右侧的操作
    pub(super) fn render_header(&mut self, episodes: &[Episode], cx: &mut Context<Self>) -> Header {
        let p = cx.theme();
        let handle = self.store.clone();
        let store = handle.read(cx);
        let Some(board) = store.board.as_ref() else {
            return Header::default();
        };
        let project = board.project.clone();
        let shots = &board.shots;
        let models = &store.storyboard.models;
        let quotes = store.storyboard.quotes.as_ref();
        let launching = &store.storyboard.launching;
        let index = VideoIndex::build(&store.messages);
        let syncing = store.storyboard.syncing;
        let images = store.images.clone();
        let scope = if episodes.iter().any(|episode| episode.key == self.scope) { self.scope.clone() } else { "all".to_owned() };
        let auto = is_auto_model(&project.video_model);
        let model = if auto { None } else { models.iter().find(|item| item.id == project.video_model) };
        let (ratios, resolutions) = segment_options(models, &project.video_model);
        let width = f32::from(self.body.size().width);
        let split = width < 520.;
        let narrow = width < 400.;
        let generate_limit = (width
            - if narrow {
                104.
            } else if split {
                180.
            } else {
                364.
            })
        .clamp(112., 224.);
        let settings_width = if split { width - 24. } else { width - 208. - generate_limit };
        let compact = narrow || settings_width < 336.;
        let text_limit = ((settings_width - 180.) / 3.).clamp(0., 160.);
        let scope_limit = if narrow {
            (settings_width - generate_limit - 92.).max(0.)
        } else if compact {
            (settings_width - 160.).clamp(0., 160.)
        } else {
            text_limit
        };
        let model_name = model.map_or_else(|| t("agent.storyboard.auto"), |model| model.name.clone());
        let params = format!("{} · {}", project.ratio, project.resolution);

        let in_scope: Vec<&Shot> = shots
            .iter()
            .filter(|shot| {
                shot.status != "skipped"
                    && if scope == "all" { episodes.iter().any(|episode| episode.key == shot.episode) } else { shot.episode == scope }
            })
            .collect();
        let busy = in_scope.iter().any(|shot| {
            matches!(video_state(shot, &index), VideoState::Generating)
                || launching.contains(&shot.key)
                || store.storyboard.adopting.contains(&shot.key)
                || store.storyboard.uploading.contains(&shot.key)
                || self.blocks.get(&shot.key).is_some_and(|block| block.read(cx).prompt.unsaved.is_some())
        });
        let (keys, total) = pending_generation(&in_scope, &index, quotes);
        let pending_count = keys.len();
        let short = quotes.and_then(|_| credit_short(board, total));
        let disabled = pending_count == 0 || busy || short.is_some();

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
                    .when(self.menu != Some(MenuId::Scope), |el| el.tip(format!("{} · {}", t("agent.storyboard.scope"), scope_label), p))
                    .map(|el| {
                        if scope_limit < 42. {
                            el.w(px(36.)).justify_center().child(icon("layers", 20, p.primary))
                        } else {
                            el.pl(px(12.))
                                .pr(px(8.))
                                .gap(px(4.))
                                .child(div().max_w(px(scope_limit)).truncate().child(scope_label.clone()))
                                .child(icon("chevron-down", 16, p.secondary))
                        }
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(MenuId::Scope, cx))),
            )
            .when(self.menu == Some(MenuId::Scope), |el| {
                let mut rows: Vec<AnyElement> = vec![
                    MenuRow::new("scope-all", t("agent.storyboard.allEpisodes"))
                        .checked(scope == "all")
                        .on_select(self.action(cx, |this, cx| {
                            this.scope = "all".to_owned();
                            this.close_menu(cx);
                        }))
                        .render(p)
                        .into_any_element(),
                ];

                if !episodes.is_empty() {
                    rows.push(menu_separator(p).into_any_element());
                }

                for episode in episodes {
                    let key = episode.key.clone();
                    let label = if episode.title.is_empty() {
                        episode_tag(episode.number)
                    } else {
                        format!("{} · {}", episode_tag(episode.number), episode.title)
                    };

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

                el.child(dropdown(
                    false,
                    true,
                    36.,
                    close,
                    popup_box(p).id("scope-list").w(px(256.)).max_h(px(400.)).overflow_y_scroll().children(rows),
                ))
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
            .rounded(px(10.))
            .cursor_pointer()
            .hover(|el| el.bg(p.alpha1))
            .tip(t(if locked { "agent.storyboard.locked" } else { "agent.storyboard.unlocked" }), p)
            .child(icon(if locked { "lock" } else { "unlock" }, 20, p.secondary))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store.update(cx, |store, cx| {
                    store.save_video_settings(ProjectPatch { segment_locked: Some(!locked), ..Default::default() }, cx)
                });
            }));

        let model_pill = div()
            .relative()
            .flex_none()
            .child(
                pill("model-pill", self.menu == Some(MenuId::Model), p)
                    .h(px(36.))
                    .when(compact, |el| el.w(px(36.)).justify_center())
                    .when(self.menu != Some(MenuId::Model), |el| el.tip(format!("{} · {}", t("agent.storyboard.model"), model_name), p))
                    .child(match model {
                        Some(model) if !compact => model_icon(model, &images, p),
                        _ => icon("cube", 20, p.primary).into_any_element(),
                    })
                    .when(!compact, |el| {
                        el.pl(px(8.)).pr(px(12.)).gap(px(6.)).child(div().max_w(px(text_limit)).truncate().child(model_name))
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(MenuId::Model, cx))),
            )
            .when(self.menu == Some(MenuId::Model), |el| {
                let current = if auto { AUTO_MODEL.to_owned() } else { project.video_model.clone() };
                let mut rows: Vec<AnyElement> = vec![
                    MenuRow::new("model-auto", t("agent.storyboard.auto"))
                        .leading(icon("sliders", 20, p.primary))
                        .checked(current == AUTO_MODEL)
                        .on_select(self.model_choice(AUTO_MODEL.to_owned(), cx))
                        .render(p)
                        .into_any_element(),
                    menu_separator(p).into_any_element(),
                ];

                for item in segment_models(models) {
                    rows.push(
                        MenuRow::new(SharedString::from(format!("model-{}", item.id)), item.name.clone())
                            .leading(model_icon(item, &images, p))
                            .checked(current == item.id)
                            .on_select(self.model_choice(item.id.clone(), cx))
                            .render(p)
                            .into_any_element(),
                    );
                }

                let close = self.action(cx, |this, cx| this.close_menu(cx));

                el.child(dropdown(
                    false,
                    true,
                    36.,
                    close,
                    popup_box(p).id("model-list").w(px(288.)).max_h(px(440.)).overflow_y_scroll().children(rows),
                ))
            });

        let params_pill = div()
            .relative()
            .flex_none()
            .child(
                pill("params-pill", self.menu == Some(MenuId::Params), p)
                    .h(px(36.))
                    .when(compact, |el| el.w(px(36.)).justify_center())
                    .when(self.menu != Some(MenuId::Params), |el| el.tip(format!("{} · {}", t("agent.storyboard.settings"), params), p))
                    .child(icon("sliders", 20, p.primary))
                    .when(!compact, |el| el.pl(px(8.)).pr(px(12.)).gap(px(6.)).child(div().max_w(px(text_limit)).truncate().child(params)))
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
                                this.store.update(cx, |store, cx| {
                                    store.save_video_settings(ProjectPatch { ratio: Some(value.clone()), ..Default::default() }, cx)
                                });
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
                                this.store.update(cx, |store, cx| {
                                    store.save_video_settings(ProjectPatch { resolution: Some(value.clone()), ..Default::default() }, cx)
                                });
                            }))
                            .render(p)
                            .into_any_element(),
                    );
                }

                let close = self.action(cx, |this, cx| this.close_menu(cx));

                el.child(dropdown(
                    false,
                    true,
                    36.,
                    close,
                    popup_box(p).id("params-list").w(px(224.)).max_h(px(480.)).overflow_y_scroll().children(rows),
                ))
            });

        let generate = if store.storyboard.quote_failed {
            super::kit::retry_quote(self.store.clone(), true, generate_limit, p)
        } else {
            let label = t_with("agent.storyboard.generateAll", &[("count", pending_count.to_string())]);
            let cost = quotes.map(|_| total);
            let hint = quote_hint(format!("{label} · {scope_label}"), cost);
            let button = credit_button("generate-all", label, cost, true, disabled, generate_limit, p);
            let button = if disabled {
                button.on_click(|_, _, _| {})
            } else {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    let keys = keys.clone();

                    this.store.update(cx, |store, cx| store.generate_segments(keys, total, cx));
                }))
            };

            if let Some(reason) = short.filter(|_| !busy) {
                button.tooltip(crate::ui::tooltip::detail(hint, t(reason))).into_any_element()
            } else {
                button.tip(hint, p).into_any_element()
            }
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
                .rounded(px(10.))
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

        let mut header = Header { sync: sync.map(IntoElement::into_any_element), ..Default::default() };
        let settings = div().flex_none().min_w_0().h_flex().items_center().gap(px(4.)).child(scope_pill).child(lock);
        if narrow {
            header.actions = vec![model_pill.into_any_element(), params_pill.into_any_element()];
            header.settings_row = Some(settings.h(px(44.)).px(px(12.)).child(div().ml_auto().child(generate)).into_any_element());
            return header;
        }

        let settings = settings.child(model_pill).child(params_pill);
        if split {
            header.settings_row = Some(settings.h(px(44.)).px(px(12.)).justify_between().into_any_element());
        } else {
            header.actions.push(settings.into_any_element());
        }
        header.actions.push(generate);
        header
    }

    /// 选定项目的视频模型：当前比例或分辨率新模型用不了的，一并换成最接近的可选值
    fn model_choice(&self, value: String, cx: &Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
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
