//! 剪辑列表与编辑器共用的工程名称和视频规格

use gpui_kit::component::input::{InputEvent, InputState};
use shotpoet_exporter::{Resolution, frame_size};

use super::*;
use crate::store::EditFormat;
use crate::ui::{dialog, field, segmented::segmented};

const RATIOS: [(&str, f64); 5] = [("16:9", 16. / 9.), ("9:16", 9. / 16.), ("1:1", 1.), ("4:3", 4. / 3.), ("3:4", 3. / 4.)];
const SIZES: [(&str, Resolution); 4] =
    [("720p", Resolution::P720), ("1080p", Resolution::P1080), ("2K", Resolution::K2), ("4K", Resolution::K4)];

#[derive(Clone)]
pub(super) struct Draft {
    pub name: String,
    ratio: usize,
    size: usize,
    pub fps: u32,
}

impl Draft {
    pub fn format(&self) -> EditFormat {
        let (label, ratio) = RATIOS[self.ratio];
        EditFormat { ratio, ratio_label: label.into(), resolution: SIZES[self.size].0.into() }
    }
}

pub(super) enum Decision {
    Save(Draft),
    Cancel,
}

pub(super) struct ProjectForm {
    input: Entity<InputState>,
    focus: FocusHandle,
    draft: Draft,
    original: Option<String>,
    names: Vec<String>,
}

impl EventEmitter<Decision> for ProjectForm {}

impl ProjectForm {
    pub fn new(names: Vec<String>, original: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name = original.clone().unwrap_or_else(|| {
            let base = t("nav.editing");
            (1..).map(|i| format!("{base} {i}")).find(|name| !names.contains(name)).unwrap()
        });
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(name.clone())
                .validate(|text, _| text.chars().count() <= 120 && !text.contains(char::is_control))
        });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, _, cx| match event {
            InputEvent::Change => {
                this.draft.name = input.read(cx).value().trim().to_owned();
                cx.notify();
            }
            InputEvent::PressEnter { .. } => this.submit(cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        let draft = Draft { name, ratio: 0, size: 1, fps: 30 };
        Self { input, focus: cx.focus_handle(), draft, names, original }
    }

    fn duplicate(&self) -> bool {
        !self.unchanged() && self.names.contains(&self.draft.name)
    }

    fn unchanged(&self) -> bool {
        self.original.as_ref() == Some(&self.draft.name)
    }

    fn valid(&self) -> bool {
        !self.draft.name.is_empty() && !self.duplicate() && !self.unchanged()
    }

    fn submit(&self, cx: &mut Context<Self>) {
        if self.valid() {
            cx.emit(Decision::Save(self.draft.clone()));
        }
    }
}

impl Render for ProjectForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let rename = self.original.is_some();
        let size = cx.weak_entity();
        let fps = cx.weak_entity();
        let close = cx.weak_entity();
        let (width, height) = frame_size(RATIOS[self.draft.ratio].1, SIZES[self.draft.size].1);
        let label = |key: &str| div().mt(px(18.)).mb(px(8.)).t_body_strong().child(t(key));
        let panel = div()
            .id("studio-project-form")
            .track_focus(&self.focus)
            .v_flex()
            .w(px(476.))
            .p(px(24.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(Decision::Cancel);
                    cx.stop_propagation();
                } else if event.keystroke.key == "enter" && !this.input.read(cx).focus_handle(cx).is_focused(window) {
                    this.submit(cx);
                    cx.stop_propagation();
                }
            }))
            .child(div().t_title().child(t(if rename { "studio.rename" } else { "studio.newProject" })))
            .child(label("studio.name"))
            .child(field::input(&self.input, window, cx))
            .when(self.duplicate(), |d| d.child(div().mt_1().t_small().text_color(p.warning).child(t("studio.duplicate"))))
            .when(!rename, |d| {
                d.child(label("agent.workspace.ratio"))
                    .child(div().h_flex().gap_2().children(RATIOS.iter().enumerate().map(|(index, &(label, ratio))| {
                        let chosen = self.draft.ratio == index;
                        let tint = if chosen { p.accent } else { p.secondary };
                        let scale = 22. / (ratio as f32).max(1.);
                        div()
                            .id(("studio-ratio", index))
                            .flex_1()
                            .min_w_0()
                            .v_flex()
                            .items_center()
                            .justify_center()
                            .h(px(62.))
                            .gap_1()
                            .rounded(px(12.))
                            .border_1()
                            .border_color(if chosen { p.accent } else { p.border })
                            .bg(if chosen { p.surface.blend(p.accent.opacity(0.09)) } else { p.surface })
                            .when(!chosen, |b| b.hover(|h| h.bg(p.surface_hover).border_color(p.border_strong)))
                            .cursor_pointer()
                            .child(
                                div().h(px(22.)).h_flex().items_center().child(
                                    div()
                                        .w(px((ratio as f32 * scale).round()))
                                        .h(px(scale.round()))
                                        .rounded(px(3.))
                                        .border(px(1.5))
                                        .border_color(tint)
                                        .when(chosen, |rect| rect.bg(tint.opacity(0.15))),
                                ),
                            )
                            .child(div().t_small().text_color(if chosen { p.primary } else { p.secondary }).child(label))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                window.focus(&this.focus, cx);
                                this.draft.ratio = index;
                                cx.notify();
                            }))
                    })))
                    .child(
                        div()
                            .mt(px(18.))
                            .mb(px(8.))
                            .h_flex()
                            .items_center()
                            .justify_between()
                            .child(div().t_body_strong().child(t("agent.workspace.resolution")))
                            .child(div().t_small().text_color(p.secondary).child(format!("{width} × {height}"))),
                    )
                    .child(segmented(
                        "studio-resolution",
                        SIZES.iter().enumerate().map(|(i, (v, _))| (i, (*v).into())).collect(),
                        &self.draft.size,
                        cx,
                        move |value, window, cx| {
                            let _ = size.update(cx, |this, cx| {
                                window.focus(&this.focus, cx);
                                this.draft.size = value;
                                cx.notify();
                            });
                        },
                    ))
                    .child(label("studio.frameRate"))
                    .child(segmented(
                        "studio-fps",
                        [24, 25, 30, 50, 60].into_iter().map(|n| (n, n.to_string().into())).collect(),
                        &self.draft.fps,
                        cx,
                        move |value, window, cx| {
                            let _ = fps.update(cx, |this, cx| {
                                window.focus(&this.focus, cx);
                                this.draft.fps = value;
                                cx.notify();
                            });
                        },
                    ))
            })
            .child(
                div()
                    .mt(px(24.))
                    .h_flex()
                    .items_center()
                    .justify_end()
                    .gap_2()
                    .child(
                        button::outline("studio-form-cancel", t("common.cancel"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Decision::Cancel))),
                    )
                    .child(
                        button::dark("studio-form-save", t(if rename { "common.save" } else { "studio.create" }))
                            .disabled(!self.valid())
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );
        dialog::modal(window, p, panel, move |_, cx| {
            let _ = close.update(cx, |_, cx| cx.emit(Decision::Cancel));
        })
    }
}
