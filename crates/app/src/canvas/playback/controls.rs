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
            None => ("media-image", "detail.frame.capture"),
            _ if self.failed => ("retry", "common.retry"),
            _ if self.playing => ("pause", "detail.video.pause"),
            _ => ("play", "detail.video.play"),
        };
        let audio = self.track.audio;
        let primary = audio && matches!(action, Some(Action::Toggle));
        let color = if primary {
            p.inverse
        } else if audio {
            p.secondary
        } else {
            p.on_image
        };
        let controller = self.controller.clone();
        let track = self.track.clone();
        div()
            .id(label)
            .size(px(if audio && self.size.1 >= 105. { 40. } else { 32. }))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .rounded_full()
            .when(primary, |d| d.bg(p.accent))
            .hover(move |d| if primary { d.opacity(0.85) } else { d.bg(p.alpha2) })
            .child(icon(glyph, 20, color))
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
                    } else if this.owner() && this.track_size(&track).is_some() {
                        this.show_extractor(track.node.clone(), false, cx);
                        cx.notify();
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
                        let width = (step / 2.).max(1.);
                        let height = f32::from(bounds.size.height);
                        for (i, level) in levels.iter().enumerate() {
                            let h = ((height - width) * level + width).min(height);
                            let pos = bounds.origin + point(px(step * (i as f32 + 0.5) - width / 2.), px((height - h) / 2.));
                            let color = if i as f32 + 0.5 < elapsed { p.accent } else { p.border_strong };
                            window.paint_quad(fill(Bounds::new(pos, size(px(width), px(h))), color).corner_radii(px(width / 2.)));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );
        } else {
            row = row.h_full().mx(px(4.)).flex().items_center().child(
                div()
                    .relative()
                    .w_full()
                    .h(px(4.))
                    .rounded_full()
                    .bg(Rgba { a: 0.25, ..p.on_image })
                    .child(div().h_full().rounded_full().bg(p.on_image).w(relative(self.progress as f32))),
            );
        }
        row
    }

    fn timer(&self) -> impl IntoElement {
        div().flex_none().t_caption().child(format!("{} / {}", clock(self.duration * self.progress), clock(self.duration)))
    }

    pub(super) fn view(&self, image: Option<Arc<RenderImage>>, p: Palette) -> Div {
        let (w, h) = self.size;
        let audio = self.track.audio;
        let preview = matches!(self.controller, Controller::Preview(_));
        let base = div().relative().size_full().when(audio, |d| d.bg(p.surface)).when(preview, |d| d.rounded(px(16.))).when_some(
            image,
            |d, image| {
                d.child(
                    img(image)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .object_fit(ObjectFit::Contain)
                        .when(preview, |image| image.rounded(px(16.))),
                )
            },
        );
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
        if w < 92. || h < 54. {
            return base.flex().items_center().justify_center().when(w > 38. && h > 38., |d| d.child(self.button(Some(Action::Toggle), p)));
        }
        let play = self.button(Some(Action::Toggle), p);
        let mute = self.button(Some(Action::Mute), p);
        if audio {
            let pad = (w * 0.057).clamp(6., 24.);
            return base.v_flex().px(px(pad)).pt(px(pad)).pb(px(pad * 0.6)).gap(px(6.)).child(self.seek(p)).child(
                div()
                    .h_flex()
                    .flex_none()
                    .gap(px(10.))
                    .items_center()
                    .text_color(p.primary)
                    .child(play)
                    .when(w >= 246., |d| d.child(self.timer()))
                    .child(div().flex_1())
                    .child(mute),
            );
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
        base.child(
            div()
                .absolute()
                .left(px(6.))
                .right(px(6.))
                .bottom(px(6.))
                .h(px(40.))
                .h_flex()
                .items_center()
                .px(px(4.))
                .gap(px(4.))
                .rounded(px(12.))
                .bg(p.overlay_image)
                .text_color(p.on_image)
                .child(play)
                .child(self.seek(p))
                .when(w >= 304., |d| d.child(self.timer()))
                .when(w >= 150., |d| d.child(mute))
                .when(self.capture && w >= 202., |d| d.child(self.button(None, p))),
        )
    }
}
