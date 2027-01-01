//! 音频波形允许拖动画布节点，视频进度条独占拖动手势

use super::*;
use crate::stages::storyboard::logic::clock;

fn plain(event: &MouseDownEvent) -> bool {
    let keys = event.modifiers;
    !keys.shift && !keys.alt && !keys.platform && !keys.control
}

impl Card {
    fn button(&self, action: Option<Action>, p: Palette) -> Stateful<Div> {
        let (glyph, label) = match action {
            Some(Action::Mute) if self.muted => ("sound-off", "detail.video.unmute"),
            Some(Action::Mute) => ("sound", "detail.video.mute"),
            None => ("expand-sm", "canvas.tools.fullscreen"),
            _ if self.failed => ("retry", "common.retry"),
            _ if self.playing && !self.track.audio => ("square-pause", "detail.video.pause"),
            _ if self.playing => ("pause", "detail.video.pause"),
            _ => ("play", "detail.video.play"),
        };
        let audio = self.track.audio;
        let round = matches!(action, Some(Action::Toggle));
        let primary = audio && round;
        let size = if audio { (self.size.1 * 0.32).clamp(20., 32.) } else { 24. };
        let glyph_size = if audio { (size / 2.) as u32 } else { 16 };
        let color = if primary {
            p.on_image
        } else if audio {
            p.secondary
        } else {
            p.on_image
        };
        let controller = self.controller.clone();
        let track = self.track.clone();
        div()
            .id(label)
            .size(px(size))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .map(|d| if round { d.rounded_full() } else { d.rounded(px(8.)) })
            .when(primary, |d| d.bg(p.disabled))
            .hover(move |d| if primary { d.bg(p.tertiary) } else { d.bg(p.alpha2) })
            .child(icon(glyph, glyph_size, color))
            .tooltip(ui::tooltip::text(t(label)))
            .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                if !plain(e) {
                    return;
                }
                let canvas = match &controller {
                    Controller::Node(canvas) => canvas,
                    Controller::Preview(player) => {
                        cx.stop_propagation();
                        if let Some(action) = action {
                            let _ = player.update(cx, |this, cx| this.command(action, cx));
                        }
                        return;
                    }
                };
                let _ = canvas.update(cx, |this, cx| {
                    if this.space || this.hand {
                        return;
                    }
                    cx.stop_propagation();
                    if let Some(action) = action {
                        this.play_action(track.clone(), action, window, cx);
                    } else if this.track_size(&track).is_some() {
                        this.focus.focus(window, cx);
                        this.preview_results(&track.node, cx);
                    }
                });
            })
    }

    fn seek(&self, p: Palette) -> Stateful<Div> {
        let controller = self.controller.clone();
        let track = self.track.clone();
        let bounds = Rc::new(Cell::new(Bounds::default()));
        let area = bounds.clone();
        let mut row = div()
            .id("media-seek")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .cursor_pointer()
            .child(canvas(move |b, _, _| area.set(b), |_, _, _, _| {}).absolute().size_full())
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                if !plain(event) {
                    return;
                }
                let owner = match &controller {
                    Controller::Node(owner) => owner,
                    Controller::Preview(player) => {
                        cx.stop_propagation();
                        let _ = player.update(cx, |this, cx| this.start_seek(event.position.x, bounds.get(), cx));
                        return;
                    }
                };
                let _ = owner.update(cx, |this, cx| {
                    if this.space || this.hand {
                        return;
                    }
                    let progress = fraction(event.position.x, bounds.get());
                    if track.audio {
                        this.playback.gesture = Some(Gesture::Wave(track.clone(), event.position, progress));
                    } else {
                        cx.stop_propagation();
                        this.play_action(track.clone(), Action::Seek(progress), window, cx);
                        this.playback.gesture = Some(Gesture::Seek(track.clone(), bounds.get()));
                    }
                });
            });
        if self.track.audio {
            let levels = self.wave.map(|wave| wave.levels).unwrap_or([0.; stream::BARS]);
            let elapsed = self.progress as f32 * stream::BARS as f32;
            row = row.w_full().child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, _| {
                        let step = f32::from(bounds.size.width) / stream::BARS as f32;
                        let width = (step / 2.).clamp(1., 2.);
                        let height = f32::from(bounds.size.height);
                        for (i, level) in levels.iter().enumerate() {
                            let h = ((height - width) * level + width).min(height);
                            let pos = bounds.origin + point(px(step * (i as f32 + 0.5) - width / 2.), px((height - h) / 2.));
                            let color = if i as f32 + 0.5 < elapsed { p.primary } else { p.disabled };
                            window.paint_quad(fill(Bounds::new(pos, size(px(width), px(h))), color).corner_radii(px(width / 2.)));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        } else {
            let progress = relative(self.progress as f32);
            row = row.h_full().mx(px(8.)).flex().items_center().child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(Rgba { a: 0.82, ..p.on_image })
                    .child(div().h_full().rounded_full().bg(p.accent).w(progress))
                    .child(
                        div()
                            .absolute()
                            .top(px(-5.))
                            .left(progress)
                            .size(px(14.))
                            .ml(px(-7.))
                            .rounded_full()
                            .bg(p.on_image)
                            .border_2()
                            .border_color(p.accent),
                    ),
            );
        }
        row
    }

    fn timer(&self, seconds: f64) -> Div {
        div().flex_none().w(px(34.)).flex().justify_center().t_caption_strong().child(clock(seconds))
    }

    pub(super) fn view(&self, image: Option<Arc<RenderImage>>, p: Palette) -> Div {
        let (w, h) = self.size;
        let audio = self.track.audio;
        let radius = px(self.radius);
        let base = div().relative().size_full().rounded(radius).when(audio, |d| d.bg(p.surface)).when_some(image, |d, image| {
            d.child(img(image).absolute().inset_0().size_full().object_fit(ObjectFit::Contain).rounded(radius))
        });
        if !audio && !self.selected {
            return base.when(self.playing, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .w_full()
                        .h(px(3.))
                        .bg(p.overlay_image)
                        .child(div().h_full().w(relative(self.progress as f32)).bg(p.accent)),
                )
            });
        }
        if !roomy(self.size) {
            return base.flex().items_center().justify_center().when(w > 38. && h > 38., |d| d.child(self.button(Some(Action::Toggle), p)));
        }
        let play = self.button(Some(Action::Toggle), p);
        let mute = self.button(Some(Action::Mute), p);
        if audio {
            // 上方波形，下方依次为已播放时间、播放按钮与总时长，悬停时右侧显示静音
            let pad = (h * 0.154).clamp(6., 16.);
            let time = |seconds: f64| div().w(px(40.)).flex_none().t_caption().text_color(p.secondary).child(clock(seconds));
            let timed = w >= 150.;
            return base
                .group("audio-card")
                .v_flex()
                .items_center()
                .px(px(pad))
                .pt(px(pad))
                .pb(px((pad * 0.75).round()))
                .gap(px(pad * 0.75))
                .child(self.seek(p))
                .child(
                    div()
                        .h_flex()
                        .flex_none()
                        .gap(px(8.))
                        .items_center()
                        .when(timed, |d| d.child(time(self.duration * self.progress).flex().justify_center()))
                        .child(play)
                        .when(timed, |d| d.child(time(self.duration).flex().justify_center())),
                )
                .when(w >= 220., |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(pad - 4.))
                            .bottom(px((pad * 0.75).round()))
                            .opacity(0.)
                            .group_hover("audio-card", |d| d.opacity(1.))
                            .child(mute),
                    )
                });
        }
        let base = if let Controller::Preview(player) = &self.controller {
            let player = player.clone();
            base.child(
                div()
                    .id("preview-toggle")
                    .absolute()
                    .inset_0()
                    .bottom(px(46.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .when(!self.playing, |layer| {
                        layer.child(div().rounded_full().bg(p.overlay_image).child(self.button(Some(Action::Toggle), p)))
                    })
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        if plain(event) {
                            cx.stop_propagation();
                            let _ = player.update(cx, |this, cx| this.command(Action::Toggle, cx));
                        }
                    }),
            )
        } else {
            base
        };
        let node = matches!(self.controller, Controller::Node(_));
        // 节点暂停时中央显示播放按钮
        let center = (node && !self.playing && w >= 150.).then(|| {
            div().absolute().inset_0().flex().items_center().justify_center().child(
                div().size(px(36.)).flex().items_center().justify_center().rounded_full().bg(p.shade()).child(icon("play", 20, p.on_image)),
            )
        });
        let inset = if w >= 150. { 10. } else { 6. };
        base.children(center).child(
            div()
                .absolute()
                .left(px(inset))
                .right(px(inset))
                .bottom(px(inset))
                .h(px(24.))
                .h_flex()
                .items_center()
                .rounded(px(8.))
                .bg(p.shade())
                .text_color(p.on_image)
                .child(play)
                .when(w >= 240., |d| d.child(self.timer(self.duration * self.progress)))
                .child(self.seek(p))
                .when(w >= 240., |d| d.child(self.timer(self.duration)))
                .when(w >= 150., |d| d.child(mute))
                .when(node && w >= 150., |d| d.child(self.button(None, p))),
        )
    }
}
