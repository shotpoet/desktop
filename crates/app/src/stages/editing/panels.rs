//! 素材栏的效果页（转场与滤镜）与文字页（文字预设与字幕）

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{
    FILTER_PRESETS, FontKey, OpeningText, TRANSITION_KINDS, TextPresetKey, TextStyle, TransitionPlace, edge_transition_kinds, openings,
    text_presets,
};

use super::EditingStage;
use super::timeline::{transition_label, transition_value};
use super::widgets::{segmented, switch};
use crate::i18n::{t, t_with};
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 素材栏里示意文字样式用的字体
fn sample_font(style: &TextStyle) -> Font {
    let (family, others): (&'static str, &[&str]) = match FontKey::parse(&style.font) {
        FontKey::Sans => (crate::theme::FONT, &[]),
        FontKey::Serif => ("Times New Roman", &["Songti SC", "SimSun"]),
        FontKey::Rounded => ("SF Pro Rounded", &["Hiragino Maru Gothic ProN", "Yuanti SC"]),
        FontKey::Mono => ("Menlo", &["PingFang SC"]),
    };

    Font {
        fallbacks: Some(FontFallbacks::from_fonts(others.iter().map(|name| (*name).to_owned()).collect())),
        weight: FontWeight(f32::from(style.weight)),
        ..font(family)
    }
}

fn chip(id: impl Into<ElementId>, label: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(36.))
        .flex()
        .items_center()
        .justify_center()
        .px_2()
        .rounded(px(12.))
        .bg(p.surface_hover)
        .t_caption()
        .text_color(p.primary)
        .cursor_pointer()
        .hover(move |style| style.bg(p.surface_pressed))
        .child(label)
}

fn heading(label: String, p: Palette) -> Div {
    div().px_1().t_caption_strong().text_color(p.secondary).child(label)
}

impl EditingStage {
    /// 效果页：转场（先选位置：片头、接缝或片尾，再点无或各种转场；接缝可打开「应用到全部接缝」）与滤镜
    pub(super) fn effects_tab(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let place = self.place;
        let all = self.all_joins;
        let kinds = if place == TransitionPlace::Join { TRANSITION_KINDS.to_vec() } else { edge_transition_kinds() };
        let places = [TransitionPlace::Intro, TransitionPlace::Join, TransitionPlace::Outro];
        let options: Vec<(String, bool)> = places
            .iter()
            .map(|value| {
                let key = match value {
                    TransitionPlace::Intro => "agent.editing.places.intro",
                    TransitionPlace::Join => "agent.editing.places.join",
                    TransitionPlace::Outro => "agent.editing.places.outro",
                };

                (t(key), *value == place)
            })
            .collect();

        let mut chips: Vec<AnyElement> = vec![
            chip("transition-none", t("agent.editing.transitions.none"), p)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let all = this.all_joins;
                    let place = this.place;
                    this.store.update(cx, |store, cx| store.apply_transition(None, place, all, cx));
                }))
                .into_any_element(),
        ];

        for kind in kinds {
            chips.push(
                chip(SharedString::from(format!("transition-{}", transition_value(kind))), transition_label(kind), p)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let all = this.all_joins;
                        let place = this.place;
                        this.store.update(cx, |store, cx| store.apply_transition(Some(kind), place, all, cx));
                    }))
                    .into_any_element(),
            );
        }

        let mut filters: Vec<AnyElement> = vec![
            chip("filter-none", t("agent.editing.filters.none"), p)
                .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.apply_filter(None, cx))))
                .into_any_element(),
        ];

        for preset in FILTER_PRESETS {
            filters.push(
                chip(SharedString::from(format!("filter-{preset}")), t(&format!("agent.editing.filters.{preset}")), p)
                    .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.apply_filter(Some(preset), cx))))
                    .into_any_element(),
            );
        }

        div()
            .v_flex()
            .gap_4()
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(heading(t("agent.editing.transition"), p))
                    .child(segmented(
                        "transition-place",
                        options,
                        p,
                        move |index, this, _, cx| {
                            this.place = places[index];
                            cx.notify();
                        },
                        cx,
                    ))
                    .child(div().grid().grid_cols(2).gap(px(6.)).children(chips))
                    .when(place == TransitionPlace::Join, |column| {
                        column.child(
                            div()
                                .id("all-joins")
                                .h_flex()
                                .h(px(32.))
                                .px_1()
                                .items_center()
                                .justify_between()
                                .t_caption()
                                .text_color(p.primary)
                                .cursor_pointer()
                                .child(t("agent.editing.applyAllJoins"))
                                .child(switch("all-joins-switch", all, p))
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.all_joins = !this.all_joins;
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(heading(t("agent.editing.filter"), p))
                    .child(div().grid().grid_cols(2).gap(px(6.)).children(filters)),
            )
            .into_any_element()
    }

    /// 文字页：上方为文字样式预设，点击放到播放头处；其下为片头模板，点击加到时间线开头；最下方为字幕
    pub(super) fn text_tab(&mut self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let transcribing = store.editing.transcribing;
        let resume = store.pending_transcription().is_some();
        let written = store.speech_written();
        let quote = store.editing.quote.clone();
        let (timeline, layout) = self.snapshot(cx);
        let has_subtitles = timeline.tracks.iter().any(|track| track.subtitles.unwrap_or(false) && !track.items.is_empty());
        let scope = self.store.read(cx).editing_scope();
        let can_transcribe = quote.as_ref().is_some_and(|quote| quote.available) && layout.duration > 0.0;
        let price = quote.map_or(0, |quote| quote.credits_per_minute);

        let presets = text_presets().into_iter().map(|preset| {
            let key = preset.key;
            let style = preset.style.clone();
            let size = (style.size * 360.0).round() as f32;
            let color = parse_color(&style.color);
            let background = style.background.as_deref().map(parse_color);

            div()
                .id(SharedString::from(format!("preset-{}", key.as_str())))
                .h(px(48.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .px_3()
                .rounded(px(12.))
                .bg(p.overlay_image)
                .cursor_pointer()
                .hover(|style| style.opacity(0.85))
                .child(
                    div()
                        .truncate()
                        .text_size(px(size))
                        .line_height(px(size * 1.2))
                        .font_weight(if style.weight >= 600 { FontWeight::BOLD } else { FontWeight::NORMAL })
                        .text_color(color)
                        .when_some(background, |label, background| label.bg(background).rounded(px(6.)).px(px(6.)))
                        .child(t(&format!("agent.editing.preset.{}", key.as_str()))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_text = true;
                    this.text_for = None;
                    this.store.update(cx, |store, cx| store.add_text(key, cx));
                }))
        });

        // 片头模板的卡片：16:9 的示意画面，标题与副标题按模板的字体、颜色、上下次序与高低排列，下方为名称
        let openings = openings().into_iter().map(|opening| {
            let mut texts = opening.texts.clone();

            texts.sort_by(|a, b| a.transform.y.total_cmp(&b.transform.y));

            let low = texts[0].transform.y > 0.2;
            let group = SharedString::from(format!("opening-{}", opening.key));

            div()
                .id(group.clone())
                .group(group.clone())
                .v_flex()
                .min_w_0()
                .gap_1()
                .cursor_pointer()
                .child(
                    div()
                        .v_flex()
                        .w_full()
                        .aspect_ratio(16. / 9.)
                        .items_center()
                        .map(|card| if low { card.justify_end() } else { card.justify_center() })
                        .gap(px(2.))
                        .p_2()
                        .overflow_hidden()
                        .rounded(px(12.))
                        .bg(p.overlay_image)
                        .group_hover(group, |style| style.opacity(0.85))
                        .children(texts.into_iter().map(|OpeningText { role, style, .. }| {
                            let size = if role == TextPresetKey::Title { (style.size * 180.).round().max(12.) as f32 } else { 9. };

                            div()
                                .max_w_full()
                                .truncate()
                                .font(sample_font(&style))
                                .text_size(px(size))
                                .line_height(px(size * 1.25))
                                .text_color(parse_color(&style.color))
                                .when_some(style.background.as_deref().map(parse_color), |label, background| {
                                    label.bg(background).rounded(px(3.)).px(px(4.))
                                })
                                .child(t(&format!("agent.editing.preset.{}", role.as_str())))
                        })),
                )
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .px_1()
                        .t_caption()
                        .text_color(p.secondary)
                        .child(t(&format!("agent.editing.openings.{}", opening.key))),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.add_opening(&opening, cx))))
        });

        let action = |id: &'static str, name: &'static str, label: String, trail: Option<String>, enabled: bool, busy: bool| {
            div()
                .id(id)
                .h_flex()
                .h(px(36.))
                .flex_none()
                .gap_2()
                .px_2()
                .items_center()
                .rounded(px(12.))
                .t_caption()
                .text_color(if enabled || busy { p.primary } else { p.disabled })
                .when(enabled, |row| row.cursor_pointer().hover(move |style| style.bg(p.surface_hover)))
                .child(
                    div().size(px(24.)).flex_none().flex().items_center().justify_center().rounded(px(8.)).bg(p.surface_hover).child(icon(
                        name,
                        16,
                        p.secondary,
                    )),
                )
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(trail.map(|trail| div().flex_none().text_color(p.tertiary).child(trail)))
        };

        div()
            .v_flex()
            .gap_4()
            .child(div().v_flex().gap_2().children(presets))
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .child(div().px_2().t_caption_strong().text_color(p.secondary).child(t("agent.editing.opening")))
                    .child(div().grid().grid_cols(2).gap_2().children(openings)),
            )
            .child(
                div()
                    .v_flex()
                    .gap_1()
                    .child(div().px_2().pb_1().t_caption_strong().text_color(p.secondary).child(t("agent.editing.subtitles")))
                    .when(!scope.is_empty(), |column| {
                        column.child(
                            action("sub-dialogue", "text", t("agent.editing.fromDialogue"), None, true, false).on_click(
                                cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.subtitles_from_dialogue(cx))),
                            ),
                        )
                    })
                    .when(can_transcribe || transcribing || resume || written, |column| {
                        column.child(
                            action(
                                "sub-transcribe",
                                "voice",
                                if transcribing {
                                    t("agent.editing.transcribing")
                                } else if written {
                                    t("canvasCuts.speechSync")
                                } else if resume {
                                    t("canvasCuts.speechResume")
                                } else {
                                    t("agent.editing.transcribe")
                                },
                                (!transcribing && !resume && !written)
                                    .then(|| t_with("agent.editing.perMinute", &[("credits", price.to_string())])),
                                !transcribing,
                                transcribing,
                            )
                            .when(!transcribing, |row| {
                                row.on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.store.update(cx, crate::store::AppStore::check_subtitles) {
                                        return;
                                    }
                                    let duration = this.snapshot(cx).1.duration;

                                    if !resume && !shotpoet_editor::can_transcribe(duration) {
                                        this.store
                                            .update(cx, |store, cx| store.notify_editing(t("agent.editing.transcribeLength"), false, cx));
                                        return;
                                    }

                                    this.dialog = Some(super::Dialog::Transcribe);
                                    cx.notify();
                                }))
                            }),
                        )
                    })
                    .child(
                        action("sub-import", "upload", t("agent.editing.importSrt"), None, true, false)
                            .on_click(cx.listener(|this, _, _, cx| this.import_srt(cx))),
                    )
                    .child(
                        action("sub-export", "download", t("agent.editing.exportSrt"), None, has_subtitles, false)
                            .when(has_subtitles, |row| row.on_click(cx.listener(|this, _, _, cx| this.export_srt(cx)))),
                    ),
            )
            .into_any_element()
    }

    fn import_srt(&mut self, cx: &mut Context<Self>) {
        let Some(cut) = self.store.read(cx).open_cut_id() else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let text = std::fs::read(&path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).unwrap_or_default();

            let _ = this.update(cx, |this, cx| this.store.update(cx, |store, cx| store.import_srt(&text, &cut, cx)));
        })
        .detach();
    }

    fn export_srt(&mut self, cx: &mut Context<Self>) {
        let (timeline, layout) = self.snapshot(cx);
        let mut cues = shotpoet_editor::timeline_cues(&timeline, &layout);

        if cues.is_empty() {
            return;
        }

        if self.store.read(cx).client.is_com()
            && let Some(first) = cues.iter_mut().find(|cue| cue.ai_generated)
        {
            first.text.insert_str(0, "【AI 生成字幕】");
        }

        let name = self
            .store
            .read(cx)
            .current_edit()
            .map(|edit| edit.name)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "subtitles".to_owned());
        let directory = dirs_download();
        let picked = cx.prompt_for_new_path(&directory, Some(&format!("{name}.srt")));
        let text = shotpoet_editor::format_srt(&cues);

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };

            if std::fs::write(&path, text).is_err() {
                let _ = this.update(cx, |this, cx| {
                    let message = t_with("agent.editing.srtWriteFailed", &[("path", path.display().to_string())]);

                    this.store.update(cx, |store, cx| store.notify_editing(message, false, cx));
                });
            }
        })
        .detach();
    }
}

fn dirs_download() -> std::path::PathBuf {
    directories::UserDirs::new()
        .and_then(|dirs| dirs.download_dir().map(std::path::Path::to_path_buf))
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// `#rrggbb` 颜色
pub fn parse_color(value: &str) -> Rgba {
    let hex = value.trim_start_matches('#');
    let parsed = u32::from_str_radix(hex, 16).unwrap_or(0xffffff);

    if hex.len() == 6 { rgb(parsed) } else { rgb(0xffffff) }
}
