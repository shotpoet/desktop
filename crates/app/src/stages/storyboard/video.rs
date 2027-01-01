//! 段落的 Video 面板：版本、采用、下载与更多菜单、画面区（播放器、生成中、失败）、模型与参数和生成按钮

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Media, ProjectDetail, Shot, ShotSettings};
use shotpoet_core::api::models::Model;
use shotpoet_player::Source;

use super::block::{BlockMenu, SegmentBlock};
use super::header::pill;
use super::kit::{MenuRow, Tip, blob, credit_button, dropdown, menu_group, menu_separator, popup_box, progress_ring, quote_hint};
use super::logic::*;
use super::player::ShotPlayer;
use crate::i18n::{t, t_with, translate_server};
use crate::images::Thumb;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;
use crate::ui::model_icon::model_icon;
use crate::ui::wash::Wash as _;

impl SegmentBlock {
    pub(super) fn version_status(&self, board: &shotpoet_core::agent::Workspace, media: &Media, paths: &LocalPaths) -> Option<String> {
        if media.status == "pending" {
            return Some(t("agent.storyboard.versionGenerating"));
        }

        if media.status == "failed" {
            return Some(t("agent.storyboard.versionFailed"));
        }

        if media.status == "missing" || media_missing(board, media, paths) {
            return Some(t("agent.storyboard.versionUnavailable"));
        }

        None
    }

    /// 播放来源：本机文件直接读，站内文件带登录会话
    fn player_source(&self, view: &MediaView, cx: &App) -> Source {
        if view.local || !view.src.starts_with('/') {
            return Source::path(view.src.clone());
        }

        let (url, headers) = self.store.read(cx).file_source(&view.src);

        Source::url(url, headers)
    }

    pub(super) fn render_video(&mut self, shot: &Shot, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let (board, index, models, quote, quote_failed, adopting, launching, uploading, images, paths) = {
            let store = self.store.read(cx);
            let Some(full) = store.board.as_ref() else { return div().into_any_element() };
            let model_id = shot_model(full, shot);

            (
                slim(full, shot),
                VideoIndex::build(&store.messages),
                slim_models(&store.storyboard.models, &model_id),
                store.storyboard.quotes.as_ref().and_then(|list| list.get(&shot.key)).cloned(),
                store.storyboard.quote_failed,
                store.storyboard.adopting.contains(&shot.key),
                store.storyboard.launching.contains(&shot.key),
                store.storyboard.uploading.contains(&shot.key),
                store.images.clone(),
                store.assets.paths.clone(),
            )
        };
        let project: &ProjectDetail = &board.project;
        let ratio = episode_ratio(&board, &shot.episode);
        let resolution = shot_resolution(&board, shot);
        let model_id = shot_model(&board, shot);
        let state = video_state(shot, &index);
        let videos = shot_videos(shot);
        let adopted = videos.iter().rev().find(|media| media.adopted && media.status == "ready").copied();
        let adopted_view = adopted.and_then(|media| media_view(&board, media, &paths));
        let state_media = match &state {
            VideoState::Video(media) | VideoState::Candidate(media) => Some(media.clone()),
            _ => None,
        };
        let shown: Option<Media> = state_media.clone().or_else(|| match &state {
            VideoState::Generating | VideoState::Failed(_) => videos.last().map(|media| (*media).clone()),
            _ => None,
        });
        let view = state_media.as_ref().and_then(|media| media_view(&board, media, &paths));
        let silent_model = quote.as_ref().is_some_and(|quote| quote.error.as_deref().is_none_or(str::is_empty) && !quote.sound);
        let generating = matches!(state, VideoState::Generating) || launching;
        let sound = state_media.as_ref().and_then(|media| media_sound(&board, media));
        let silent = view.is_some()
            && (sound == Some(false)
                || (sound.is_none() && view.as_ref().is_some_and(|view| view.video && self.audio.get(&view.src) == Some(&false))));

        // 上传与资源库里的视频不知道有没有声音：读文件头看有没有音轨，按地址缓存
        if let Some(view) = view.as_ref().filter(|view| view.video && sound.is_none())
            && !self.audio.contains_key(&view.src)
            && self.probing.insert(view.src.clone())
        {
            let source = self.player_source(view, cx);
            let src = view.src.clone();
            let task = shotpoet_player::probe_async(source);

            cx.spawn(async move |this, cx| {
                let audio = task.await.map(|info| info.has_audio).unwrap_or(true);

                let _ = this.update(cx, |this, cx| {
                    this.audio.insert(src, audio);
                    cx.notify();
                });
            })
            .detach();
        }
        let reason = if let Some(error) = quote.as_ref().and_then(|quote| quote.error.clone()).filter(|error| !error.is_empty()) {
            Some(translate_server(&error))
        } else {
            quote_credits(quote.as_ref()).and_then(|cost| credit_short(&board, cost)).map(t)
        };
        let model: Option<&Model> = if !is_auto_model(&model_id) {
            models.iter().find(|item| item.id == model_id)
        } else {
            quote.as_ref().and_then(|quote| quote.model.as_deref()).and_then(|id| models.iter().find(|item| item.id == id))
        };
        let model_name = model.map(|model| model.name.clone()).unwrap_or_else(|| t("agent.storyboard.auto"));
        let locked = project.segment_locked;
        let width = self.panel_width();
        let compact = width < 380.;
        let box_size = self.video_measure.fit(ratio_value(&ratio));
        let entity = cx.entity_id();

        // 播放器随预览的视频换新
        match view.as_ref().filter(|view| view.video && !uploading) {
            Some(view) => {
                let poster = view.poster.as_deref().and_then(|path| images.get(path)).and_then(|thumb| match thumb {
                    Thumb::Ready(image) => Some(ImageSource::Image(image)),
                    _ => None,
                });
                let ratio_number = ratio_value(&ratio);

                match &self.player {
                    Some((src, player)) if *src == view.src => {
                        player.update(cx, |player, cx| player.set_poster(poster, ratio_number, cx));
                    }
                    _ => {
                        let source = self.player_source(view, cx);
                        let duration = view.duration.unwrap_or(0.0);

                        self.player = Some((view.src.clone(), cx.new(|cx| ShotPlayer::new(source, poster, ratio_number, duration, cx))));
                    }
                }
            }
            None => self.player = None,
        }

        let frame_content: AnyElement = match (&self.player, view.as_ref().filter(|view| view.video && !uploading)) {
            (Some((_, player)), Some(_)) => div()
                .relative()
                .size_full()
                .child(div().absolute().inset_0().child(player.clone()))
                .when(silent, |el| {
                    el.child(
                        div().absolute().inset_0().flex().items_center().justify_center().child(
                            div().relative().w(box_size.width).h(box_size.height).child(
                                div()
                                    .absolute()
                                    .top(px(8.))
                                    .left(px(8.))
                                    .h(px(24.))
                                    .px(px(8.))
                                    .h_flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .rounded(px(8.))
                                    .bg(p.overlay_image)
                                    .t_caption()
                                    .text_color(p.on_image)
                                    .child(silent_icon(14, p.on_image, p))
                                    .child(t("agent.storyboard.silent")),
                            ),
                        ),
                    )
                })
                .into_any_element(),
            _ => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .relative()
                        .w(box_size.width)
                        .h(box_size.height)
                        .rounded(px(12.))
                        .overflow_hidden()
                        .bg(p.background)
                        .when(uploading || matches!(state, VideoState::Generating), |el| {
                            let w = f32::from(box_size.width);
                            let h = f32::from(box_size.height);

                            el.child(blob("video-blob-a", p.accent, px(w.min(h) * 0.3), Some(px(w * 0.12)), Some(px(h * 0.12)), 0.))
                                .child(blob("video-blob-b", p.warning, px(w.min(h) * 0.3), Some(px(w * 0.58)), Some(px(h * 0.58)), 0.5))
                                .child(div().absolute().top(px(8.)).right(px(8.)).child(progress_ring("video-ring", 20., p.accent)))
                        })
                        .when(!uploading && matches!(state, VideoState::Failed(_)), |el| {
                            let error = match &state {
                                VideoState::Failed(error) if !error.is_empty() => translate_server(error),
                                _ => t("agent.storyboard.failed"),
                            };

                            el.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .v_flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(8.))
                                    .px(px(24.))
                                    .child(icon("info", 20, p.warning))
                                    .child(
                                        div()
                                            .max_h(px(48.))
                                            .overflow_hidden()
                                            .text_center()
                                            .t_caption()
                                            .text_color(p.secondary)
                                            .child(error),
                                    ),
                            )
                        })
                        .when(
                            !uploading
                                && matches!(state, VideoState::Video(_) | VideoState::Candidate(_))
                                && view.is_none()
                                && shown.is_some(),
                            |el| {
                                el.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .v_flex()
                                        .items_center()
                                        .justify_center()
                                        .gap(px(4.))
                                        .px(px(24.))
                                        .t_caption()
                                        .text_color(p.tertiary)
                                        .child(icon("type-video", 20, p.tertiary))
                                        .child(t("agent.storyboard.fileRemoved")),
                                )
                            },
                        ),
                )
                .into_any_element(),
        };

        let current_version = shown.as_ref().or(adopted).or(videos.last().copied()).map_or(1, |media| media.number);
        let candidate = match &state {
            VideoState::Candidate(media) if self.version_status(&board, media, &paths).is_none() => Some(media.key.clone()),
            _ => None,
        };
        let button_class = |id: &'static str, name: &'static str, enabled: bool| {
            div()
                .id(id)
                .w(px(32.))
                .h(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(10.))
                .when(enabled, |el| el.cursor_pointer().wash(p.alpha1))
                .child(icon(name, 16, if enabled { p.secondary } else { p.disabled }))
        };
        let close = self.action(cx, |this, cx| this.close_menu(cx));
        let shot_key = shot.key.clone();

        // 版本下拉
        let version_menu = (!videos.is_empty()).then(|| {
            let version = t_with("agent.storyboard.version", &[("number", current_version.to_string())]);
            let rows: Vec<AnyElement> = videos
                .iter()
                .map(|media| {
                    let status = self.version_status(&board, media, &paths);
                    let key = media.key.clone();
                    let shot_key = shot_key.clone();
                    let disabled = status.is_some();
                    let trail = status.or_else(|| {
                        (media_sound(&board, media) == Some(false) && media_view(&board, media, &paths).is_some())
                            .then(|| t("agent.storyboard.silent"))
                    });

                    MenuRow::new(SharedString::from(format!("version-{}", media.key)), format!("v{}", media.number))
                        .checked(adopted.is_some_and(|item| item.key == media.key))
                        .disabled(disabled)
                        .trail(trail.map(SharedString::from))
                        .on_select(self.action(cx, move |this, cx| {
                            let key = key.clone();
                            let shot_key = shot_key.clone();

                            this.close_menu(cx);
                            this.store.update(cx, |store, cx| store.adopt_media(&shot_key, &key, cx));
                        }))
                        .render(p)
                        .into_any_element()
                })
                .collect();
            let close = self.action(cx, |this, cx| this.close_menu(cx));

            div()
                .relative()
                .flex_none()
                .child(
                    pill("version-pill", self.menu == Some(BlockMenu::Versions), p)
                        .h(px(32.))
                        .pl(px(10.))
                        .pr(px(6.))
                        .gap(px(4.))
                        .text_color(p.secondary)
                        .when(self.menu != Some(BlockMenu::Versions), |el| {
                            el.tip(format!("{} · {}", t("agent.storyboard.versions"), version), p)
                        })
                        .child(div().max_w(px(if compact { 48. } else { 118. })).truncate().child(if compact {
                            format!("v{current_version}")
                        } else {
                            version
                        }))
                        .child(icon("chevron-down", 16, p.secondary))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(BlockMenu::Versions, cx))),
                )
                .when(self.menu == Some(BlockMenu::Versions), |el| {
                    el.child(dropdown(
                        false,
                        false,
                        32.,
                        close,
                        popup_box(p).id("video-version-list").w(px(224.)).max_h(px(360.)).overflow_y_scroll().children(rows),
                    ))
                })
        });

        let adopt_button = candidate.map(|key| {
            let shot_key = shot_key.clone();

            div()
                .id("adopt")
                .h(px(32.))
                .flex_none()
                .flex()
                .items_center()
                .rounded(px(10.))
                .bg(p.accent)
                .text_color(p.inverse)
                .t_body_strong()
                .font_weight(FontWeight::SEMIBOLD)
                .whitespace_nowrap()
                .cursor_pointer()
                .hover(|el| el.opacity(0.92))
                .tooltip(crate::ui::tooltip::detail(t("agent.storyboard.adopt"), t("agent.storyboard.adoptHint")))
                .when(compact, |el| el.w(px(32.)).justify_center().child(icon("check", 16, p.inverse)))
                .when(!compact, |el| el.px(px(12.)).child(t("agent.storyboard.adopt")))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let key = key.clone();
                    let shot_key = shot_key.clone();

                    this.store.update(cx, |store, cx| store.adopt_media(&shot_key, &key, cx));
                }))
        });

        let download_view = adopted_view.clone();
        let mut download_label = t("agent.storyboard.download");
        if let Some(view) = &adopted_view
            && !view.name.is_empty()
        {
            download_label.push_str(&format!(" · {}", view.name));
        }
        let download = button_class("download", "download", adopted_view.is_some()).tip(download_label, p).on_click(cx.listener(
            move |this, _, _, cx| {
                if let Some(view) = download_view.clone() {
                    this.store.update(cx, |store, cx| store.download_file(view.src, view.download_name, view.local, cx));
                }
            },
        ));

        // 更多菜单：上传视频、从资源库选择、在文件夹中显示、删除段落
        let reveal_path = view.as_ref().filter(|view| view.local).map(|view| view.src.clone());
        let more_rows: Vec<AnyElement> = {
            let mut rows: Vec<AnyElement> = Vec::new();
            let upload_key = shot.key.clone();

            rows.push(
                MenuRow::new("more-upload", t("agent.storyboard.uploadVideo"))
                    .leading(icon("upload", 20, if uploading { p.disabled } else { p.primary }))
                    .disabled(uploading)
                    .on_select(self.action(cx, move |this, cx| {
                        this.close_menu(cx);
                        let key = upload_key.clone();
                        let paths =
                            cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
                        let store = this.store.clone();

                        cx.spawn(async move |_, cx| {
                            if let Ok(Ok(Some(paths))) = paths.await
                                && let Some(path) = paths.into_iter().next()
                            {
                                store.update(cx, |store, cx| store.upload_video(&key, path, cx));
                            }
                        })
                        .detach();
                    }))
                    .render(p)
                    .into_any_element(),
            );
            rows.push(
                MenuRow::new("more-library", t("agent.storyboard.chooseFromLibrary"))
                    .leading(icon("nav-library", 20, if uploading { p.disabled } else { p.primary }))
                    .disabled(uploading)
                    .on_select(self.action(cx, |this, cx| {
                        this.close_menu(cx);
                        this.picking = true;
                        this.store.update(cx, |store, cx| store.load_library_videos(cx));
                        cx.notify();
                    }))
                    .render(p)
                    .into_any_element(),
            );

            if let Some(path) = reveal_path {
                rows.push(
                    MenuRow::new("more-reveal", t("agent.local.reveal"))
                        .leading(icon("eye", 20, p.primary))
                        .on_select(self.action(cx, move |this, cx| {
                            this.close_menu(cx);
                            cx.reveal_path(std::path::Path::new(&path));
                        }))
                        .render(p)
                        .into_any_element(),
                );
            }

            rows.push(menu_separator(p).into_any_element());
            rows.push(
                MenuRow::new("more-delete", t("agent.storyboard.deleteSegment"))
                    .leading(icon("delete", 20, p.warning))
                    .warning()
                    .on_select(self.action(cx, |this, cx| {
                        this.close_menu(cx);
                        let key = this.key.clone();

                        let _ = this.host.update(cx, |host, cx| host.ask_delete_segment(&key, cx));
                    }))
                    .render(p)
                    .into_any_element(),
            );

            rows
        };
        let library_picker_slot = if self.picking { Some(self.library_picker(p, cx)) } else { None };
        let more = div()
            .relative()
            .flex_none()
            .child(
                button_class("video-more", "menu", true)
                    .when(self.menu == Some(BlockMenu::More), |el| el.bg(p.alpha1))
                    .when(self.menu != Some(BlockMenu::More), |el| el.tip(t("agent.storyboard.more"), p))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(BlockMenu::More, cx))),
            )
            .when(self.menu == Some(BlockMenu::More), |el| {
                el.child(dropdown(false, true, 32., close, popup_box(p).w(px(224.)).children(more_rows)))
            })
            .children(library_picker_slot);

        // 底部：模型与参数
        let budget = width - 16. - if silent_model { 40. } else { 4. };
        let generate_limit = (budget - 68.).clamp(112., if silent && !silent_model { 240. } else { 184. });
        // 两个 32 的图标按钮加间距共 68，带文字时内边距和间距共多占 24
        let text_limit = ((budget - generate_limit - 92.) / 2.).clamp(0., 160.);
        let setting = |id: &'static str, menu: BlockMenu, hint: &str, label: String, leading: AnyElement| {
            let open = !locked && self.menu == Some(menu);
            let button = if locked {
                div().id(id).h_flex().items_center().flex_none().t_body().text_color(p.primary).opacity(0.45)
            } else {
                pill(id, open, p).on_click(cx.listener(move |this, _, _, cx| this.toggle_menu(menu, cx)))
            };
            let tip = format!("{} · {}", t(hint), label);
            button
                .h(px(32.))
                .when(!open, |el| el.tip(tip, p))
                .child(leading)
                .when(text_limit < 36., |el| el.w(px(32.)).justify_center())
                .when(text_limit >= 36., |el| {
                    el.gap(px(6.)).pl(px(8.)).pr(px(10.)).child(div().max_w(px(text_limit)).truncate().child(label))
                })
        };
        let model_leading = match model {
            Some(model) if text_limit >= 36. => model_icon(model, &images, p),
            _ => icon("cube", 20, p.primary).into_any_element(),
        };
        let model_button = setting("seg-model-pill", BlockMenu::Model, "agent.storyboard.model", model_name, model_leading);
        let params_button = setting(
            "seg-params-pill",
            BlockMenu::Params,
            "agent.storyboard.settings",
            format!("{ratio} · {resolution}"),
            icon("sliders", 20, p.primary).into_any_element(),
        );
        let mut model_slot = div().relative().flex_none().child(model_button);
        let mut params_slot = div().relative().flex_none().child(params_button);
        if !locked && self.menu == Some(BlockMenu::Model) {
            let model_rows: Vec<AnyElement> = {
                let mut rows = vec![
                    MenuRow::new("seg-model-auto", t("agent.storyboard.auto"))
                        .leading(icon("sliders", 20, p.primary))
                        .checked(is_auto_model(&model_id))
                        .on_select(self.shot_model_choice(AUTO_MODEL.to_owned(), resolution.clone(), cx))
                        .render(p)
                        .into_any_element(),
                    menu_separator(p).into_any_element(),
                ];

                for item in segment_models(&models) {
                    let (supported, _) = segment_options(&models, &item.id);

                    rows.push(
                        MenuRow::new(SharedString::from(format!("seg-model-{}", item.id)), item.name.clone())
                            .leading(model_icon(item, &images, p))
                            .checked(model_id == item.id)
                            .disabled(!supported.contains(&ratio))
                            .on_select(self.shot_model_choice(item.id.clone(), resolution.clone(), cx))
                            .render(p)
                            .into_any_element(),
                    );
                }

                rows
            };
            let close = self.action(cx, |this, cx| this.close_menu(cx));
            let list = popup_box(p).id("segment-model-list").w(px(288.)).max_h(px(440.)).overflow_y_scroll().children(model_rows);
            model_slot = model_slot.child(dropdown(true, false, 32., close, list));
        } else if !locked && self.menu == Some(BlockMenu::Params) {
            let (_, resolutions_options) = segment_options(&models, &model_id);
            let resolution_rows: Vec<AnyElement> = std::iter::once(menu_group(t("agent.storyboard.resolution"), p).into_any_element())
                .chain(resolutions_options.iter().map(|item| {
                    let value = item.clone();
                    let key = shot.key.clone();

                    MenuRow::new(SharedString::from(format!("seg-res-{item}")), item.clone())
                        .checked(&resolution == item)
                        .on_select(self.action(cx, move |this, cx| {
                            let value = value.clone();
                            let key = key.clone();

                            this.store.update(cx, |store, cx| {
                                store.save_shot_settings(&key, ShotSettings { resolution: Some(value), ..Default::default() }, cx)
                            });
                        }))
                        .render(p)
                        .into_any_element()
                }))
                .collect();
            let close = self.action(cx, |this, cx| this.close_menu(cx));
            let list = popup_box(p).id("segment-params-list").w(px(224.)).max_h(px(400.)).overflow_y_scroll().children(resolution_rows);
            params_slot = params_slot.child(dropdown(true, false, 32., close, list));
        }
        let footer_left = div().h_flex().flex_none().items_center().gap(px(4.)).child(model_slot).child(params_slot);
        let label = if videos.is_empty() {
            t("agent.storyboard.generate")
        } else if silent && !silent_model {
            t("agent.storyboard.regenerateWithSound")
        } else {
            t("agent.storyboard.regenerate")
        };
        let cost = quote_credits(quote.as_ref());
        let disabled = generating
            || adopting
            || uploading
            || self.prompt.unsaved.is_some()
            || shot.status == "skipped"
            || reason.is_some()
            || cost.is_none();
        let generate_button = if quote_failed && !generating {
            super::kit::retry_quote(self.store.clone(), false, generate_limit, p)
        } else {
            let button = credit_button("segment-generate", label.clone(), cost, false, disabled, generate_limit, p);
            let hint = quote_hint(label, cost);
            let key = shot.key.clone();
            let button = button.when_some(cost.filter(|_| !disabled), |button, expected| {
                button.on_click(cx.listener(move |this, _, _, cx| {
                    this.store.update(cx, |store, cx| store.generate_segments(vec![key.clone()], expected, cx))
                }))
            });

            match reason.filter(|_| !generating) {
                Some(reason) => button.tooltip(crate::ui::tooltip::detail(hint, reason)).into_any_element(),
                None => button.tip(hint, p).into_any_element(),
            }
        };

        div()
            .v_flex()
            .flex_1()
            .min_w_0()
            .rounded(px(16.))
            .bg(p.surface)
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .pl(px(16.))
                    .child(
                        div()
                            .flex_none()
                            .t_body_strong()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.primary)
                            .child(t("agent.storyboard.video")),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.))
                            .children(version_menu)
                            .children(adopt_button),
                    )
                    .child(download)
                    .child(more),
            )
            .child(
                div()
                    .relative()
                    .mx(px(16.))
                    .mt(px(10.))
                    .h(px(276.))
                    .flex_none()
                    .child(self.video_measure.element(entity))
                    .child(frame_content),
            )
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .mt_auto()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .pr(px(8.))
                    .pl(px(8.))
                    .child(footer_left)
                    .children(silent_model.then(|| silent_badge(p)))
                    .child(div().ml_auto().flex_none().child(generate_button)),
            )
            .into_any_element()
    }

    /// 段落选的视频模型：Auto 或具体模型；新模型用不了当前分辨率时一并换成最接近的可选值
    fn shot_model_choice(&self, value: String, resolution: String, cx: &Context<Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let key = self.key.clone();

        self.action(cx, move |this, cx| {
            this.close_menu(cx);

            let models = this.store.read(cx).storyboard.models.clone();
            let (_, resolutions) = segment_options(&models, &value);
            let mut settings = ShotSettings { video_model: Some(value.clone()), ..Default::default() };

            if !resolutions.is_empty() && !resolutions.contains(&resolution) {
                settings.resolution = Some(nearest_resolution(&resolutions, &resolution));
            }

            let key = key.clone();

            this.store.update(cx, |store, cx| store.save_shot_settings(&key, settings, cx));
        })
    }

    /// 从资源库选择视频：列出资源库里的视频，每行 4 个，点选后加入段落并直接采用
    fn library_picker(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let (videos, images) = {
            let store = self.store.read(cx);

            (store.storyboard.library.clone(), store.images.clone())
        };
        let shot_key = self.key.clone();
        let cells: Vec<AnyElement> = videos
            .as_deref()
            .unwrap_or_default()
            .iter()
            .map(|video| {
                let id = video.id.clone();
                let shot_key = shot_key.clone();
                let image = video.poster.as_deref().and_then(|path| images.get(path)).and_then(|thumb| match thumb {
                    Thumb::Ready(image) => Some(ImageSource::Image(image)),
                    _ => None,
                });

                div()
                    .id(SharedString::from(format!("library-{}", video.id)))
                    .relative()
                    .w(px(72.))
                    .h(px(72.))
                    .flex_none()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.surface_hover)
                    .cursor_pointer()
                    .when_some(image, |el, source| el.child(img(source).size_full().object_fit(ObjectFit::Cover)))
                    .child(div().absolute().top(px(4.)).left(px(4.)).child(icon("play", 12, p.on_image)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let id = id.clone();
                        let shot_key = shot_key.clone();

                        this.picking = false;
                        this.store.update(cx, |store, cx| store.attach_library_video(&shot_key, &id, cx));
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let empty = videos.as_ref().is_some_and(|list| list.is_empty());
        let close = self.action(cx, |this, cx| {
            this.picking = false;
            cx.notify();
        });

        dropdown(
            false,
            true,
            32.,
            close,
            popup_box(p)
                .w(px(320.))
                .child(div().px(px(8.)).pb(px(8.)).pt(px(4.)).t_caption().text_color(p.tertiary).child(t("composer.mention.library")))
                .child(
                    div()
                        .id("library-grid")
                        .h_flex()
                        .flex_wrap()
                        .gap(px(4.))
                        .max_h(px(344.))
                        .overflow_y_scroll()
                        .children(cells)
                        .when(empty, |el| {
                            el.child(div().px(px(8.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t("composer.library.empty")))
                        }),
                ),
        )
        .into_any_element()
    }
}

/// 无声的声音图标：声音图标加一道斜线
pub fn silent_icon(size: u32, color: Rgba, _p: Palette) -> impl IntoElement {
    icon("sound-off", size, color)
}

fn silent_badge(p: Palette) -> impl IntoElement {
    div()
        .id("silent-model")
        .w(px(32.))
        .h(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .tip(t("agent.storyboard.silentModel"), p)
        .child(silent_icon(16, p.warning, p))
}
