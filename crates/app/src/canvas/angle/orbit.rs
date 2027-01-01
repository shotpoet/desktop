//! 球面投影与拖动。球体前后两面采用相反的水平拖动方向，手势中途不切换

use super::*;
use crate::ui::wash::Wash as _;
use crate::{
    canvas::photo::bar::{rail_fraction, rail_from},
    ui::motion::{cubic_out, element_tween},
};

/// 球体直径 184，按预览区中心定位
const RADIUS: f32 = 92.;
/// 镜头略高于水平面，正前方的点落在球心下方
const TILT: f32 = 18.;
/// 灯光的透视图从侧前方观看，正面光落在左下方
const ASIDE: f32 = -50.;
/// 朝向标记在相机下方的角度
const GROUND: f32 = -28.;
const PARALLELS: [f32; 7] = [-48., -29., -12.5, 0., 12.5, 29., 48.];

#[derive(Clone, Copy)]
struct Spot {
    x: f32,
    y: f32,
    near: bool,
}

/// 球面上的点相对球心的位置
fn project(yaw: f32, pitch: f32, tilt: f32) -> Spot {
    let (a, b) = yaw.to_radians().sin_cos();
    let (y, r) = pitch.to_radians().sin_cos();
    let (s, c) = tilt.to_radians().sin_cos();
    let z = b * r;
    Spot { x: RADIUS * r * a, y: -RADIUS * (y * c - z * s), near: y * s + z * c >= 0. }
}

fn ellipse(center: Point<Pixels>, w: f32, h: f32, color: Hsla, window: &mut Window) {
    const K: f32 = 0.5523;
    let at = |x: f32, y: f32| center + point(px(x), px(y));
    let mut path = PathBuilder::stroke(px(1.));
    path.move_to(at(w, 0.));
    path.cubic_bezier_to(at(0., h), at(w, h * K), at(w * K, h));
    path.cubic_bezier_to(at(-w, 0.), at(-w * K, h), at(-w, h * K));
    path.cubic_bezier_to(at(0., -h), at(-w, -h * K), at(-w * K, -h));
    path.cubic_bezier_to(at(w, 0.), at(w * K, -h), at(w, -h * K));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// 经线随水平角度转动。`flat` 时纬线为直线，否则为高 24 的椭圆
fn globe(center: Point<Pixels>, yaw: f32, flat: bool, line: Hsla, window: &mut Window) {
    let meridian = line.opacity(if flat { 0.2 } else { 0.12 });
    for step in 0..12 {
        let w = RADIUS * (step as f32 * 15. - yaw).to_radians().sin().abs();
        if w > 1. {
            ellipse(center, w, RADIUS, meridian, window);
        }
    }
    for pitch in PARALLELS {
        let (s, c) = pitch.to_radians().sin_cos();
        let y = -RADIUS * s;
        if flat {
            let origin = center + point(px(-RADIUS * c), px(y));
            window.paint_quad(fill(Bounds::new(origin, size(px(RADIUS * c * 2.), px(1.))), line.opacity(0.18)));
        } else {
            ellipse(center + point(px(0.), px(y)), RADIUS * c, 12. * c, line.opacity(0.14), window);
        }
    }
}

/// 从光源照向画面的光束
fn beam(center: Point<Pixels>, spot: Spot, color: Hsla, window: &mut Window) {
    let length = spot.x.hypot(spot.y);
    if length < 24. {
        return;
    }
    let (nx, ny) = (-spot.y / length, spot.x / length);
    let at = |x: f32, y: f32| center + point(px(x), px(y));
    let mut path = PathBuilder::fill();
    path.move_to(at(spot.x, spot.y));
    path.line_to(at(nx * 36., ny * 36.));
    path.line_to(at(-nx * 36., -ny * 36.));
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Slider {
    Yaw,
    Pitch,
    Shot,
    Brightness,
}

#[derive(Clone, Copy)]
pub(super) enum Drag {
    Orbit { start: Point<Pixels>, yaw: i32, pitch: i32, sign: f32 },
    Slider(Slider),
}

impl Slider {
    /// 名称、起点、最小值、最大值与步长
    fn spec(self) -> (&'static str, i32, i32, i32, i32) {
        match self {
            Self::Yaw => ("desktop.canvas.angle.yaw", 0, -180, 180, 1),
            Self::Pitch => ("desktop.canvas.angle.pitch", 0, -90, 90, 1),
            Self::Shot => ("desktop.canvas.angle.shot", 50, 0, 100, 25),
            Self::Brightness => ("desktop.canvas.light.brightness", 0, 0, 100, 5),
        }
    }

    pub(super) fn name(self) -> &'static str {
        self.spec().0
    }

    fn value(self, camera: &Camera) -> i32 {
        match self {
            Self::Yaw => camera.yaw,
            Self::Pitch => camera.pitch,
            Self::Shot => SHOTS.iter().position(|shot| *shot == camera.shot).map_or(50, |i| DISTANCES[i]),
            Self::Brightness => camera.brightness,
        }
    }

    pub(super) fn label(self, camera: &Camera) -> String {
        match self {
            Self::Yaw | Self::Pitch => format!("{}°", self.value(camera)),
            Self::Shot => shot_name(camera.shot),
            Self::Brightness => format!("{} %", camera.brightness),
        }
    }

    fn set(self, camera: &mut Camera, next: i32) {
        let (_, _, min, max, _) = self.spec();
        let value = next.clamp(min, max);
        match self {
            Self::Yaw => camera.turn_to(value, camera.pitch),
            Self::Pitch => camera.turn_to(camera.yaw, value),
            Self::Shot => {
                let near = (0..SHOTS.len()).min_by_key(|&i| (DISTANCES[i] - value).abs()).unwrap_or(1);
                camera.shot = SHOTS[near];
                camera.touch();
            }
            Self::Brightness => camera.brightness = value,
        }
    }
}

impl Camera {
    /// 转到指定角度，水平方向取较近的一侧
    pub(super) fn turn_to(&mut self, yaw: i32, pitch: i32) {
        self.spin += (yaw - self.yaw + 180).rem_euclid(360) as f32 - 180.;
        self.yaw = yaw;
        self.pitch = pitch;
        self.touch();
    }

    fn nudge(&mut self, yaw: i32, pitch: i32) {
        let yaw = (self.yaw + yaw + 180).rem_euclid(360) - 180;
        self.turn_to(yaw, (self.pitch + pitch).clamp(-90, 90));
    }

    /// 球体预览：拖动改变角度，相机模式的四边有步进按钮
    pub(super) fn orbit(&self, width: f32, height: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let p = cx.theme();
        let light = self.mode == Mode::Light;
        let held = matches!(self.drag, Some(Drag::Orbit { .. } | Drag::Slider(_)));
        let pace = if held || cx.reduce_motion() { 1 } else { 520 };
        let yaw = element_tween(window, cx, "camera-spin", self.spin, pace, cubic_out);
        let pitch = element_tween(window, cx, "camera-rise", self.pitch as f32, pace, cubic_out);
        let level = element_tween(window, cx, "camera-tilt", if light && self.facing { 0. } else { TILT }, 420, cubic_out);
        let aside = element_tween(window, cx, "camera-aside", if light && !self.facing { ASIDE } else { 0. }, 420, cubic_out);
        let spot = project(yaw + aside, pitch, level);
        let (cx0, cy0) = (width / 2., height / 2.);
        let tint = self.tint();
        let glow: Hsla = tint.map_or(rgb(0xFFDD99), rgb).into();
        let halo: Hsla = tint.map_or(rgb(0xFFB353), rgb).into();
        let lit = light && !self.smart;
        let face = self.image.clone().map(|image| {
            let (w, h) = if light { (64., 36.) } else { (72., 72.) };
            img(image)
                .absolute()
                .left(px(cx0 - w / 2.))
                .top(px(cy0 - h / 2.))
                .w(px(w))
                .h(px(h))
                .rounded(px(8.))
                .object_fit(ObjectFit::Cover)
        });
        let round = |x: f32, y: f32, side: f32| {
            div().absolute().left(px(cx0 + x - side / 2.)).top(px(cy0 + y - side / 2.)).size(px(side)).rounded_full()
        };
        let mut front = vec![];
        let mut back = vec![];
        if light {
            if lit {
                let lamp = |spot: Spot, share: f32| {
                    [
                        round(spot.x, spot.y, 24. * share).bg(halo.opacity(0.28)),
                        round(spot.x, spot.y, 16. * share).bg(glow).border_2().border_color(p.on_image),
                    ]
                };
                if spot.near { &mut front } else { &mut back }.extend(lamp(spot, 1.));
                if self.rim {
                    let rim = project(yaw + aside + 180., 24., level);
                    if rim.near { &mut front } else { &mut back }.extend(lamp(rim, 0.75));
                }
            }
        } else {
            let ground = project(yaw, (pitch + GROUND).max(-90.), level);
            if ground.near { &mut front } else { &mut back }.push(round(ground.x, ground.y, 8.).bg(p.accent));
            let body = round(spot.x, spot.y, 32.)
                .bg(p.primary)
                .border_2()
                .border_color(p.surface)
                .flex()
                .items_center()
                .justify_center()
                .child(icon("camera", 16, p.surface));
            if spot.near { &mut front } else { &mut back }.push(body);
        }
        let flat = !light || self.facing;
        let line: Hsla = p.secondary.into();
        let edge = p.border;
        let sphere = img(if p.dark { "illustrations/globe-dark.webp" } else { "illustrations/globe-light.webp" })
            .absolute()
            .left(px(cx0 - RADIUS))
            .top(px(cy0 - RADIUS))
            .size(px(RADIUS * 2.));
        let grid = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let center = bounds.origin + point(px(cx0), px(cy0));
                globe(center, if light { aside } else { yaw }, flat, line, window);
                ellipse(center, RADIUS - 0.5, RADIUS - 0.5, edge.into(), window);
                if lit {
                    beam(center, spot, glow.opacity(if spot.near { 0.7 } else { 0.32 }), window);
                }
            },
        )
        .absolute()
        .inset_0();
        let step = |id: &'static str, glyph: &'static str, label: &str, left: f32, top: f32, turn: (i32, i32)| {
            div()
                .id(id)
                .absolute()
                .left(px(left))
                .top(px(top))
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_pointer()
                .wash(p.surface_pressed)
                .child(icon(glyph, 16, p.primary))
                .tooltip(tooltip::text(t(&format!("desktop.canvas.angle.turn.{label}"))))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.nudge(turn.0, turn.1);
                    cx.notify();
                }))
        };
        let steps = (!light).then(|| {
            [
                step("camera-up", "chevron-up", "up", cx0 - 12., 0., (0, 15)),
                step("camera-down", "chevron-down", "down", cx0 - 12., height - 24., (0, -15)),
                step("camera-left", "chevron-left", "left", 0., cy0 - 12., (-15, 0)),
                step("camera-right", "chevron-right", "right", width - 24., cy0 - 12., (15, 0)),
            ]
        });
        let near = spot.near;
        div()
            .id("camera-orbit")
            .relative()
            .w(px(width))
            .h(px(height))
            .flex_none()
            .rounded(px(if light { 16. } else { 12. }))
            .bg(p.background)
            .when(self.smart && light, |d| d.opacity(0.6))
            .cursor(if matches!(self.drag, Some(Drag::Orbit { .. })) { CursorStyle::ClosedHand } else { CursorStyle::OpenHand })
            .child(sphere)
            .children(back.into_iter().map(|d| d.opacity(0.56)))
            .child(grid)
            .children(face)
            .children(front)
            .children(steps.into_iter().flatten())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    if this.mode == Mode::Light && this.smart {
                        return;
                    }
                    let sign = if near { 1. } else { -1. };
                    this.drag = Some(Drag::Orbit { start: event.position, yaw: this.yaw, pitch: this.pitch, sign });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    pub(super) fn slider(&self, slider: Slider, enabled: bool, cx: &Context<Self>) -> Stateful<Div> {
        let p = cx.theme();
        let (name, zero, min, max, step) = slider.spec();
        let share = |value: i32| (value - min) as f32 / (max - min) as f32;
        let value = slider.value(self);
        let (focus, bounds) = &self.sliders[slider as usize];
        rail_from(("camera-slider", slider as usize), share(zero), share(value), bounds, p)
            .track_focus(focus)
            .role(Role::Slider)
            .aria_label(t(name))
            .aria_orientation(Orientation::Horizontal)
            .aria_numeric_value(f64::from(value))
            .aria_value(slider.label(self))
            .aria_numeric_value_step(f64::from(step))
            .aria_min_numeric_value(f64::from(min))
            .aria_max_numeric_value(f64::from(max))
            .when(enabled, |d| {
                d.on_mouse_down(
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
                }))
            })
    }

    fn drag_to(&mut self, point: Point<Pixels>, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Orbit { start, yaw, pitch, sign }) => {
                let dx = f32::from(point.x - start.x);
                let dy = f32::from(point.y - start.y);
                if dx == 0. && dy == 0. {
                    return;
                }
                let yaw = (yaw as f32 + dx * 0.8 * sign + 180.).rem_euclid(360.) - 180.;
                let pitch = (pitch as f32 - dy * 0.8).round() as i32;
                self.turn_to(yaw.round() as i32, pitch.clamp(-90, 90));
            }
            Some(Drag::Slider(slider)) => {
                let (_, _, min, max, step) = slider.spec();
                let progress = rail_fraction(point.x, &self.sliders[slider as usize].1);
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
