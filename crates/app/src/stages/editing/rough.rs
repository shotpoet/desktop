//! 画布主轨的智能粗剪

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use shotpoet_core::{agent::TranscriptionQuote, api::Error};
use shotpoet_editor::Edit;

use super::EditingStage;
use super::export::{modal, outline_button, segmented, solid_button, switch};
use super::widgets::{Tip as _, pill};
use crate::i18n::{t, t_with};
use crate::store::{AppStore, SessionExpired};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::wash::Wash as _;
use crate::ui::{dialog::leave_in, icon};

mod compare;

const TARGETS: [u32; 5] = [0, 15, 30, 60, 90];
const PRESETS: [&str; 3] = ["canvas.cut.presets.trailer", "canvas.cut.presets.highlights", "canvas.cut.presets.trim"];

/// 智能粗剪的要求、目标时长与报价，用于剪辑台的对话框和画布检查器
pub(crate) struct RoughDialog {
    store: Entity<AppStore>,
    /// 放在检查器里，没有标题与取消按钮，内容跟随当前方案
    inline: bool,
    prompt: Entity<TextareaState>,
    seconds: u32,
    dialogue: bool,
    source: Edit,
    offer: Option<TranscriptionQuote>,
    loading: bool,
    checking: bool,
    error: Option<String>,
    cancelled: bool,
}

struct Close;

impl EventEmitter<Close> for RoughDialog {}

impl EditingStage {
    pub(super) fn compact_cut_tools(&self) -> bool {
        self.bounds_of("body").map_or(self.last_size.width, |bounds| bounds.size.width) < px(1120.)
    }

    pub(super) fn rough_button(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let busy = store.editing.roughing;
        let disabled = busy || store.rough_footage().0 == 0;
        let label = t(if busy { "canvas.cut.roughBusy" } else { "canvas.cut.rough" });
        pill("cut-rough", self.rough.is_some(), p)
            .role(Role::Button)
            .aria_label(label.clone())
            .tip(label.clone())
            .when(busy, |button| {
                button.child(icon("progress-ring", 16, p.accent).with_animation(
                    "cut-rough-progress",
                    Animation::new(std::time::Duration::from_millis(900)).repeat(),
                    |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
                ))
            })
            .when(!busy, |button| button.child(icon("enhance", 16, p.secondary)))
            .when(self.compact_cut_tools(), |button| button.px(px(8.)).flex_none())
            .when(!self.compact_cut_tools(), |button| button.child(div().min_w_0().truncate().child(label)))
            .when(disabled, |button| button.opacity(0.48).cursor_default())
            .when(!disabled, |button| button.on_click(cx.listener(|this, _, window, cx| this.open_rough(window, cx))))
            .into_any_element()
    }

    pub(super) fn open_rough(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.store.read(cx).current_edit_ref().is_none() {
            return;
        }
        self.store.update(cx, |store, cx| {
            store.editing.playing = false;
            cx.notify();
        });
        let store = self.store.clone();
        let dialog = cx.new(|cx| RoughDialog::new(store, false, window, cx));
        cx.subscribe_in(&dialog, window, |this, _, _: &Close, window, cx| {
            this.rough = None;
            if this.cut_view != super::CutView::Closed {
                this.focus.focus(window, cx);
            }
            cx.notify();
        })
        .detach();
        self.rough = Some(dialog);
        cx.notify();
    }

    pub(super) fn rough_view(&self, _cx: &Context<Self>) -> Option<AnyElement> {
        self.rough.clone().map(|dialog| dialog.into_any_element())
    }
}

impl RoughDialog {
    pub(crate) fn new(store: Entity<AppStore>, inline: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| {
            TextareaState::new(window, cx).rows(3).placeholder(t(if inline {
                "canvas.cut.roughPrompt"
            } else {
                "canvas.cut.roughPlaceholder"
            }))
        });
        if !inline {
            prompt.update(cx, |state, cx| state.focus(window, cx));
        }
        cx.subscribe_in(&prompt, window, |_, input, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value();
                let mut units = 0;
                if let Some((end, _)) = value.char_indices().find(|(_, ch)| {
                    units += ch.len_utf16();
                    units > 2000
                }) {
                    input.update(cx, |input, cx| input.set_value(value[..end].to_owned(), window, cx));
                }
            }
        })
        .detach();
        cx.observe(&store, |this, _, cx| {
            this.follow(cx);
            cx.notify();
        })
        .detach();
        let source = store.read(cx).current_edit().unwrap_or_else(|| Edit {
            key: String::new(),
            name: String::new(),
            episode: String::new(),
            created_at: None,
            revision: None,
            timeline: Default::default(),
        });
        let mut dialog = Self {
            store,
            inline,
            prompt,
            seconds: 0,
            dialogue: true,
            source,
            offer: None,
            loading: false,
            checking: false,
            error: None,
            cancelled: false,
        };
        dialog.quote(cx);
        dialog
    }

    /// 检查器里的表单以方案的最新内容为准
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.inline || self.checking {
            return;
        }
        let Some(edit) = self.store.read(cx).current_edit_ref().filter(|edit| edit.key == self.source.key) else { return };
        if edit.timeline == self.source.timeline {
            return;
        }
        self.source = edit.clone();
        self.error = None;
        if self.offer.is_none() {
            self.quote(cx);
        }
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.cancelled = true;
        cx.emit(Close);
    }

    fn matches(&self, store: &AppStore) -> bool {
        store
            .current_edit_ref()
            .is_some_and(|edit| (self.source.key.is_empty() || self.source.key == edit.key) && self.source.timeline == edit.timeline)
    }

    fn quote(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.checking {
            return;
        }
        let store = self.store.read(cx);
        self.offer = None;
        if store.rough_footage().1 <= 0. {
            cx.notify();
            return;
        }
        let client = store.client.clone();
        self.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.edit_api(true).transcription_quote().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok(Ok(quote)) => this.offer = Some(quote),
                    Ok(Err(Error::Unauthorized)) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    _ => this.offer = None,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit(&mut self, footage: (usize, f64, f64), offer: Option<(i64, i64)>, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if self.loading || self.checking || store.editing.roughing || !self.matches(store) || footage != store.rough_footage() {
            return;
        }
        let seconds = self.seconds;
        let prompt = self.prompt.read(cx).value().trim().to_owned();
        let enabled = self.dialogue;
        let review = self.store.update(cx, |store, cx| store.review_rough_cut(offer, cx));
        self.checking = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = review.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                cx.notify();
                if this.cancelled || this.seconds != seconds || this.dialogue != enabled || this.prompt.read(cx).value().trim() != prompt {
                    return;
                }
                match result {
                    Ok(saved) => {
                        let store = this.store.read(cx);
                        if !this.matches(store) || footage != store.rough_footage() {
                            this.error = Some(t("canvasCuts.review"));
                            return;
                        }
                        if this.store.update(cx, |store, cx| store.rough_cut(saved, prompt, seconds, offer.is_some(), cx)) {
                            cx.emit(Close);
                        }
                    }
                    Err(Error::Unauthorized) => this.store.update(cx, |_, cx| cx.emit(SessionExpired)),
                    Err(error) => {
                        let conflict = matches!(error, Error::Status { status: 403 | 404 | 409, .. });
                        this.error = Some(match error {
                            Error::Server(message) if !message.is_empty() => message,
                            _ if conflict => t("canvasCuts.review"),
                            _ => t("canvas.cut.roughFailed"),
                        });
                        if conflict {
                            this.store.update(cx, |store, cx| store.refresh_canvas_cuts(cx));
                        } else if offer.is_some() {
                            this.dialogue = false;
                            this.quote(cx);
                        }
                    }
                }
            });
        })
        .detach();
    }
}

impl Render for RoughDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let store = self.store.read(cx);
        let (clips, seconds, longest) = store.rough_footage();
        let problem = if !self.matches(store) {
            Some(t("canvasCuts.review"))
        } else if clips == 0 {
            Some(t("errors.canvas.roughCutEmpty"))
        } else if clips > 60 {
            Some(t_with("errors.canvas.roughCutClips", &[("count", "60".into())]))
        } else if longest > 300.0 {
            Some(t_with("errors.generation.breakdownTooLong", &[("count", "5".into())]))
        } else if seconds > 600.0 {
            Some(t_with("errors.canvas.roughCutLong", &[("count", "10".into())]))
        } else {
            None
        };
        let blocked = problem.is_some() || self.loading || self.checking || store.editing.roughing;
        let entity = cx.entity();
        let duration = segmented(
            "cut-rough-target",
            p,
            TARGETS
                .into_iter()
                .map(|target| {
                    let label = if target == 0 {
                        t("canvas.cut.roughAny")
                    } else {
                        t_with("canvas.cut.roughSeconds", &[("count", target.to_string())])
                    };
                    (label, target == self.seconds, false)
                })
                .collect(),
            {
                let dialog = entity.clone();
                move |index, _, cx| {
                    dialog.update(cx, |this, cx| {
                        this.seconds = TARGETS[index];
                        cx.notify();
                    })
                }
            },
        );

        let mut offer = None;
        let speech = self.offer.as_ref().filter(|quote| quote.available && seconds > 0.0).map(|quote| {
            let credits = (seconds * quote.credits_per_minute as f64 / 60.0 - 1e-9).ceil().max(1.) as i64;
            let affordable = quote.usable >= credits;
            let dialogue = self.dialogue && affordable;
            if dialogue {
                offer = Some((quote.credits_per_minute, credits));
            }
            let dialog = entity.clone();
            div()
                .mt(px(20.))
                .pt(px(16.))
                .border_t_1()
                .border_color(p.border)
                .v_flex()
                .gap(px(6.))
                .child(
                    div()
                        .h_flex()
                        .items_center()
                        .gap(px(12.))
                        .t_body()
                        .when(!affordable, |row| row.opacity(0.48))
                        .child(div().flex_1().child(t("canvas.script.dialogue")))
                        .child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap_1()
                                .t_small()
                                .text_color(p.secondary)
                                .child(icon("credit-solid", 12, p.secondary))
                                .child(credits.to_string()),
                        )
                        .child(switch("cut-rough-dialogue", p, dialogue, move |_, cx| {
                            if affordable {
                                dialog.update(cx, |this, cx| {
                                    this.dialogue = !this.dialogue;
                                    this.error = None;
                                    cx.notify();
                                });
                            }
                        })),
                )
                .child(div().t_caption().text_color(if affordable { p.tertiary } else { p.warning }).child(t(if affordable {
                    "canvas.cut.roughDialogue"
                } else {
                    "common.notEnoughCredits"
                })))
        });
        let quote = if self.loading || self.checking {
            Some(div().mt(px(16.)).t_caption().text_color(p.secondary).child(t("canvas.addTo.loading")))
        } else if seconds > 0. && self.offer.is_none() {
            Some(
                div()
                    .mt(px(16.))
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().t_caption().text_color(p.warning).child(t("canvasCuts.quoteFailed")))
                    .child(
                        outline_button("cut-quote-retry", p, t("common.retry"), false)
                            .on_click(cx.listener(|this, _, _, cx| this.quote(cx))),
                    ),
            )
        } else {
            None
        };
        let label = t(if store.editing.roughing { "canvas.cut.roughBusy" } else { "canvas.cut.roughStart" });
        let start = solid_button("cut-rough-start", p, label, blocked).when(!blocked, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.submit((clips, seconds, longest), offer, cx);
            }))
        });
        let presets = div().h_flex().flex_wrap().gap(px(6.)).children(PRESETS.into_iter().enumerate().map(|(index, name)| {
            let text = t(name);
            div()
                .id(("rough-preset", index))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(p.surface_hover)
                .wash(p.alpha2)
                .t_caption()
                .text_color(p.secondary)
                .cursor_pointer()
                .child(text.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.prompt.update(cx, |input, cx| {
                        input.set_value(text.clone(), window, cx);
                        input.focus(window, cx);
                    });
                }))
        }));
        let fields = div()
            .v_flex()
            .child(
                div().rounded(px(12.)).bg(p.surface_hover).px(px(if self.inline { 4. } else { 12. })).py_2().child(
                    Textarea::new(&self.prompt).appearance(false).bordered(false).h(px(66.)).aria_label(t("canvas.cut.roughPrompt")),
                ),
            )
            .child(div().mt_2().child(presets))
            .child(div().mt(px(if self.inline { 14. } else { 20. })).mb_2().t_body().child(t("canvas.cut.roughLength")))
            .child(duration)
            .children(speech)
            .children(quote)
            .children(
                problem.or_else(|| self.error.clone()).map(|message| div().mt(px(16.)).t_caption().text_color(p.warning).child(message)),
            );
        if self.inline {
            return fields.child(div().mt(px(14.)).h_flex().child(start)).into_any_element();
        }
        let cancel = outline_button("cut-rough-cancel", p, t("common.cancel"), false)
            .on_click(cx.listener(|_, _, window, cx| leave_in(window, cx, |this, _, cx| this.cancel(cx))));
        let body = div()
            .v_flex()
            .key_context("RoughCutDialog")
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    leave_in(window, cx, |this, _, cx| this.cancel(cx));
                    cx.stop_propagation();
                }
            }))
            .child(div().t_title().child(t("canvas.cut.rough")))
            .child(div().mt(px(12.)).t_small().text_color(p.secondary).child(t("canvas.cut.roughNote")))
            .child(div().mt(px(20.)).child(fields))
            .child(div().mt(px(24.)).h_flex().justify_end().gap_2().child(cancel).child(start));
        modal(window, p, 480., 20., 32., body, move |window, cx| {
            entity.update(cx, |_, cx| leave_in(window, cx, |this, _, cx| this.cancel(cx)))
        })
        .into_any_element()
    }
}
