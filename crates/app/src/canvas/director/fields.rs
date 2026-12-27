//! 属性输入始终绑定到原对象和关键帧。拖动滑块沿用视口手柄的撤销与协作规则

use super::*;
use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::component::input::{Escape, MoveDown, MoveUp};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Field {
    Lens,
    Seconds,
    Camera(&'static str, usize),
    Position(usize),
    Rotation(usize),
    Scale(usize),
    Height,
    Joint(usize),
}

#[derive(Clone, PartialEq)]
pub(super) struct Target {
    field: Field,
    object: String,
    step: usize,
    joint: &'static str,
}

pub(super) struct Editor {
    target: Target,
    input: Entity<InputState>,
}

pub(super) struct Slider {
    target: Target,
    bounds: Bounds<Pixels>,
    pub(super) base: Value,
}

impl Field {
    fn limits(self) -> (f32, f32, f32) {
        match self {
            Self::Position(_) => (-100., 100., 0.1),
            Self::Camera(..) => (-1000., 1000., 0.1),
            Self::Rotation(_) => (-360., 360., 5.),
            Self::Scale(_) => (0.02, 100., 0.1),
            Self::Height => (0.5, 3., 0.05),
            Self::Joint(_) => (-180., 180., 1.),
            Self::Lens => (14., 135., 1.),
            Self::Seconds => (1., 15., 1.),
        }
    }

    fn track(self) -> bool {
        matches!(self, Self::Height | Self::Lens | Self::Seconds | Self::Joint(_))
    }

    fn value(self, d: &Studio) -> f32 {
        match self {
            Self::Lens => (12. / (num(&active(&d.scene)["fov"]).to_radians() / 2.).tan()).round(),
            Self::Seconds => num(&active(&d.scene)["seconds"]),
            Self::Camera(field, axis) => num(&d.current()[field][axis]),
            _ => {
                let Some(index) = d.item else { return 0. };
                let item = &d.scene["items"][index];
                let step = motion::step(item, d.action);
                num(match self {
                    Self::Position(axis) => &step["position"][axis],
                    Self::Rotation(axis) => &step["rotation"][axis],
                    Self::Scale(axis) => &item["scale"][axis],
                    Self::Height => &item["scale"][1],
                    Self::Joint(axis) => &step["pose"][d.joint][axis],
                    _ => unreachable!(),
                })
            }
        }
    }

    fn clamp(self, value: f32) -> f64 {
        let (min, max, step) = self.limits();
        let v = if self.track() { (value / step).round() * step } else { value };
        (f64::from(v.clamp(min, max)) * 1000.).round() / 1000.
    }

    fn set(self, d: &mut Studio, value: f32) {
        let v = self.clamp(value);
        match self {
            Self::Lens => d.camera()["fov"] = json!(((12. / v).atan().to_degrees() * 200.).round() / 100.),
            Self::Seconds => d.camera()["seconds"] = json!(v as i32),
            Self::Camera(field, axis) => {
                let shot = d.shot;
                d.camera()["keys"][shot][field][axis] = json!(v);
            }
            _ => {
                let Some(index) = d.item else { return };
                let item = &mut d.scene["items"][index];
                match self {
                    Self::Position(axis) => motion::step_mut(item, d.action)["position"][axis] = json!(v),
                    Self::Rotation(axis) => motion::step_mut(item, d.action)["rotation"][axis] = json!(v),
                    Self::Scale(axis) => item["scale"][axis] = json!(v),
                    Self::Height => item["scale"] = json!([v, v, v]),
                    Self::Joint(axis) => {
                        let current = &mut motion::step_mut(item, d.action)["pose"][d.joint];
                        if array(current).len() != 3 {
                            *current = json!([0, 0, 0]);
                        }
                        current[axis] = json!(v);
                    }
                    _ => unreachable!(),
                }
            }
        }
    }

    fn target(self, d: &Studio) -> Target {
        let (object, step) = d.item.map_or_else(|| (active(&d.scene), d.shot), |i| (&d.scene["items"][i], d.action));
        Target { field: self, object: object["id"].as_str().unwrap_or_default().into(), step, joint: d.joint }
    }

    fn show(self, v: f32) -> String {
        let value = (v * 1000.).round() / 1000.;
        match self {
            Self::Lens => format!("{value} mm"),
            Self::Height => format!("{value} m"),
            Self::Seconds => t_with("canvas.director.secondsValue", &[("count", value.to_string())]),
            Self::Rotation(_) | Self::Joint(_) => format!("{value}°"),
            _ => value.to_string(),
        }
    }
}

impl Target {
    fn current(&self, d: &Studio) -> bool {
        if *self != self.field.target(d) || d.forking || d.finish.is_some() {
            return false;
        }
        match self.field {
            Field::Lens | Field::Seconds | Field::Camera(..) => d.item.is_none(),
            Field::Position(_) => d.item.is_some() && d.mode == Mode::Translate,
            Field::Rotation(_) => d.item.is_some() && d.mode == Mode::Rotate,
            Field::Height | Field::Scale(_) => d.item.is_some() && d.mode == Mode::Scale,
            Field::Joint(_) => d.item.is_some() && d.mode == Mode::Joint,
        }
    }
}

impl Studio {
    pub(super) fn editing_number(&self) -> Option<f32> {
        let edit = self.number.as_ref().filter(|editor| editor.target.current(self))?;
        Some(edit.target.field.value(self))
    }

    pub(super) fn clear_old_editor(&mut self) {
        if self.editing_number().is_none() {
            self.number = None;
        }
    }

    pub(super) fn slide(&mut self, x: Pixels) {
        let Some(slider) = &self.slider else { return };
        if !slider.target.current(self) {
            return;
        }
        let field = slider.target.field;
        let (min, max, _) = field.limits();
        let bounds = slider.bounds;
        let t = ((f32::from(x - bounds.origin.x) - 6.) / (f32::from(bounds.size.width) - 12.).max(1.)).clamp(0., 1.);
        field.set(self, min + t * (max - min));
        self.last_frame = None;
    }
}

impl Canvas {
    fn change_number(&mut self, target: &Target, value: f32, cx: &mut Context<Self>) {
        if self.read_only || !value.is_finite() {
            return;
        }
        let Some(d) = self.director.as_mut().filter(|d| target.current(d) && d.drag.is_none() && d.slider.is_none()) else { return };
        if target.field.value(d) == target.field.clamp(value) as f32 {
            return;
        }
        let join = d.last_number.as_ref().is_some_and(|(old, time)| old == target && time.elapsed() < Duration::from_millis(800));
        let before = (!join).then(|| d.scene.clone());
        target.field.set(d, value);
        if let Some(before) = before {
            d.checkpoint(before);
        } else {
            d.normalize();
        }
        d.last_number = Some((target.clone(), Instant::now()));
        if d.issue.is_some() {
            self.director_sync(cx);
        }
        self.plan_save(cx);
    }

    fn start_number(&mut self, target: &Target, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(d) = self.director.as_mut().filter(|d| target.current(d)) else { return };
        let value = target.field.value(d).to_string();
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .default_value(value)
                .validate(|s, _| s.len() <= 16 && s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        });
        d.playing = None;
        d.number = Some(Editor { target: target.clone(), input: input.clone() });
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            let Some(d) = &mut this.director else { return };
            let Some(edit) = d.number.as_ref().filter(|e| e.input == *input) else { return };
            match event {
                InputEvent::Change => {
                    let key = edit.target.clone();
                    if let Ok(value) = input.read(cx).value().parse::<f64>() {
                        let rounded = (value * 1000. + 0.5).floor() / 1000.;
                        this.change_number(&key, rounded as f32, cx);
                    }
                }
                InputEvent::Blur | InputEvent::PressEnter { .. } => {
                    d.number = None;
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.focus.focus(window, cx);
                    }
                    cx.notify();
                }
                _ => {}
            }
        })
        .detach();
        input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
        cx.notify();
    }

    fn step_number(&mut self, delta: f32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = &self.director else { return };
        let Some(edit) = &d.number else { return };
        let key = edit.target.clone();
        let field = key.field;
        self.change_number(&key, field.value(d) + delta * field.limits().2, cx);
        if let Some(d) = &self.director
            && let Some(edit) = &d.number
            && edit.target == key
        {
            edit.input.update(cx, |input, cx| {
                input.set_value(field.value(d).to_string(), window, cx);
                input.select_all(window, cx);
            });
        }
        cx.stop_propagation();
    }

    pub(super) fn number_field(&self, field: Field, name: String, p: Palette, cx: &Context<Self>) -> Div {
        let d = self.director.as_ref().unwrap();
        let target = field.target(d);
        let value = field.value(d);
        let (min, max, step) = field.limits();
        let text = field.show(value);
        let id = match field {
            Field::Lens => "fov",
            Field::Seconds => "seconds",
            Field::Height => "height",
            Field::Camera("target", i) => ["tx", "ty", "tz"][i],
            Field::Camera(_, i) | Field::Position(i) | Field::Rotation(i) | Field::Scale(i) | Field::Joint(i) => ["X", "Y", "Z"][i],
        };
        let button = |sign: f32, glyph: &'static str| {
            let key = target.clone();
            div()
                .id(SharedString::from(format!("director-{id}-{sign}")))
                .h(px(28.))
                .w(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .t_small()
                .bg(p.alpha1)
                .role(Role::Button)
                .aria_label(format!("{name} {glyph}"))
                .cursor_pointer()
                .hover(|d| d.bg(p.surface_hover))
                .child(glyph)
                .on_click(cx.listener(move |this, e: &ClickEvent, window, cx| {
                    this.focus.focus(window, cx);
                    let amount = if e.modifiers().shift { 10. } else { 1. };
                    if let Some(d) = &this.director
                        && key.current(d)
                    {
                        this.change_number(&key, field.value(d) + sign * step * amount, cx);
                    }
                }))
        };
        let numeric = if let Some(edit) = d.number.as_ref().filter(|edit| edit.target == target) {
            ui::field::inline(&edit.input, 82., cx)
                .capture_action(cx.listener(|this, _: &MoveUp, w, cx| this.step_number(1., w, cx)))
                .capture_action(cx.listener(|this, _: &MoveDown, w, cx| this.step_number(-1., w, cx)))
                .capture_action(cx.listener(|this, _: &SelectUp, w, cx| this.step_number(10., w, cx)))
                .capture_action(cx.listener(|this, _: &SelectDown, w, cx| this.step_number(-10., w, cx)))
                .capture_action(cx.listener(|this, _: &Escape, w, cx| {
                    this.focus.focus(w, cx);
                    cx.stop_propagation();
                }))
                .into_any_element()
        } else {
            let key = target.clone();
            div()
                .id(id)
                .w(px(82.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(8.))
                .cursor_text()
                .t_small()
                .tabular()
                .role(Role::Button)
                .aria_label(format!("{name} {text}"))
                .hover(|d| d.bg(p.surface_hover))
                .child(text.clone())
                .on_click(cx.listener(move |this, _, window, cx| this.start_number(&key, window, cx)))
                .into_any_element()
        };
        let row = div()
            .h_flex()
            .gap(px(4.))
            .items_center()
            .flex_none()
            .child(div().flex_1().min_w_0().truncate().t_caption().child(name.clone()))
            .child(button(-1., "−"))
            .child(numeric)
            .child(button(1., "+"));
        let group = div().v_flex().flex_none().child(row);
        if !field.track() {
            return group;
        }
        let bounds = ui::popup::BoundsCell::default();
        let fraction = ((value - min) / (max - min)).clamp(0., 1.);
        group.child(
            div()
                .id(SharedString::from(format!("director-slider-{id}")))
                .relative()
                .w_full()
                .h(px(20.))
                .role(Role::Slider)
                .aria_label(name)
                .aria_min_numeric_value(f64::from(min))
                .aria_max_numeric_value(f64::from(max))
                .aria_numeric_value(f64::from(value))
                .aria_numeric_value_step(f64::from(step))
                .aria_value(text)
                .cursor_ew_resize()
                .child(bounds.track())
                .child(
                    div()
                        .absolute()
                        .top(px(8.))
                        .left(px(6.))
                        .right(px(6.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.surface_pressed)
                        .child(div().h_full().w(relative(fraction)).rounded_full().bg(p.accent))
                        .child(
                            div().absolute().left(relative(fraction)).ml(px(-6.)).top(px(-4.)).size(px(12.)).rounded_full().bg(p.accent),
                        ),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                        if this.read_only {
                            return;
                        }
                        let Some(d) = this.director.as_mut().filter(|d| target.current(d) && d.drag.is_none()) else { return };
                        this.focus.focus(window, cx);
                        d.number = None;
                        d.playing = None;
                        d.slider = Some(Slider { target: target.clone(), bounds: bounds.get(), base: d.scene.clone() });
                        d.slide(e.position.x);
                        cx.notify();
                    }),
                ),
        )
    }
}
