//! 视角与物体变换。一次拖动使用同一份起始场景，结束后合并团队更新

use super::*;
use render::handles::{Gizmo, Line, XY};

#[derive(Clone, Copy)]
enum Gesture {
    Orbit,
    Pan,
    Zoom,
    Transform(Hit),
}

pub(super) struct Movement {
    button: MouseButton,
    start: XY,
    cursor: XY,
    moved: bool,
    gesture: Gesture,
    gizmo: Gizmo,
    base: Value,
    view: Value,
}

fn shifted(value: &Value, delta: [f32; 3]) -> Value {
    let mut result = value.clone();
    for i in 0..3 {
        if delta[i].abs() >= 1e-6 {
            let coordinate = value[i].as_f64().unwrap_or_default() + f64::from(delta[i]);
            result[i] = json!((coordinate.clamp(-1000., 1000.) * 1000.).round() / 1000.);
        }
    }
    result
}

impl Studio {
    pub(super) fn camera_field(&self) -> &'static str {
        if self.target { "target" } else { "position" }
    }

    pub(super) fn toggle_playback(&mut self) {
        self.playing = self.playing.is_none().then(|| (Instant::now(), Arc::new(self.scene.clone())));
        self.hovered = None;
    }

    fn cursor(&self, position: Point<Pixels>) -> XY {
        let point = position - self.viewport.get().origin;
        [point.x.into(), point.y.into()]
    }

    fn gizmo(&self) -> Gizmo {
        let bounds = self.viewport.get();
        Gizmo::new(self, bounds.size.width.into(), bounds.size.height.into())
    }

    fn update_drag(&mut self, to: XY) {
        let camera_field = self.camera_field();
        let Some(drag) = &mut self.drag else { return };
        let from = drag.start;
        let dx = to[0] - from[0];
        let dy = to[1] - from[1];
        drag.cursor = to;
        if dx.hypot(dy) < 2. {
            if drag.moved {
                self.scene = drag.base.clone();
                if self.free {
                    self.view = drag.view.clone();
                }
                self.last_frame = None;
            }
            return;
        }
        drag.moved = true;
        let gizmo = drag.gizmo;
        let index = camera_index(&drag.base);
        match drag.gesture {
            Gesture::Transform(hit) if self.mode == Mode::Camera => {
                let base = &drag.base["cameras"][index]["keys"][self.shot][camera_field];
                self.scene["cameras"][index]["keys"][self.shot][camera_field] = shifted(base, gizmo.offset(hit, from, to));
            }
            Gesture::Transform(hit) => {
                let Some(n) = self.item else { return };
                let step = if self.mode == Mode::Scale { 0 } else { self.action };
                let src = motion::step(&drag.base["items"][n], step);
                let dst = motion::step_mut(&mut self.scene["items"][n], step);
                match self.mode {
                    Mode::Translate => dst["position"] = shifted(&src["position"], gizmo.offset(hit, from, to)),
                    Mode::Scale => {
                        let initial = vector(&src["scale"]);
                        let next = gizmo.scale(hit, from, to, initial, src["kind"] == "figure");
                        for i in 0..3 {
                            dst["scale"][i] = if next[i] == initial[i] {
                                src["scale"][i].clone()
                            } else {
                                json!((f64::from(next[i]) * 100.).round() / 100.)
                            };
                        }
                    }
                    Mode::Rotate => dst["rotation"] = json!(gizmo.rotated(hit, from, to, vector(&src["rotation"]))),
                    Mode::Joint => dst["pose"][self.joint] = json!(gizmo.rotated(hit, from, to, vector(&src["pose"][self.joint]))),
                    Mode::Camera => unreachable!(),
                }
            }
            gesture => {
                let key = &drag.view;
                let next = match gesture {
                    Gesture::Pan => {
                        let delta = gizmo.pan(from, to, vector(&key["target"]));
                        json!({"position":shifted(&key["position"],delta),"target":shifted(&key["target"],delta)})
                    }
                    Gesture::Zoom => scene::orbit(key, 0., 0., (dy * 0.008).exp()),
                    _ => scene::orbit(key, -dx * 0.008, dy * 0.008, 1.),
                };
                if self.free {
                    self.view = next;
                } else {
                    self.scene["cameras"][index]["keys"][self.shot] = next;
                }
            }
        }
        self.last_frame = None;
    }
}

fn paint_lines(lines: &[Line], origin: Point<Pixels>, active: usize, highlight: Option<Hit>, p: Palette, window: &mut Window) {
    let color = |i: usize| rgb(u32::from_str_radix(&scene::COLORS[i][1..], 16).unwrap());
    let colors = [color(0), color(3), color(1)];
    for line in lines {
        let mut paint = match line.hit {
            Hit::Axis(i) | Hit::Plane(i) => colors[i],
            Hit::Center => p.primary,
            Hit::Camera(_, _, true) => colors[2],
            Hit::Camera(i, _, false) if active == i => p.accent,
            Hit::Camera(..) => p.secondary,
        };
        let highlighted = highlight == Some(line.hit);
        if matches!(line.hit, Hit::Plane(_)) && !highlighted {
            paint.a = 0.5;
        }
        let at = |[x, y]: XY| origin + point(px(x), px(y));
        let mut path =
            if line.filled { PathBuilder::fill() } else { PathBuilder::stroke(px(line.width + if highlighted { 1.8 } else { 0. })) };
        path.move_to(at(line.points[0]));
        for &pt in &line.points[1..] {
            path.line_to(at(pt));
        }
        if line.filled {
            path.close();
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, paint);
        }
    }
}

impl Canvas {
    pub(super) fn director_handles(
        &self,
        mut stage: Stateful<Div>,
        width: f32,
        height: f32,
        p: Palette,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let d = self.director.as_ref().unwrap();
        let lines = Rc::new(Gizmo::new(d, width, height).lines(d, !self.read_only && d.job.is_none()));
        let hover = lines.clone();
        let active = camera_index(&d.scene);
        let highlight = d
            .drag
            .as_ref()
            .and_then(|m| match m.gesture {
                Gesture::Transform(hit) => Some(hit),
                _ => None,
            })
            .or(d.hovered);
        stage = stage
            .child(d.viewport.track())
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        if bounds.size.width <= px(1.) || bounds.size.height <= px(1.) {
                            return;
                        }
                        if bounds.size != size(px(width), px(height)) {
                            window.request_animation_frame();
                            return;
                        }
                        paint_lines(&lines, bounds.origin, active, highlight, p, window)
                    },
                )
                .absolute()
                .left_0()
                .top_0()
                .size_full(),
            )
            .when(highlight.is_some(), |el| el.cursor_pointer())
            .on_mouse_move(cx.listener(move |this, e: &MouseMoveEvent, _, cx| {
                if let Some(d) = &mut this.director
                    && d.drag.is_none()
                {
                    let next = Line::pick(&hover, d.cursor(e.position));
                    if d.hovered != next {
                        d.hovered = next;
                        cx.notify();
                    }
                }
            }))
            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                if !over
                    && let Some(d) = &mut this.director
                    && d.hovered.take().is_some()
                {
                    cx.notify();
                }
            }));
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            stage = stage.on_mouse_down(
                button,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    this.begin_director_drag(e, cx);
                    cx.stop_propagation();
                }),
            );
        }
        stage
    }

    fn begin_director_drag(&mut self, e: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        if d.drag.is_some() || d.slider.is_some() {
            if e.button == MouseButton::Right {
                self.end_director_drag(true, cx);
            }
            return;
        }
        if d.forking || d.finish.is_some() {
            return;
        }
        let fixed = self.read_only || d.job.is_some();
        d.playing = None;
        let cursor = d.cursor(e.position);
        let gizmo = d.gizmo();
        let gesture = if e.button == MouseButton::Middle {
            Gesture::Zoom
        } else if e.button == MouseButton::Right || e.modifiers.shift {
            Gesture::Pan
        } else if e.modifiers.alt {
            Gesture::Orbit
        } else if let Some(hit) = Line::pick(&gizmo.lines(d, !fixed), cursor) {
            if let Hit::Camera(index, shot, target) = hit {
                if d.job.is_some() {
                    return;
                }
                let old = d.scene.clone();
                d.deselect();
                d.mode = Mode::Camera;
                d.target = target;
                d.shot = shot;
                d.scene["active"] = d.scene["cameras"][index]["id"].clone();
                d.last_frame = None;
                if !self.read_only && old != d.scene {
                    d.checkpoint(old);
                    self.plan_save(cx);
                    return;
                }
                if self.read_only {
                    cx.notify();
                    return;
                }
                Gesture::Transform(Hit::Center)
            } else {
                Gesture::Transform(hit)
            }
        } else if let Some((i, joint)) = gizmo.pick_object(d, cursor) {
            let deep = e.click_count > 1 || d.item == Some(i);
            d.select_item(i);
            if deep && let Some(joint) = joint {
                d.joint = joint;
                d.mode = Mode::Joint;
            }
            if fixed {
                cx.notify();
                return;
            }
            Gesture::Transform(if d.mode == Mode::Translate { Hit::Plane(1) } else { Hit::Center })
        } else {
            Gesture::Orbit
        };
        if fixed && !d.free {
            cx.notify();
            return;
        }
        d.drag = Some(Movement {
            button: e.button,
            start: cursor,
            cursor,
            moved: false,
            gesture,
            gizmo: d.gizmo(),
            base: d.scene.clone(),
            view: d.view_key().clone(),
        });
        cx.notify();
    }

    fn end_director_drag(&mut self, cancel: bool, cx: &mut Context<Self>) {
        let Some(d) = &mut self.director else { return };
        d.scrubbing = false;
        if let Some(slider) = d.slider.take() {
            if cancel || self.read_only {
                d.scene = slider.base;
            } else {
                d.checkpoint(slider.base);
            }
        } else if let Some(drag) = d.drag.take() {
            if cancel {
                d.scene = drag.base;
                if d.free {
                    d.view = drag.view;
                }
            } else if !drag.moved && matches!(drag.gesture, Gesture::Orbit) {
                d.deselect();
            } else if !self.read_only {
                d.checkpoint(drag.base);
            }
        } else {
            return;
        }
        d.last_frame = None;
        d.hovered = None;
        self.director_sync(cx);
        if !self.read_only && self.director.as_ref().is_some_and(|d| !d.saving && d.issue.is_none() && !merge::same(&d.scene, &d.original))
        {
            self.plan_save(cx);
        }
        cx.notify();
    }

    pub(super) fn director_gestures(&self, editor: Div, cx: &Context<Self>) -> Div {
        let mut editor = editor.on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            let Some(d) = &mut this.director else { return };
            if d.slider.is_some() {
                if e.pressed_button == Some(MouseButton::Left) {
                    d.slide(e.position.x);
                    cx.notify();
                } else {
                    this.end_director_drag(true, cx);
                }
            } else if d.scrubbing && e.pressed_button == Some(MouseButton::Left) {
                d.scrub(e.position);
                cx.notify();
            } else if let Some(drag) = &d.drag {
                if e.pressed_button == Some(drag.button) {
                    d.update_drag(d.cursor(e.position));
                    cx.notify();
                } else if e.pressed_button.is_none() {
                    this.end_director_drag(true, cx);
                }
            }
        }));
        for button in [MouseButton::Left, MouseButton::Middle, MouseButton::Right] {
            for outside in [false, true] {
                let listener = cx.listener(move |this, e: &MouseUpEvent, _, cx| {
                    if this.director.as_ref().is_some_and(|d| {
                        d.scrubbing
                            || (d.slider.is_some() && e.button == MouseButton::Left)
                            || d.drag.as_ref().is_some_and(|m| m.button == e.button)
                    }) {
                        this.end_director_drag(outside, cx);
                    }
                });
                editor = if outside { editor.on_mouse_up_out(button, listener) } else { editor.on_mouse_up(button, listener) };
            }
        }
        editor
    }

    pub(super) fn director_gesture_key(&mut self, key: &Keystroke, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.director else { return false };
        if d.slider.is_some() {
            if key.key == "escape" {
                self.end_director_drag(true, cx);
            }
            return true;
        }
        let Some(drag) = &mut d.drag else { return false };
        if key.key == "escape" {
            self.end_director_drag(true, cx);
            return true;
        }
        if let Gesture::Transform(_) = drag.gesture
            && let Some(i) = ["x", "y", "z"].iter().position(|axis| key.key == *axis)
        {
            let hit = if key.modifiers.shift && !matches!(d.mode, Mode::Rotate | Mode::Joint) { Hit::Plane(i) } else { Hit::Axis(i) };
            drag.gesture = Gesture::Transform(hit);
            let cursor = drag.cursor;
            d.update_drag(cursor);
            cx.notify();
        }
        true
    }
}
