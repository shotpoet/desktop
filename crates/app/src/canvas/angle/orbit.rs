//! 球面投影与拖动。球体前后两面采用相反的水平拖动方向，手势中途不切换

use super::*;
use gpui_kit::component::Colorize;

const CENTER: f32 = 88.;
const RADIUS: f32 = 72.;
const TILT: f32 = 18_f32.to_radians();

#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    near: bool,
}

fn project(yaw: f32, pitch: f32) -> Spot {
    let (a, b) = yaw.to_radians().sin_cos();
    let (y, r) = pitch.to_radians().sin_cos();
    let (s, c) = TILT.sin_cos();
    let z = b * r;
    Spot { x: CENTER + RADIUS * r * a, y: CENTER - RADIUS * (y * c - z * s), near: y * s + z * c >= 0. }
}

fn grid(origin: Point<Pixels>, window: &mut Window, color: Rgba, yaw: f32, spot: Spot) {
    let pos = |x, y| origin + point(px(x), px(y));
    let stroke = || PathBuilder::stroke(px(1.));
    let mut guides = stroke();
    let mut far = stroke();
    let mut near = stroke();
    for step in 0..=72 {
        let angle = step as f32 * 5.;
        let (s, c) = angle.to_radians().sin_cos();
        let edge = pos(CENTER + RADIUS * c, CENTER + RADIUS * s);
        if step == 0 {
            guides.move_to(edge);
            continue;
        }
        guides.line_to(edge);
        for (from, to) in [(project(angle - 5., 0.), project(angle, 0.)), (project(yaw, angle - 5.), project(yaw, angle))] {
            let ring = if from.near && to.near { &mut near } else { &mut far };
            ring.move_to(pos(from.x, from.y));
            ring.line_to(pos(to.x, to.y));
        }
    }
    guides.close();
    let dx = spot.x - CENTER;
    let dy = spot.y - CENTER;
    let len = dx.hypot(dy);
    let at = |d: f32| pos(CENTER + dx * d / len, CENTER + dy * d / len);
    for start in (0..len.ceil() as usize).step_by(6) {
        guides.move_to(at(start as f32));
        guides.line_to(at((start as f32 + 3.).min(len)));
    }
    for (path, alpha) in [(guides, 0.4), (far, 0.24), (near, 0.64)] {
        if let Ok(path) = path.build() {
            window.paint_path(path, Rgba { a: color.a * alpha, ..color });
        }
    }
}

fn light_color(temperature: i32) -> Rgba {
    let end = if temperature < 5500 { 0xff9a3c } else { 0x8fb8ff };
    let share = ((temperature - 5500).abs() as f32 / 30.).round() / 100.;
    Hsla::from(rgb(end)).mix_oklab(rgb(0xfff6dc).into(), share).into()
}

#[derive(Clone, Copy)]
pub(super) enum Slider {
    Yaw,
    Pitch,
    Brightness,
    Temperature,
}

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Orbit { start: Point<Pixels>, yaw: i32, pitch: i32, sign: f32 },
    Slider(Slider),
}

impl Slider {
    fn spec(self, camera: &Camera) -> (&'static str, i32, i32, i32, &'static str) {
        match self {
            Self::Yaw => ("yaw", -180, 180, 1, "°"),
            Self::Pitch => ("pitch", if camera.mode == Mode::Light { -30 } else { -60 }, 90, 1, "°"),
            Self::Brightness => ("brightness", 1, 5, 1, ""),
            Self::Temperature => ("temperature", 2500, 8500, 100, "K"),
        }
    }

    fn value(self, camera: &Camera) -> i32 {
        match self {
            Self::Yaw => camera.yaw,
            Self::Pitch => camera.pitch,
            Self::Brightness => camera.brightness,
            Self::Temperature => camera.temperature,
        }
    }

    fn set(self, camera: &mut Camera, next: i32) {
        let (_, min, max, _, _) = self.spec(camera);
        let value = next.clamp(min, max);
        match self {
            Self::Yaw => camera.yaw = value,
            Self::Pitch => camera.pitch = value,
            Self::Brightness => camera.brightness = value,
            Self::Temperature => camera.temperature = value,
        }
    }
}

impl Camera {
    pub(super) fn orbit(&self, cx: &Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let yaw = self.yaw as f32;
        let spot = project(yaw, self.pitch as f32);
        let color = if self.mode == Mode::Light { light_color(self.temperature) } else { p.accent };
        div()
            .id("camera-orbit")
            .relative()
            .size(px(CENTER * 2.))
            .flex_none()
            .rounded(px(16.))
            .bg(p.surface_hover)
            .cursor(if matches!(self.drag, Some(Drag::Orbit { .. })) { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .children(
                self.image.clone().map(|image| {
                    img(image).absolute().left(px(60.)).top(px(60.)).size(px(56.)).rounded(px(4.)).object_fit(ObjectFit::Contain)
                }),
            )
            .child(
                canvas(|_, _, _| (), move |bounds, _, window, _| grid(bounds.origin, window, p.secondary, yaw, spot))
                    .absolute()
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(spot.x - 12.))
                    .top(px(spot.y - 12.))
                    .size(px(24.))
                    .rounded_full()
                    .bg(color)
                    .border_2()
                    .border_color(p.surface)
                    .shadow(p.thumb())
                    .opacity(if spot.near { 1. } else { 0.56 }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag::Orbit {
                        start: event.position,
                        yaw: this.yaw,
                        pitch: this.pitch,
                        sign: if spot.near { 1. } else { -1. },
                    });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    pub(super) fn slider(&self, slider: Slider, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let (name, min, max, step, suffix) = slider.spec(self);
        let value = slider.value(self);
        let label = format!("{value}{suffix}");
        let (focus, bounds) = &self.sliders[slider as usize];
        let width = f32::from(bounds.get().size.width).max(296.);
        let thumb = 18. + (width - 32.) * (value - min) as f32 / (max - min) as f32;
        let outside = label.chars().count() as f32 * 8. + 12. > thumb;
        let track = div()
            .id(("camera-slider", slider as usize))
            .track_focus(focus)
            .role(Role::Slider)
            .aria_label(t(&format!("canvas.camera.{name}")))
            .aria_orientation(Orientation::Horizontal)
            .aria_numeric_value(f64::from(value))
            .aria_value(label.clone())
            .aria_numeric_value_step(f64::from(step))
            .aria_min_numeric_value(f64::from(min))
            .aria_max_numeric_value(f64::from(max))
            .focus_visible(|style| style.shadow(vec![BoxShadow::new(px(0.), px(0.), p.accent.into()).spread_radius(px(2.))]))
            .relative()
            .h(px(40.))
            .w_full()
            .rounded(px(12.))
            .bg(p.surface_hover)
            .cursor_ew_resize()
            .child(bounds.track())
            .child(div().absolute().top(px(2.)).left(px(2.)).h(px(36.)).w(px(thumb + 10.)).rounded(px(10.)).bg(p.surface))
            .child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(px(thumb))
                    .h(px(36.))
                    .w(px(12.))
                    .rounded_full()
                    .bg(p.surface)
                    .shadow(p.thumb())
                    .border_1()
                    .border_color(p.border),
            )
            .child(
                div()
                    .absolute()
                    .top(px(10.))
                    .left(px(if outside { thumb + 20. } else { 8. }))
                    .t_body()
                    .tabular()
                    .whitespace_nowrap()
                    .child(label),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.sliders[slider as usize].0.focus(window, cx);
                    this.drag = Some(Drag::Slider(slider));
                    this.drag_to(event.position, cx);
                    cx.stop_propagation();
                }),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                let n = slider.value(this);
                let next = match event.keystroke.key.as_str() {
                    "left" | "down" => n - step,
                    "right" | "up" => n + step,
                    "home" => min,
                    "end" => max,
                    "pageup" => n + step * 10,
                    "pagedown" => n - step * 10,
                    _ => return,
                };
                slider.set(this, next);
                cx.stop_propagation();
                cx.notify();
            }));
        field(name, cx).child(track)
    }

    fn drag_to(&mut self, point: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Orbit { start, yaw, pitch, sign }) => {
                let dx = f32::from(point.x - start.x);
                let dy = f32::from(point.y - start.y);
                let yaw = (yaw as f32 + dx * 0.8 * sign + 180.).rem_euclid(360.) - 180.;
                self.yaw = yaw.round() as i32;
                Slider::Pitch.set(self, (pitch as f32 - dy * 0.8).round() as i32);
            }
            Some(Drag::Slider(slider)) => {
                let (_, min, max, step, _) = slider.spec(self);
                let bounds = self.sliders[slider as usize].1.get();
                let x = f32::from(point.x - bounds.origin.x);
                let progress = ((x - 24.) / (f32::from(bounds.size.width) - 32.).max(1.)).clamp(0., 1.);
                slider.set(self, min + (progress * ((max - min) / step) as f32).round() as i32 * step);
            }
            None => return,
        }
        cx.notify();
    }

    pub(super) fn gesture_layer(&self, cx: &Context<Self>) -> impl IntoElement {
        let camera = cx.entity();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let moved = camera.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        moved.update(cx, |this, cx| this.drag_to(event.position, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        camera.update(cx, |this, cx| {
                            this.drag_to(event.position, cx);
                            this.drag = None;
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0()
    }
}
