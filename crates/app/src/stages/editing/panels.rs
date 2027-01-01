//! 素材面板的文本页（文字预设与片头模板）与字幕页

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_editor::{FontKey, OpeningText, TextPresetKey, TextStyle, openings, text_presets};

use super::EditingStage;
use super::timeline::Tint;
use crate::i18n::{t, t_with};
use crate::theme::{Palette, Typography};
use crate::ui::icon;

/// 素材面板里示意文字样式用的字体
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

impl EditingStage {
    /// 文本页：文字预设点击后放到播放头处，片头模板点击后加到时间线开头
    pub(super) fn text_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        if side == 1 {
            return self.openings_page(p, cx).into_any_element();
        }

        let presets = text_presets().into_iter().map(|preset| {
            let key = preset.key;
            let style = preset.style.clone();
            let size = (style.size * 300.0).round() as f32;
            let color = parse_color(&style.color);
            let background = style.background.as_deref().map(parse_color);

            div()
                .id(SharedString::from(format!("preset-{}", key.as_str())))
                .h(px(64.))
                .min_w_0()
                .flex()
                .items_center()
                .justify_center()
                .overflow_hidden()
                .px(px(8.))
                .rounded(px(8.))
                .bg(p.background)
                .cursor_pointer()
                .hover(move |style| style.bg(p.surface_hover))
                .child(
                    div()
                        .truncate()
                        .text_size(px(size))
                        .line_height(px(size * 1.2))
                        .font_weight(if style.weight >= 600 { FontWeight::BOLD } else { FontWeight::NORMAL })
                        .text_color(if p.dark || background.is_some() { color } else { p.primary })
                        .when_some(background, |label, background| label.bg(background).rounded(px(6.)).px(px(6.)))
                        .child(t(&format!("agent.editing.preset.{}", key.as_str()))),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.focus_text = true;
                    this.text_for = None;
                    this.store.update(cx, |store, cx| store.add_text(key, cx));
                }))
        });

        div().grid().grid_cols(2).gap(px(8.)).children(presets).into_any_element()
    }

    /// 片头模板：16:9 的示意画面，标题与副标题按模板的字体、颜色、上下次序与高低排列，下方为名称
    fn openings_page(&self, p: Palette, cx: &mut Context<Self>) -> Div {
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
                .gap(px(4.))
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
                        .rounded(px(8.))
                        .bg(Palette::DARK.background)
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
                        .px(px(2.))
                        .t_caption()
                        .text_color(p.secondary)
                        .child(t(&format!("agent.editing.openings.{}", opening.key))),
                )
                .on_click(cx.listener(move |this, _, _, cx| this.store.update(cx, |store, cx| store.add_opening(&opening, cx))))
        });

        div().grid().grid_cols(2).gap_x(px(8.)).gap_y(px(10.)).children(openings)
    }

    /// 字幕页：由台词或语音生成字幕，导入与导出字幕文件
    pub(super) fn subtitle_tab(&mut self, side: usize, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let transcribing = store.editing.transcribing;
        let resume = store.pending_transcription().is_some();
        let written = store.speech_written();
        let quote = store.editing.quote.clone();
        let scope = store.editing_scope();
        let (timeline, layout) = self.snapshot(cx);
        let has_subtitles = timeline.tracks.iter().any(|track| track.subtitles.unwrap_or(false) && !track.items.is_empty());
        let can_transcribe = quote.as_ref().is_some_and(|quote| quote.available) && layout.duration > 0.0;
        let price = quote.map_or(0, |quote| quote.credits_per_minute);
        let tone = Tint::Subtitle.tone(p);
        let action = |id: &'static str, name: &'static str, label: String, trail: Option<String>, enabled: bool, busy: bool| {
            div()
                .id(id)
                .h_flex()
                .h(px(48.))
                .flex_none()
                .gap(px(10.))
                .px(px(6.))
                .items_center()
                .rounded(px(8.))
                .t_caption()
                .text_color(if enabled || busy { p.primary } else { p.disabled })
                .when(enabled, |row| row.cursor_pointer().hover(move |style| style.bg(p.surface_hover)))
                .child(div().size(px(36.)).flex_none().flex().items_center().justify_center().rounded(px(8.)).bg(tone.back).child(icon(
                    name,
                    18,
                    if enabled || busy { tone.text } else { p.disabled },
                )))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .children(trail.map(|trail| div().flex_none().text_color(p.tertiary).child(trail)))
        };

        if side == 1 {
            return div()
                .v_flex()
                .gap(px(4.))
                .child(
                    action("sub-import", "upload-line", t("agent.editing.importSrt"), None, true, false)
                        .on_click(cx.listener(|this, _, _, cx| this.import_srt(cx))),
                )
                .child(
                    action("sub-export", "export-line", t("agent.editing.exportSrt"), None, has_subtitles, false)
                        .when(has_subtitles, |row| row.on_click(cx.listener(|this, _, _, cx| this.export_srt(cx)))),
                )
                .into_any_element();
        }

        let speech = can_transcribe || transcribing || resume || written;
        let label = if transcribing {
            "agent.editing.transcribing"
        } else if written {
            "canvasCuts.speechSync"
        } else if resume {
            "canvasCuts.speechResume"
        } else {
            "agent.editing.transcribe"
        };
        let price = (!transcribing && !resume && !written).then(|| t_with("agent.editing.perMinute", &[("credits", price.to_string())]));

        div()
            .v_flex()
            .gap(px(4.))
            .when(!scope.is_empty(), |column| {
                column.child(
                    action("sub-dialogue", "text", t("agent.editing.fromDialogue"), None, true, false)
                        .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.subtitles_from_dialogue(cx)))),
                )
            })
            .when(speech, |column| {
                column.child(
                    action("sub-transcribe", "voice", t(label), price, !transcribing, transcribing)
                        .when(!transcribing, |row| row.on_click(cx.listener(|this, _, _, cx| this.ask_transcribe(cx)))),
                )
            })
            .when(scope.is_empty() && !speech, |column| column.child(super::material::hint(t("desktop.cut.emptySpeech"), p)))
            .into_any_element()
    }

    /// 识别语音生成字幕：检查时长后弹出确认框
    pub(super) fn ask_transcribe(&mut self, cx: &mut Context<Self>) {
        if !self.store.update(cx, crate::store::AppStore::check_subtitles) {
            return;
        }

        let duration = self.snapshot(cx).1.duration;
        let resume = self.store.read(cx).pending_transcription().is_some();

        if !resume && !shotpoet_editor::can_transcribe(duration) {
            self.store.update(cx, |store, cx| store.notify_editing(t("agent.editing.transcribeLength"), false, cx));
            return;
        }

        self.dialog = Some(super::Dialog::Transcribe);
        cx.notify();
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
