//! 代码成片的预览、播放位置和输出设置

use super::*;
use crate::canvas::surface::tool;
use crate::workspace::chrome;
use shotpoet_motion::{MAX_SECONDS, RATIOS};

fn caption(label: &str, p: Palette) -> Div {
    div().flex_none().t_caption_strong().text_color(p.secondary).child(t(label))
}

impl Canvas {
    fn motion_settings(&self, studio: &Studio, editable: bool, p: Palette, cx: &Context<Self>) -> AnyElement {
        let settings = &studio.settings;
        let edit = self.inspector.active.as_ref();
        let owner = self.owner();
        let writing = studio.writing;
        let written = studio.source.written();
        let disabled = !editable || writing || studio.progress.is_some();
        let mut side = div().id("motion-sidebar").flex_1().min_h_0().v_flex().overflow_y_scroll().gap(px(14.)).p(px(18.));
        if owner {
            let request = &studio.request;
            let count = request.read(cx).value().trim().chars().count();
            let too_long = if count == 0 && !written {
                edit.is_some_and(|e| string(&e.value["text"]).trim().chars().count() > 2000)
            } else {
                count > 2000
            };
            side = side
                .child(
                    div()
                        .v_flex()
                        .flex_none()
                        .gap(px(8.))
                        .child(caption(if written { "canvasMotion.change" } else { "canvasMotion.describe" }, p))
                        .child(
                            div()
                                .relative()
                                .rounded(px(12.))
                                .bg(p.alpha1)
                                .p(px(9.))
                                .when(request.read(cx).value().is_empty(), |d| {
                                    d.child(
                                        div().absolute().top(px(12.)).left(px(15.)).right(px(12.)).t_body().text_color(p.tertiary).child(
                                            t(if written { "canvasMotion.changePlaceholder" } else { "canvasMotion.describePlaceholder" }),
                                        ),
                                    )
                                })
                                .child(Textarea::new(request).appearance(false).bordered(false).h(px(96.)).disabled(disabled)),
                        )
                        .when(too_long, |d| d.child(div().t_caption().text_color(p.warning).child(t("canvasMotion.requestLimit"))))
                        .child(
                            button::dark(
                                "motion-write",
                                t(if writing {
                                    "canvasMotion.writing"
                                } else if written {
                                    "canvasMotion.rewrite"
                                } else {
                                    "canvasMotion.write"
                                }),
                            )
                            .fill()
                            .disabled(
                                disabled
                                    || self.busy
                                    || self.loading
                                    || self.failed
                                    || edit.is_none_or(|e| !studio.can_write(e, cx) || e.save_error.is_some() || e.composing(cx)),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.write_motion(cx))),
                        ),
                )
                .child(div().h(px(1.)).flex_none().bg(p.border));
        }
        let ratio = div().h_flex().gap(px(4.)).flex_none().children(RATIOS.into_iter().map(|r| {
            let selected = r == settings.ratio;
            div()
                .id(r)
                .flex_1()
                .h(px(31.))
                .h_flex()
                .items_center()
                .justify_center()
                .t_small()
                .tabular()
                .rounded(px(8.))
                .bg(if selected { p.primary } else { p.alpha1 })
                .text_color(if selected { p.inverse } else { p.secondary })
                .child(r)
                .when(!disabled && !selected, |b| {
                    b.cursor_pointer().hover(|b| b.bg(p.alpha2)).on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(studio) = &this.inspector.motion {
                            let settings = Settings { ratio: r, ..studio.settings };
                            this.edit_settings(settings, window, cx);
                        }
                    }))
                })
        }));
        let seconds = settings.seconds;
        let step = |delta: i32| {
            cx.listener(move |this: &mut Canvas, _: &ClickEvent, window, cx| {
                if let Some(studio) = &this.inspector.motion {
                    let seconds = studio.settings.seconds.saturating_add_signed(delta).clamp(1, MAX_SECONDS);
                    this.edit_settings(Settings { seconds, ..studio.settings }, window, cx);
                }
            })
        };
        side = side.child(caption("common.ratio", p)).child(ratio).child(
            div()
                .h_flex()
                .flex_none()
                .items_center()
                .gap(px(9.))
                .child(caption("common.duration", p))
                .child(div().flex_1())
                .child(button::outline("motion-less", "−").small().disabled(disabled || seconds <= 1).on_click(step(-1)))
                .child(
                    div()
                        .t_body()
                        .tabular()
                        .min_w(px(54.))
                        .text_center()
                        .child(t_with("canvas.director.secondsValue", &[("count", seconds.to_string())])),
                )
                .child(button::outline("motion-more", "+").small().disabled(disabled || seconds >= MAX_SECONDS).on_click(step(1))),
        );
        if !studio.source.images.is_empty() {
            side = side.child(
                div().t_caption().text_color(p.secondary).child(t_with("canvasMotion.images", &[("count", studio.images().to_string())])),
            );
        }
        let mut panel = div().w(px(330.)).flex_none().v_flex().h_full().border_l_1().border_color(p.border).child(side);
        if owner {
            let (width, height) = settings.size(false);
            let mut footer = div().v_flex().flex_none().p(px(18.)).gap(px(10.)).border_t_1().border_color(p.border).child(
                div()
                    .t_caption()
                    .tabular()
                    .text_color(p.secondary)
                    .child(format!("MP4 · {width} × {height} · {} fps", shotpoet_motion::FPS)),
            );
            if let Some(progress) = studio.progress {
                let label = if studio.uploading {
                    t("canvasMotion.uploading")
                } else {
                    t_with("canvasMotion.rendering", &[("percent", progress.to_string())])
                };
                footer = footer
                    .child(
                        div()
                            .h(px(4.))
                            .bg(p.alpha2)
                            .rounded_full()
                            .child(div().h_full().rounded_full().w(relative(progress as f32 / 100.)).bg(p.accent)),
                    )
                    .child(div().h_flex().items_center().gap(px(8.)).child(div().flex_1().t_body().child(label)).when(
                        !studio.uploading,
                        |b| {
                            b.child(
                                button::outline("motion-cancel", t("common.cancel"))
                                    .small()
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel_motion(false, cx))),
                            )
                        },
                    ));
            } else {
                footer = footer.child(
                    button::primary("motion-export", t("canvasMotion.render"))
                        .fill()
                        .disabled(!written || disabled || !self.motion_saved())
                        .on_click(cx.listener(|this, _, _, cx| this.start_motion(false, cx))),
                );
            }
            panel = panel.child(footer);
        }
        panel.into_any_element()
    }

    fn scrub_motion(&mut self, x: Pixels, cx: &mut Context<Self>) {
        let Some(s) = &mut self.inspector.motion else { return };
        if !s.drag || s.frame.is_none() {
            return;
        }
        let bounds = s.bounds.get();
        let part = f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.);
        s.seek(f64::from(part) * f64::from(s.settings.seconds), false);
        cx.notify();
    }

    fn motion_preview(&self, s: &Studio, p: Palette, cx: &Context<Self>) -> Div {
        let showing = s.frame.is_some();
        let busy = s.progress.is_some() || s.writing;
        let playing = s.playing();
        let mut screen = div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .justify_center()
            .items_center()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(p.background);
        if let Some(frame) = &s.frame {
            screen = screen.child(img(frame.clone()).size_full().object_fit(ObjectFit::Contain));
        } else {
            let mut state = div().v_flex().items_center().gap(px(14.)).px(px(30.)).t_body().text_center().text_color(p.secondary);
            if let Some(error) = &s.error {
                state = state.child(div().max_h(px(72.)).overflow_hidden().text_color(p.warning).child(error.clone()));
            }
            if !s.source.written() {
                state = state.child(t("canvasMotion.empty"));
            } else if s.job.is_some() || busy {
                state = state.child(if s.uploading {
                    t("canvasMotion.uploading")
                } else if let Some(percent) = s.progress {
                    t_with("canvasMotion.rendering", &[("percent", percent.to_string())])
                } else if s.writing {
                    t("canvasMotion.writing")
                } else {
                    t("canvasMotion.preparing")
                });
            } else {
                state = state.child(
                    button::dark("motion-preview", t("canvasMotion.preview"))
                        .icon("play")
                        .on_click(cx.listener(|this, _, _, cx| this.start_motion(true, cx))),
                );
            }
            screen = screen.child(state);
        }
        let ratio = relative((s.time / f64::from(s.settings.seconds)).clamp(0., 1.) as f32);
        let track = div()
            .id("motion-track")
            .relative()
            .flex_1()
            .h(px(30.))
            .h_flex()
            .items_center()
            .child(s.bounds.track())
            .child(
                div()
                    .relative()
                    .h(px(4.))
                    .w_full()
                    .rounded_full()
                    .bg(p.alpha2)
                    .child(div().h_full().rounded_full().w(ratio).bg(p.accent))
                    .child(div().absolute().size(px(12.)).left(ratio).ml(px(-6.)).top(px(-4.)).rounded_full().bg(p.accent)),
            )
            .when(showing, |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        this.focus.focus(window, cx);
                        if let Some(s) = &mut this.inspector.motion {
                            s.drag = true;
                        }
                        this.scrub_motion(event.position.x, cx);
                    }),
                )
            });
        let control = if playing { ("pause", "canvasMotion.pause") } else { ("play", "canvasMotion.play") };
        let bar = div()
            .h_flex()
            .flex_none()
            .items_center()
            .gap(px(14.))
            .when(!showing, |d| d.opacity(0.46))
            .child(tool("motion-play", control.0, control.1, false, p).when(showing, |d| {
                d.on_click(cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(s) = &mut this.inspector.motion {
                        s.seek(s.time, !s.playing());
                        cx.notify();
                    }
                }))
            }))
            .child(track)
            .child(div().t_caption().text_color(p.secondary).tabular().child(format!("{:.1} / {:.1}", s.time, s.settings.seconds as f64)));
        div().v_flex().flex_1().min_h_0().gap(px(8.)).child(screen).child(bar)
    }

    pub(in crate::canvas) fn motion_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(id) = &self.inspector.motion_new {
            if self.selected.as_slice() == [id.as_str()] && self.node(id).is_some() {
                self.inspector.motion_new = None;
                self.open_motion(window, cx);
            } else if !self.busy {
                self.inspector.motion_new = None;
            }
        }
        let id = self.inspector.motion.as_ref()?.source.node.clone();
        let Some(node) = self.node(&id).filter(|n| n["kind"] == "text" && !self.denied).cloned() else {
            self.close_motion(window, cx);
            return None;
        };
        self.bind_editor(&node, window, cx);
        if let Some(edit) = &mut self.inspector.active {
            edit.motion = true;
        }
        let source = self.motion_source()?;
        let editable = !self.read_only && !self.locked(&node);
        let studio = self.inspector.motion.as_mut()?;
        if !self.busy {
            studio.writing = false;
        }
        self.inspector.motion_requests.entry(id).or_insert_with(|| {
            studio.request.update(cx, |s, cx| s.set_value("", window, cx));
            studio.request.clone()
        });
        if source != studio.source {
            let active = studio.progress.is_some();
            if source.written() || studio.source.written() {
                studio.settings = Settings::read(&source.code);
            }
            studio.source = source;
            studio.images = None;
            studio.stop(cx);
            studio.error = active.then(|| t("canvasMotion.changed"));
        }
        let edit = self.inspector.active.as_ref()?;
        let p = cx.theme();
        let locked = studio.progress.is_some() || studio.writing;
        let title = string(&edit.value["name"]).to_owned();
        let header = div()
            .h_flex()
            .items_center()
            .h(px(chrome::TITLE_BAR))
            .px(px(12.))
            .gap(px(12.))
            .flex_none()
            .child(chrome::traffic_lights())
            .child(div().t_body_strong().child(t("canvasMotion.title")))
            .child(div().t_small().min_w_0().truncate().text_color(p.secondary).child(title))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag))
            .child(
                tool("motion-close", "close", "common.close", false, p)
                    .when(studio.progress.is_some(), |d| d.opacity(0.36))
                    .on_click(cx.listener(|this, _, window, cx| this.end_motion(window, cx))),
            )
            .child(chrome::window_controls());
        let height = (f32::from(window.viewport_size().height) * 0.32).clamp(124., 368.);
        let code = div()
            .v_flex()
            .flex_none()
            .gap(px(8.))
            .child(caption(if studio.source.written() { "canvasMotion.code" } else { "canvasMotion.sourceText" }, p))
            .child(
                div()
                    .h(px(height))
                    .rounded(px(12.))
                    .bg(p.alpha1)
                    .p(px(10.))
                    .font_family(if cfg!(target_os = "macos") { "Menlo" } else { "monospace" })
                    .child(Textarea::new(&edit.editor).h(px(height - 20.)).appearance(false).bordered(false).disabled(!editable || locked)),
            )
            .children(edit.withheld().map(|text| div().t_caption().text_color(p.warning).child(text)));
        let mut body = div().size_full().v_flex().bg(p.surface).text_color(p.primary).track_focus(&self.focus).child(header);
        if edit.save_error.is_some() {
            body = body.child(self.conflict(edit, cx));
        }
        let studio = self.inspector.motion.as_ref()?;
        Some(
            body.child(
                div()
                    .h_flex()
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(p.border)
                    .child(
                        div()
                            .v_flex()
                            .p(px(18.))
                            .gap(px(14.))
                            .h_full()
                            .flex_1()
                            .min_w_0()
                            .child(self.motion_preview(studio, p, cx))
                            .child(code),
                    )
                    .child(self.motion_settings(studio, editable, p, cx)),
            )
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.scrub_motion(e.position.x, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(s) = &mut this.inspector.motion {
                        s.drag = false;
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    if let Some(s) = &mut this.inspector.motion {
                        s.drag = false;
                    }
                }),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let Some(s) = &mut this.inspector.motion else { return };
                let key = &event.keystroke;
                match key.key.as_str() {
                    "escape" if s.progress.is_some() && !s.uploading => this.cancel_motion(false, cx),
                    "escape" => this.end_motion(window, cx),
                    "space" if this.focus.is_focused(window) && s.frame.is_some() => {
                        s.seek(s.time, !s.playing());
                        cx.notify();
                    }
                    "left" | "right" if this.focus.is_focused(window) && s.frame.is_some() => {
                        let step = if key.modifiers.shift { 1. } else { 1. / f64::from(shotpoet_motion::FPS) };
                        s.seek(s.time + if key.key == "left" { -step } else { step }, false);
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .into_any_element(),
        )
    }
}
