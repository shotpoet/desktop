//! 确认框、项目设置与偏好对话框；对话框是独立的视图，关闭时发出 `DismissEvent`

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::Preference;

use super::nav;
use super::widgets::date_medium;
use crate::editors::{Settings, Tool};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{
    button,
    dialog::{leave_in, modal},
    icon,
    segmented::segmented_grid,
    switch::switch,
};

/// 对话框面板：圆角、`surface` 底、对话框阴影，宽度在窗口较小时四周各留 16
fn panel(window: &Window, p: Palette, width: f32, radius: f32, pad: f32) -> Div {
    div()
        .v_flex()
        .w(px(width.min(f32::from(window.viewport_size().width) - 32.)))
        .max_h(window.viewport_size().height - px(32.))
        .overflow_hidden()
        .rounded(px(radius))
        .bg(p.surface)
        .text_color(p.primary)
        .shadow(p.dialog())
        .p(px(pad))
}

// 项目设置 ---------------------------------------------------------------------------------------------------------

const RESOLUTION_ORDER: [&str; 8] = ["480p", "540p", "720p", "768p", "1080p", "1440p", "2K", "4K"];

/// 视频模型开放的比例与分辨率的并集：比例从宽到窄（不含 `auto`），分辨率按档位从低到高
fn video_options(store: &AppStore) -> (Vec<String>, Vec<String>) {
    use shotpoet_core::api::models::Kind;

    let mut ratios: Vec<String> = Vec::new();
    let mut resolutions: Vec<String> = Vec::new();

    for model in store.start.models.iter().filter(|model| model.kind == Kind::Video) {
        for capabilities in std::iter::once(&model.capabilities).chain(model.capabilities_by_input.values()) {
            for ratio in &capabilities.ratios {
                if ratio != "auto" && !ratios.contains(ratio) {
                    ratios.push(ratio.clone());
                }
            }
            for resolution in &capabilities.resolutions {
                if !resolutions.contains(resolution) {
                    resolutions.push(resolution.clone());
                }
            }
        }
    }

    let value = |ratio: &String| {
        let mut parts = ratio.split(':').filter_map(|part| part.parse::<f32>().ok());
        match (parts.next(), parts.next()) {
            (Some(w), Some(h)) if w > 0. && h > 0. => w / h,
            _ => 1.,
        }
    };
    ratios.sort_by(|a, b| value(b).partial_cmp(&value(a)).unwrap_or(std::cmp::Ordering::Equal));
    resolutions.sort_by_key(|item| RESOLUTION_ORDER.iter().position(|name| name == item).unwrap_or(usize::MAX));

    (ratios, resolutions)
}

pub struct SettingsDialog {
    store: Entity<AppStore>,
    /// 给出时为这一集的设置：（集标识，集号）
    episode: Option<(String, i64)>,
    ratio: String,
    resolution: String,
    own_channel: bool,
    editor: Option<Tool>,
    initial: (String, String, bool),
    ratios: Vec<String>,
    resolutions: Vec<String>,
    saving: bool,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for SettingsDialog {}

impl SettingsDialog {
    pub fn new(store: Entity<AppStore>, episode: Option<(String, i64)>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (mut ratios, mut resolutions, initial) = {
            let source = store.read(cx);
            let (ratios, resolutions) = video_options(source);
            let project = source.current_project().cloned().unwrap_or_default();
            let (ratio, resolution) = match episode
                .as_ref()
                .and_then(|(key, _)| source.board.as_ref().and_then(|board| board.episodes.iter().find(|item| &item.key == key)))
            {
                Some(item) => (
                    item.ratio.clone().filter(|value| !value.is_empty()).unwrap_or(project.ratio.clone()),
                    item.resolution.clone().filter(|value| !value.is_empty()).unwrap_or(project.resolution.clone()),
                ),
                None => (project.ratio.clone(), project.resolution.clone()),
            };

            (ratios, resolutions, (ratio, resolution, project.own_channel))
        };

        // 当前的值不在开放的选项里时照常列出
        if !ratios.contains(&initial.0) {
            ratios.push(initial.0.clone());
        }
        if !resolutions.contains(&initial.1) {
            resolutions.push(initial.1.clone());
        }

        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        store.update(cx, |store, cx| store.load_start(cx));

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self {
            store,
            episode,
            ratio: initial.0.clone(),
            resolution: initial.1.clone(),
            own_channel: initial.2,
            editor: None,
            initial,
            ratios,
            resolutions,
            saving: false,
            focus,
        }
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }

        let editor = self.editor;
        let apply_editor = move |cx: &mut App| editor.is_none_or(|tool| Settings { tool }.apply(cx));

        if self.ratio == self.initial.0 && self.resolution == self.initial.1 && self.own_channel == self.initial.2 {
            if apply_editor(cx) {
                cx.emit(DismissEvent);
            }
            return;
        }

        self.saving = true;
        let entity = cx.entity();
        let done = move |ok: bool, cx: &mut App| {
            entity.update(cx, |this, cx| {
                this.saving = false;
                if ok && apply_editor(cx) {
                    cx.emit(DismissEvent);
                }
                cx.notify();
            });
        };
        let (ratio, resolution, own) = (self.ratio.clone(), self.resolution.clone(), self.own_channel);

        match self.episode.clone() {
            Some((key, _)) => self.store.update(cx, |store, cx| store.save_episode_settings(&key, ratio, resolution, done, cx)),
            None => self
                .store
                .update(cx, |store, cx| store.save_project_settings(ratio, resolution, (own != self.initial.2).then_some(own), done, cx)),
        }
        cx.notify();
    }
}

impl Render for SettingsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let entity = cx.entity();
        let has_channels = self.store.read(cx).start.own_channels;
        let options = |items: &[String]| items.iter().map(|value| (value.clone(), SharedString::from(value.clone()))).collect::<Vec<_>>();
        let (ratios, resolutions) = (options(&self.ratios), options(&self.resolutions));
        let title = match &self.episode {
            Some((_, number)) => t_with("agent.storyboard.episodeSettingsTitle", &[("episode", format!("EP {number:02}"))]),
            None => t("agent.workspace.settingsTitle"),
        };
        let (set_ratio, set_resolution, set_own, cancel, save) =
            (entity.clone(), entity.clone(), entity.clone(), entity.clone(), entity.clone());

        let content = div()
            .id("settings")
            .track_focus(&self.focus)
            .min_h_0()
            .overflow_y_scroll()
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(DismissEvent);
                }
            }))
            .v_flex()
            .child(div().t_title().child(title))
            .child(div().mt(px(24.)).mb(px(8.)).t_body_strong().child(t("agent.workspace.ratio")))
            .child(segmented_grid("settings-ratio", ratios, &[], &self.ratio.clone(), self.ratios.len().min(5), cx, move |value, _, cx| {
                set_ratio.update(cx, |this, cx| {
                    this.ratio = value;
                    cx.notify();
                })
            }))
            .child(div().mt(px(24.)).mb(px(8.)).t_body_strong().child(t("agent.workspace.resolution")))
            .child(segmented_grid(
                "settings-resolution",
                resolutions,
                &[],
                &self.resolution.clone(),
                self.resolutions.len().min(5),
                cx,
                move |value, _, cx| {
                    set_resolution.update(cx, |this, cx| {
                        this.resolution = value;
                        cx.notify();
                    })
                },
            ))
            .when(self.episode.is_none(), |column| {
                let target = cx.entity();
                let tool = self.editor.unwrap_or(cx.global::<Settings>().tool);
                column.child(div().mt(px(24.)).mb(px(8.)).t_body_strong().child(t("editors.default"))).child(
                    crate::ui::segmented::segmented("settings-editor", Tool::options(), &tool, cx, move |tool, _, cx| {
                        target.update(cx, |this, cx| {
                            this.editor = Some(tool);
                            cx.notify();
                        });
                    }),
                )
            })
            .when(self.episode.is_none() && has_channels, |column| {
                column.child(
                    div()
                        .mt(px(24.))
                        .h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(16.))
                        .child(
                            div()
                                .v_flex()
                                .flex_1()
                                .min_w_0()
                                .child(div().t_body_strong().child(t("agent.workspace.ownChannel")))
                                .child(div().mt(px(4.)).t_caption().text_color(p.tertiary).child(t("agent.workspace.ownChannelHint"))),
                        )
                        .child(div().flex_none().child(switch(
                            "settings-own-switch",
                            self.own_channel,
                            window,
                            cx,
                            move |checked, _, cx| {
                                set_own.update(cx, |this, cx| {
                                    this.own_channel = checked;
                                    cx.notify();
                                })
                            },
                        ))),
                )
            })
            .child(
                div()
                    .mt(px(32.))
                    .h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        button::outline("settings-cancel", t("agent.workspace.cancel")).on_click(move |_, window, cx| {
                            cancel.update(cx, |_, cx| leave_in(window, cx, |_, _, cx| cx.emit(DismissEvent)))
                        }),
                    )
                    .child(
                        button::dark("settings-save", t("agent.workspace.save"))
                            .busy(self.saving)
                            .on_click(move |_, _, cx| save.update(cx, |this, cx| this.save(cx))),
                    ),
            );

        modal(window, p, panel(window, p, 480., 24., 32.).child(content), move |window, cx| {
            entity.update(cx, |_, cx| leave_in(window, cx, |_, _, cx| cx.emit(DismissEvent)))
        })
        .into_any_element()
    }
}

// 偏好 -------------------------------------------------------------------------------------------------------------

/// 偏好的键，与后端固定集合一致
fn preference_label(key: &str) -> String {
    let name = match key {
        "ratio" => "agent.preferences.keys.ratio",
        "resolution" => "agent.preferences.keys.resolution",
        "duration" => "agent.preferences.keys.duration",
        "style" => "agent.preferences.keys.style",
        "tone" => "agent.preferences.keys.tone",
        "image_model" => "agent.preferences.keys.imageModel",
        "video_model" => "agent.preferences.keys.videoModel",
        other => return other.to_owned(),
    };

    t(name)
}

pub struct PreferencesDialog {
    store: Entity<AppStore>,
    items: Option<Vec<Preference>>,
    failed: bool,
    removing: Vec<String>,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for PreferencesDialog {}

impl PreferencesDialog {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let entity = cx.entity();

        store.update(cx, |store, cx| {
            store.load_preferences(
                move |items, cx| {
                    entity.update(cx, |this, cx| {
                        this.failed = items.is_none();
                        this.items = items;
                        cx.notify();
                    });
                },
                cx,
            )
        });

        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self { store, items: None, failed: false, removing: Vec::new(), focus }
    }

    fn remove(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.removing.iter().any(|item| item == key) {
            return;
        }

        self.removing.push(key.to_owned());
        let entity = cx.entity();
        let target = key.to_owned();

        self.store.update(cx, |store, cx| {
            store.remove_preference(
                key,
                move |ok, cx| {
                    entity.update(cx, |this, cx| {
                        this.removing.retain(|item| *item != target);
                        if ok && let Some(items) = this.items.as_mut() {
                            items.retain(|item| item.key != target);
                        }
                        cx.notify();
                    });
                },
                cx,
            )
        });
    }
}

impl Render for PreferencesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let entity = cx.entity();

        let body = if self.failed {
            div().mt(px(24.)).t_body().text_color(p.tertiary).child(t("agent.preferences.loadFailed")).into_any_element()
        } else {
            match &self.items {
                None => div()
                    .mt(px(24.))
                    .v_flex()
                    .children((0..2).map(|_| div().my(px(8.)).h(px(40.)).rounded(px(12.)).bg(p.surface_hover)))
                    .into_any_element(),
                Some(items) if items.is_empty() => {
                    div().mt(px(24.)).t_body().text_color(p.tertiary).child(t("agent.preferences.empty")).into_any_element()
                }
                Some(items) => div()
                    .id("preferences-list")
                    .mt(px(16.))
                    .v_flex()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(items.iter().enumerate().map(|(index, item)| {
                        let key = item.key.clone();
                        let removing = self.removing.contains(&item.key);
                        let source = match &item.project {
                            Some(project) => {
                                let target = project.key.clone();
                                div()
                                    .id(SharedString::from(format!("preference-project-{}", item.key)))
                                    .min_w_0()
                                    .truncate()
                                    .cursor_pointer()
                                    .hover(|link| link.text_color(p.primary))
                                    .child(project.name.clone())
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        nav::go_project(&target, cx);
                                        cx.emit(DismissEvent);
                                    }))
                                    .into_any_element()
                            }
                            None => div().min_w_0().truncate().child(t("agent.preferences.deletedProject")).into_any_element(),
                        };

                        div()
                            .py(px(12.))
                            .h_flex()
                            .items_center()
                            .gap(px(16.))
                            .when(index > 0, |row| row.border_t_1().border_color(p.alpha1))
                            .child(
                                div()
                                    .v_flex()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .h_flex()
                                            .items_baseline()
                                            .gap(px(8.))
                                            .min_w_0()
                                            .child(div().flex_none().t_body().text_color(p.secondary).child(preference_label(&item.key)))
                                            .child(div().min_w_0().truncate().t_body_strong().child(item.value.clone())),
                                    )
                                    .child(
                                        div()
                                            .mt(px(2.))
                                            .h_flex()
                                            .items_center()
                                            .gap(px(4.))
                                            .min_w_0()
                                            .t_caption()
                                            .text_color(p.tertiary)
                                            .child(source)
                                            .child("·")
                                            .child(div().flex_none().child(date_medium(&item.created_at))),
                                    ),
                            )
                            .child(
                                button::outline(
                                    SharedString::from(format!("preference-remove-{}", item.key)),
                                    t("agent.preferences.remove"),
                                )
                                .small()
                                .busy(removing)
                                .on_click({
                                    let entity = cx.entity();
                                    move |_, _, cx| entity.update(cx, |this, cx| this.remove(&key, cx))
                                }),
                            )
                    }))
                    .into_any_element(),
            }
        };

        let content = div()
            .id("preferences")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(DismissEvent);
                }
            }))
            .v_flex()
            .min_h_0()
            .child(
                div()
                    .h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(16.))
                    .child(div().t_title().child(t("agent.preferences.title")))
                    .child(
                        div()
                            .id("preferences-close")
                            .mt(px(-6.))
                            .mr(px(-12.))
                            .size(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .cursor_pointer()
                            .wash(p.surface_hover)
                            .child(icon("close", 20, p.primary))
                            .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, |_, _, cx| cx.emit(DismissEvent)))),
                    ),
            )
            .child(div().mt(px(8.)).t_body().text_color(p.secondary).child(t("agent.preferences.description")))
            .child(body);

        modal(window, p, panel(window, p, 480., 24., 32.).child(content), move |window, cx| {
            entity.update(cx, |_, cx| leave_in(window, cx, |_, _, cx| cx.emit(DismissEvent)))
        })
        .into_any_element()
    }
}
