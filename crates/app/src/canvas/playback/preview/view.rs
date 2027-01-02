//! 预览的翻页、缩放与手势

use super::*;
use crate::canvas::surface::tool;

impl Gallery {
    pub(super) fn reset(&mut self) {
        self.zoom = 1.;
        self.pan = (0., 0.);
        self.drag = None;
    }

    fn close(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        let id = cx.entity_id();
        let _ = self.parent.update(cx, |canvas, cx| {
            if canvas.viewer.as_ref().is_some_and(|view| view.entity_id() == id) {
                canvas.viewer = None;
                cx.notify();
            }
        });
    }

    fn move_to(&mut self, direction: isize, cx: &mut Context<Self>) {
        if let Some(next) = self.index.checked_add_signed(direction).filter(|n| *n < self.items.len()) {
            self.show(next, cx);
        }
    }

    fn add_to_canvas(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let item = &self.items[self.index];
        let id = cx.entity_id();
        if let Some(player) = &self.player {
            player.update(cx, |face, cx| face.suspend(cx));
        }
        let _ = self.parent.update(cx, |canvas, cx| {
            if canvas.viewer.as_ref().is_some_and(|v| v.entity_id() == id) {
                canvas.transfer_output(&item.track.node, item.index, &item.track.asset, window, cx);
            }
        });
    }

    pub(super) fn load_info(&self, cx: &mut Context<Self>) {
        let item = &self.items[self.index];
        if !self.info || item.track.asset.is_empty() {
            return;
        }
        let parent = self.parent.clone();
        let viewer = cx.entity_id();
        let path = item.track.path.clone();
        cx.defer(move |cx| {
            let _ = parent.update(cx, |canvas, cx| {
                if canvas.viewer.as_ref().is_some_and(|view| view.entity_id() == viewer) {
                    canvas.fetch_info_size(path, cx);
                }
            });
        });
    }

    fn toggle_info(&mut self, cx: &mut Context<Self>) {
        self.info = !self.info;
        self.load_info(cx);
        cx.notify();
    }

    fn magnify(&mut self, factor: f32, at: XY, cx: &mut Context<Self>) {
        if self.player.is_some() {
            return;
        }
        let zoom = (self.zoom * factor).clamp(0.25, 64.);
        let ratio = zoom / self.zoom;
        self.pan = (at.0 + (self.pan.0 - at.0) * ratio, at.1 + (self.pan.1 - at.1) * ratio);
        self.zoom = zoom;
        self.drag = None;
        cx.notify();
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let mods = event.keystroke.modifiers;
        if mods.platform || mods.control || mods.alt {
            return;
        }
        match event.keystroke.key.as_str() {
            "left" => self.move_to(-1, cx),
            "right" => self.move_to(1, cx),
            "i" if !event.is_held => self.toggle_info(cx),
            "space" | "m" if !event.is_held => {
                if let Some(player) = &self.player {
                    let action = if event.keystroke.key == "space" { Action::Toggle } else { Action::Mute };
                    player.update(cx, |face, cx| face.command(action, cx));
                }
            }
            "=" | "+" => self.magnify(1.25, (0., 0.), cx),
            "-" => self.magnify(0.8, (0., 0.), cx),
            "0" => self.reset(),
            _ => return,
        }
        cx.notify();
    }

    fn details(&self, height: f32, p: Palette, cx: &App) -> Option<AnyElement> {
        let item = &self.items[self.index];
        if !self.info || item.track.asset.is_empty() {
            return None;
        }
        let parent = self.parent.upgrade()?;
        let canvas = parent.read(cx);
        let node = canvas.node(&item.track.node)?;
        let out = outputs(node).get(item.index)?;
        Some(
            div()
                .id("preview-details")
                .absolute()
                .top(px(62.))
                .right(px(16.))
                .w(px(312.))
                .max_h(px((height - 120.).max(80.)))
                .overflow_y_scroll()
                .occlude()
                .rounded(px(16.))
                .bg(p.surface)
                .shadow(p.popover())
                .p(px(16.))
                .child(canvas.info_table(node, out, None, cx))
                .into_any_element(),
        )
    }

    fn zoom_bar(&self, scale: f32, p: Palette, cx: &Context<Self>) -> Div {
        div().absolute().bottom(px(12.)).left_0().right_0().h_flex().justify_center().child(
            div()
                .h_flex()
                .items_center()
                .occlude()
                .rounded(px(12.))
                .bg(p.surface)
                .shadow(p.popover())
                .child(tool("preview-fit", "fit", "detail.zoomToFit", false, p).on_click(cx.listener(|this, _, _, cx| {
                    this.reset();
                    cx.notify();
                })))
                .child(
                    tool("preview-minus", "minus", "canvas.hud.zoomOut", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.magnify(0.8, (0., 0.), cx))),
                )
                .child(
                    div()
                        .id("preview-size")
                        .w(px(60.))
                        .text_center()
                        .t_caption()
                        .cursor_pointer()
                        .child(format!("{:.0}%", scale * 100.))
                        .tooltip(ui::tooltip::text(t("canvas.menu.actualSize")))
                        .on_click(cx.listener(move |this, _, _, cx| this.magnify(1. / scale, (0., 0.), cx))),
                )
                .child(
                    tool("preview-plus", "plus", "canvas.hud.zoomIn", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.magnify(1.25, (0., 0.), cx))),
                ),
        )
    }

    fn picture(&self, frame: Div, center: XY, cx: &Context<Self>) -> AnyElement {
        frame
            .id("preview-picture")
            .cursor(if self.drag.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, _, cx| {
                    if e.click_count >= 2 {
                        this.reset();
                    } else {
                        this.drag = Some((e.position, this.pan));
                    }
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                let delta = event.delta.pixel_delta(window.line_height());
                let at = (f32::from(event.position.x) - center.0, f32::from(event.position.y) - center.1);
                if event.modifiers.platform || event.modifiers.control || matches!(event.delta, ScrollDelta::Lines(_)) {
                    this.magnify((f32::from(delta.y) * 0.006).exp(), at, cx);
                } else {
                    this.pan.0 += f32::from(delta.x);
                    this.pan.1 += f32::from(delta.y);
                    cx.notify();
                }
                cx.stop_propagation();
            }))
            .on_pinch(cx.listener(move |this, event: &PinchEvent, _, cx| {
                let at = (f32::from(event.position.x) - center.0, f32::from(event.position.y) - center.1);
                this.magnify(1. + event.delta, at, cx);
                cx.stop_propagation();
            }))
            .when(self.loading.is_some() && self.items[self.index].thumbnail.is_none(), |frame| {
                frame.child(div().t_caption().text_color(cx.theme().secondary).child(t("canvas.addTo.loading")))
            })
            .when(self.failed, |frame| {
                frame.child(
                    div().v_flex().items_center().gap(px(10.)).t_caption().child(t("canvasLibrary.previewFailed")).child(
                        button::outline("preview-retry", t("common.retry"))
                            .icon("retry")
                            .on_click(cx.listener(|this, _, _, cx| this.show(this.index, cx))),
                    ),
                )
            })
            .into_any_element()
    }
}

impl Render for Gallery {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let viewport = window.viewport_size();
        let (w, h) = (f32::from(viewport.width), f32::from(viewport.height));
        let lead = crate::workspace::chrome::lead(window).max(px(16.));
        let item = &self.items[self.index];
        let gap = if self.items.len() > 1 { 64. } else { 24. };
        let available = ((w - 2. * gap).max(1.), (h - 124.).max(1.));
        let (iw, ih) = if self.failed {
            (300., 168.)
        } else if item.track.audio {
            (600., 196.)
        } else if item.size.0 > 0. && item.size.1 > 0. {
            item.size
        } else {
            (1280., 720.)
        };
        let fit = (available.0 / iw).min(available.1 / ih);
        let scale = self.zoom * if self.player.is_some() && !item.track.audio { fit } else { fit.min(1.) };
        let (width, height) = (iw * scale, ih * scale);
        let clamp = |value: f32, delta: f32| value.clamp(-delta.max(0.) / 2., delta.max(0.) / 2.);
        self.pan.0 = clamp(self.pan.0, width - available.0);
        self.pan.1 = clamp(self.pan.1, height - available.1);
        let mut frame = div()
            .absolute()
            .left(px((w - width) / 2. + self.pan.0))
            .top(px((h - height) / 2. + self.pan.1))
            .w(px(width))
            .h(px(height))
            .rounded(px(16.))
            .overflow_hidden()
            .occlude()
            .bg(p.surface)
            .flex()
            .justify_center()
            .items_center()
            .when_some(self.image.clone().or_else(|| item.thumbnail.clone()), |frame, image| {
                frame.child(img(image).absolute().inset_0().rounded(px(16.)).size_full().object_fit(ObjectFit::Contain))
            });
        let media = if let Some(player) = &self.player {
            if player.read(cx).ui.size != (width, height) {
                player.update(cx, |face, cx| {
                    face.ui.size = (width, height);
                    cx.notify();
                });
            }
            frame = frame.child(player.clone().cached(StyleRefinement::default().size_full()));
            frame.into_any_element()
        } else {
            self.picture(frame, (w / 2., h / 2.), cx)
        };

        div()
            .id("preview-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .overflow_hidden()
            .bg(Rgba { a: 0.82, ..p.overlay_image })
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if let Some((start, base)) = this.drag {
                    this.pan = (base.0 + f32::from(e.position.x - start.x), base.1 + f32::from(e.position.y - start.y));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .child(div().id("preview-backdrop").absolute().inset_0().on_click(cx.listener(Self::close)))
            .child(media)
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .left(lead)
                    .max_w(px((w - f32::from(lead) - 156.).max(64.)))
                    .h(px(34.))
                    .px(px(12.))
                    .rounded(px(12.))
                    .bg(p.surface)
                    .occlude()
                    .h_flex()
                    .items_center()
                    .gap(px(12.))
                    .text_color(p.primary)
                    .when(self.items.len() > 1, |bar| {
                        bar.child(div().t_caption().text_color(p.secondary).flex_none().child(format!(
                            "{} / {}",
                            self.index + 1,
                            self.items.len()
                        )))
                    })
                    .child(div().t_body_strong().truncate().child(item.label.clone())),
            )
            .child(
                div()
                    .absolute()
                    .top(px(12.))
                    .right(px(16.))
                    .h_flex()
                    .items_center()
                    .occlude()
                    .rounded(px(12.))
                    .bg(p.surface)
                    .when(!item.track.asset.is_empty() && self.parent.upgrade().is_some_and(|c| c.read(cx).can_import(cx)), |bar| {
                        bar.child(
                            tool("preview-transfer", "nav-canvas", "canvas.addTo.title", false, p)
                                .on_click(cx.listener(Self::add_to_canvas)),
                        )
                    })
                    .when(!item.track.asset.is_empty(), |bar| {
                        bar.child(
                            tool("preview-info", "info", "common.info", self.info, p)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_info(cx))),
                        )
                    })
                    .child(tool("preview-close", "close", "common.close", false, p).on_click(cx.listener(Self::close))),
            )
            .when(self.index > 0, |el| {
                el.child(
                    div().absolute().left(px(14.)).top(px(h / 2. - 17.)).occlude().rounded(px(12.)).bg(p.surface).child(
                        tool("preview-prev", "chevron-left", "common.previousItem", false, p)
                            .on_click(cx.listener(|this, _, _, cx| this.move_to(-1, cx))),
                    ),
                )
            })
            .when(self.index + 1 < self.items.len(), |el| {
                el.child(
                    div().absolute().right(px(14.)).top(px(h / 2. - 17.)).occlude().rounded(px(12.)).bg(p.surface).child(
                        tool("preview-next", "chevron-right", "common.nextItem", false, p)
                            .on_click(cx.listener(|this, _, _, cx| this.move_to(1, cx))),
                    ),
                )
            })
            .when(self.image.is_some(), |el| el.child(self.zoom_bar(scale, p, cx)))
            .children(self.details(h, p, cx))
    }
}
