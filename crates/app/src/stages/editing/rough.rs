//! 画布主轨的智能粗剪

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::EditingStage;
use super::export::{modal, outline_button, segmented, solid_button, switch};
use super::widgets::{Tip as _, pill};
use crate::i18n::{t, t_with};
use crate::store::AppStore;
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::icon;

const TARGETS: [u32; 5] = [0, 15, 30, 60, 90];

pub(in crate::stages) struct RoughDialog {
    store: Entity<AppStore>,
    prompt: Entity<TextareaState>,
    seconds: u32,
    dialogue: bool,
}

struct Close;

impl EventEmitter<Close> for RoughDialog {}

impl EditingStage {
    pub(super) fn rough_button(&self, p: Palette, cx: &Context<Self>) -> AnyElement {
        let store = self.store.read(cx);
        let busy = store.editing.roughing;
        let disabled = busy || store.rough_footage().0 == 0;
        let label = t(if busy { "canvas.cut.roughBusy" } else { "canvas.cut.rough" });
        pill("cut-rough", self.rough.is_some(), p)
            .tip(label.clone())
            .when(busy, |button| {
                button.child(icon("progress-ring", 16, p.accent).with_animation(
                    "cut-rough-progress",
                    Animation::new(std::time::Duration::from_millis(900)).repeat(),
                    |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
                ))
            })
            .when(!busy, |button| button.child(icon("enhance", 16, p.secondary)))
            .child(div().min_w_0().truncate().child(label))
            .when(disabled, |button| button.opacity(0.48).cursor_default())
            .when(!disabled, |button| {
                button.on_click(cx.listener(|this, _, window, cx| {
                    this.store.update(cx, |store, cx| {
                        store.editing.playing = false;
                        store.load_quote(cx);
                        cx.notify();
                    });
                    let prompt = cx.new(|cx| TextareaState::new(window, cx).rows(3).placeholder(t("canvas.cut.roughPlaceholder")));
                    prompt.update(cx, |state, cx| state.focus(window, cx));
                    let dialog = cx.new(|cx| {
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
                        cx.observe(&this.store, |_, _, cx| cx.notify()).detach();
                        RoughDialog { store: this.store.clone(), prompt, seconds: 0, dialogue: true }
                    });
                    cx.subscribe(&dialog, |this, _, _: &Close, cx| {
                        this.rough = None;
                        cx.notify();
                    })
                    .detach();
                    this.rough = Some(dialog);
                    cx.notify();
                }))
            })
            .into_any_element()
    }

    pub(super) fn rough_view(&self, _cx: &Context<Self>) -> Option<AnyElement> {
        self.rough.clone().map(|dialog| dialog.into_any_element())
    }
}

impl Render for RoughDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let store = self.store.read(cx);
        let (clips, seconds, longest) = store.rough_footage();
        let problem = if clips == 0 {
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
        let blocked = problem.is_some() || store.editing.roughing;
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

        let mut dialogue = false;
        let speech = store.editing.quote.as_ref().filter(|quote| quote.available && seconds > 0.0).map(|quote| {
            let credits = (seconds * quote.credits_per_minute as f64 / 60.0 - 1e-9).ceil().max(1.) as i64;
            let affordable = quote.usable >= credits;
            dialogue = self.dialogue && affordable;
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
        let cancel = outline_button("cut-rough-cancel", p, t("common.cancel"), false).on_click(cx.listener(|_, _, _, cx| cx.emit(Close)));
        let start = solid_button("cut-rough-start", p, t("canvas.cut.roughStart"), blocked).when(!blocked, |button| {
            button.on_click(cx.listener(move |this, _, _, cx| {
                let prompt = this.prompt.read(cx).value().to_string();
                this.store.update(cx, |store, cx| store.rough_cut(prompt.trim().to_owned(), this.seconds, dialogue, cx));
                cx.emit(Close);
            }))
        });
        let body =
            div()
                .v_flex()
                .key_context("RoughCutDialog")
                .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        cx.emit(Close);
                    }
                    cx.stop_propagation();
                }))
                .child(div().t_title().child(t("canvas.cut.rough")))
                .child(div().mt(px(12.)).t_small().text_color(p.secondary).child(t("canvas.cut.roughNote")))
                .child(div().mt(px(20.)).rounded(px(12.)).bg(p.surface_hover).px_3().py_2().child(
                    Textarea::new(&self.prompt).appearance(false).bordered(false).h(px(66.)).aria_label(t("canvas.cut.roughPrompt")),
                ))
                .child(div().mt(px(20.)).mb_2().t_body().child(t("canvas.cut.roughLength")))
                .child(duration)
                .children(speech)
                .children(problem.map(|message| div().mt(px(16.)).t_caption().text_color(p.warning).child(message)))
                .child(div().mt(px(24.)).h_flex().justify_end().gap_2().child(cancel).child(start));
        modal(window, p, 480., 20., 32., body, move |_, cx| entity.update(cx, |_, cx| cx.emit(Close)))
    }
}
