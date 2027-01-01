//! 从画布的视频结果中选择原片，在首帧框选一人

use super::*;
use crate::canvas::layout;

impl Capture {
    fn point(&self, position: Point<Pixels>) -> XY {
        let rect = self.bounds.get();
        let fraction = |n: Pixels, d: Pixels| (f32::from(n) / f32::from(d).max(1.)).clamp(0., 1.);
        (fraction(position.x - rect.origin.x, rect.size.width), fraction(position.y - rect.origin.y, rect.size.height))
    }

    fn select(&mut self, position: Point<Pixels>, end: bool) -> bool {
        let Some((x, y)) = self.start else { return false };
        let (a, b) = self.point(position);
        let (w, h) = ((a - x).abs(), (b - y).abs());
        self.region = (w >= 0.04 && h >= 0.04).then_some(Region { x: x.min(a), y: y.min(b), w, h });
        if end {
            self.start = None;
        }
        true
    }
}

impl Canvas {
    fn pose_sources(&self, width: f32, height: f32, p: Palette, cx: &Context<Self>) -> Div {
        let mut list = div().id("pose-sources").max_h(px(height)).overflow_y_scroll().h_flex().flex_wrap().gap(px(10.));
        let mut found = false;
        let columns = if width < 410. { 2 } else { 3 };
        let size = (width + 10.) / columns as f32 - 10.;
        for node in &self.nodes {
            if Original::video(node).is_none() {
                continue;
            }
            found = true;
            let name = edit::title(node);
            let id = key(node).to_owned();
            let image = layout::preview(node)
                .and_then(|path| self.store.read(cx).image(path))
                .map(ImageSource::from)
                .or_else(|| self.video_posters.get(node).map(|poster| ImageSource::from(poster.image.clone())));
            let poster = div()
                .w_full()
                .h(px(size * 9. / 16.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(9.))
                .bg(p.surface_hover)
                .overflow_hidden();
            list = list.child(
                div()
                    .id(SharedString::from(format!("pose-video-{id}")))
                    .aria_label(name.clone())
                    .w(px(size))
                    .flex_none()
                    .v_flex()
                    .gap(px(6.))
                    .cursor_pointer()
                    .hover(|d| d.text_color(p.accent))
                    .child(match image {
                        Some(source) => poster.child(img(source).size_full().object_fit(ObjectFit::Cover)),
                        None => poster.child(icon("type-video", 22, p.secondary)),
                    })
                    .child(div().t_caption().truncate().child(name))
                    .on_click(cx.listener(move |this, _, _, cx| this.load_clip(&id, cx))),
            );
        }
        if found { div().child(list) } else { div().t_body().text_color(p.secondary).child(t("canvasPose.empty")) }
    }

    fn pose_frame(&self, capture: &Capture, clip: &Clip, width: f32, height: f32, p: Palette, cx: &Context<Self>) -> Div {
        let preview = &capture.preview;
        let aspect = preview.as_ref().map_or(clip.aspect, |view| scene::aspect(&view.scene));
        let width = width.min(height * aspect);
        let height = width / aspect;
        let image = match preview {
            Some(view) => view.frame.clone(),
            None => Some(clip.image.clone()),
        };
        let frame = div()
            .id("pose-frame")
            .w(px(width))
            .h(px(height))
            .relative()
            .flex_none()
            .overflow_hidden()
            .children(image.map(|image| img(image).size_full()));
        let content = if preview.is_some() {
            frame.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.toggle_pose_preview(cx)))
        } else {
            frame
                .child(capture.bounds.track())
                .when_some(capture.region, |d, r| {
                    d.child(
                        div()
                            .absolute()
                            .left(relative(r.x))
                            .top(relative(r.y))
                            .w(relative(r.w))
                            .h(relative(r.h))
                            .border_2()
                            .border_color(p.accent)
                            .rounded(px(4.)),
                    )
                })
                .when(capture.job.is_none(), |d| {
                    d.cursor(CursorStyle::Crosshair)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseDownEvent, _, cx| {
                                if let Some(c) = this.capture_mut() {
                                    c.start = Some(c.point(e.position));
                                    c.region = None;
                                    c.error = None;
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                            if this.capture_mut().is_some_and(|c| c.select(e.position, false)) {
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseUpEvent, _, cx| {
                                if this.capture_mut().is_some_and(|c| c.select(e.position, true)) {
                                    cx.notify();
                                }
                            }),
                        )
                        .on_mouse_up_out(
                            MouseButton::Left,
                            cx.listener(|this, e: &MouseUpEvent, _, cx| {
                                if this.capture_mut().is_some_and(|c| c.select(e.position, true)) {
                                    cx.notify();
                                }
                            }),
                        )
                })
        };
        div().flex().w_full().justify_center().bg(p.background).rounded(px(10.)).overflow_hidden().child(content)
    }

    pub(in crate::canvas::director) fn pose_dialog(&self, window: &Window, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let capture = self.director.as_ref()?.capture.as_ref()?;
        let size = window.viewport_size();
        let width = (f32::from(size.width) - 88.).clamp(200., 516.);
        let height = (f32::from(size.height) - 320.).clamp(115., 350.);
        let valid = self.valid_capture().is_some();
        let mut body = div()
            .v_flex()
            .w(px(width + 48.))
            .p(px(24.))
            .gap(px(14.))
            .rounded(px(20.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.dialog())
            .child(div().t_title().child(if capture.preview.is_some() { t("canvasPose.preview") } else { t("canvasPose.title") }));
        let mut buttons = div().h_flex().items_center().gap(px(8.)).justify_end();
        if let Some(clip) = &capture.clip {
            body = body.child(self.pose_frame(capture, clip, width, height, p, cx));
            if let Some(view) = &capture.preview {
                let playing = view.playing.is_some();
                let duration = num(&active(&view.scene)["seconds"]);
                let sec = t_with("canvas.director.secondsValue", &[("count", duration.to_string())]);
                body = body
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                button::outline("pose-play", if playing { t("canvas.director.stop") } else { t("canvasDirector.play") })
                                    .small()
                                    .icon(if playing { "pause" } else { "play" })
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pose_preview(cx))),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(4.))
                                    .rounded_full()
                                    .bg(p.surface_pressed)
                                    .child(div().h_full().w(relative(view.progress)).rounded_full().bg(p.accent)),
                            )
                            .child(div().t_caption().text_color(p.secondary).child(sec)),
                    )
                    .child(div().t_caption().text_color(p.secondary).child(t("canvasPose.replace")));
            } else if let Some(job) = &capture.job {
                let percent = job.progress.load(Ordering::Relaxed).min(100);
                body =
                    body.child(div().t_body().tabular().child(t_with("canvasPose.progress", &[("percent", percent.to_string())]))).child(
                        div()
                            .h(px(4.))
                            .rounded_full()
                            .bg(p.surface_pressed)
                            .child(div().h_full().w(relative(percent as f32 / 100.)).rounded_full().bg(p.accent)),
                    );
            } else {
                body = body.child(div().t_caption().text_color(p.secondary).child(t("canvasPose.hint"))).child(
                    div()
                        .id("pose-follow")
                        .h_flex()
                        .gap(px(8.))
                        .items_center()
                        .cursor_pointer()
                        .child(
                            div()
                                .size(px(18.))
                                .rounded(px(5.))
                                .border_1()
                                .border_color(p.border)
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(capture.follow, |d| d.bg(p.accent).border_color(p.accent).child(icon("check", 14, rgb(0xffffff)))),
                        )
                        .child(div().t_body().child(t("canvasPose.follow")))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(c) = this.capture_mut() {
                                c.follow = !c.follow;
                                cx.notify();
                            }
                        })),
                );
            }
            if capture.job.is_none() {
                buttons = buttons
                    .child(button::outline("pose-back", t("common.back")).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(c) = this.capture_mut() {
                            if c.preview.take().is_none() {
                                c.source = None;
                                c.clip = None;
                                c.region = None;
                                c.start = None;
                            }
                            c.error = None;
                            cx.notify();
                        }
                    })))
                    .child(div().flex_1());
            }
        } else if capture.job.is_some() {
            body = body.child(div().t_body().text_color(p.secondary).child(t("canvasPose.loading")));
        } else {
            body = body.child(self.pose_sources(width, height, p, cx));
        }
        if !valid {
            body = body.child(div().t_caption().text_color(p.warning).child(t("canvasPose.changed")));
        } else if let Some(error) = &capture.error {
            body = body.child(div().t_caption().text_color(p.warning).child(error.clone()));
        }
        buttons =
            buttons.child(button::outline("pose-cancel", t("common.cancel")).on_click(cx.listener(|this, _, _, cx| this.dismiss_pose(cx))));
        if capture.clip.is_some() && capture.job.is_none() {
            let ready = capture.preview.is_some();
            buttons = buttons.child(
                button::primary("pose-confirm", if ready { t("canvasPose.apply") } else { t("canvasPose.start") })
                    .disabled(!valid)
                    .on_click(cx.listener(move |this, _, _, cx| if ready { this.apply_pose(cx) } else { this.start_pose(cx) })),
            );
        }
        let target = cx.entity().downgrade();
        Some(ui::dialog::modal(window, p, body.child(buttons), move |window, cx| {
            let _ = target.update(cx, |_, cx| ui::dialog::leave_in(window, cx, |this, _, cx| this.dismiss_pose(cx)));
        }))
    }

    fn dismiss_pose(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.director {
            d.capture = None;
            cx.notify();
        }
    }
}
