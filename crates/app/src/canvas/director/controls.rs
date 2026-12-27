//! 导演台的对象、机位、关键帧和画幅控制

use super::*;
use scene::{COLORS, JOINTS, MOVES, POSES, RATIOS, add_object, move_keys, name_for, pose};

fn label(text: impl Into<SharedString>, p: Palette) -> Div {
    div().t_caption().text_color(p.secondary).mt(px(8.)).child(text.into())
}
fn chips() -> Div {
    div().h_flex().flex_wrap().gap(px(5.))
}

fn choice(id: impl Into<ElementId>, text: String, selected: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .px(px(9.))
        .py(px(6.))
        .rounded(px(8.))
        .cursor_pointer()
        .t_caption()
        .flex_none()
        .bg(if selected { p.surface_pressed } else { p.alpha1 })
        .text_color(if selected { p.accent } else { p.primary })
        .hover(|e| e.bg(p.surface_hover))
        .child(text)
}

fn slider(
    axis: &'static str,
    name: String,
    value: f32,
    p: Palette,
    cx: &Context<Canvas>,
    adjust: impl Fn(&mut Studio, f32) + Copy + 'static,
) -> Div {
    let step = |delta: f32, glyph: &'static str| {
        choice(SharedString::from(format!("{axis}-{delta}")), glyph.to_owned(), false, p)
            .on_click(cx.listener(move |canvas, _, _, cx| canvas.edit_scene(cx, |d| adjust(d, delta))))
    };
    div()
        .h_flex()
        .items_center()
        .gap(px(4.))
        .child(div().flex_1().t_caption().child(name))
        .child(step(-1., "−"))
        .child(div().w(px(54.)).text_center().t_caption().tabular().child(if axis == "fov" {
            format!("{value:.0} mm")
        } else {
            format!("{value:.2}")
        }))
        .child(step(1., "+"))
}

impl Studio {
    fn selected(&self) -> bool {
        self.item.is_some() || self.mode == Mode::Camera
    }

    fn deselect(&mut self) {
        self.item = None;
        self.action = 0;
        self.mode = Mode::Translate;
    }

    fn select_item(&mut self, i: usize) {
        if self.item != Some(i) {
            self.action = 0;
            self.mode = Mode::Translate;
        }
        self.item = Some(i);
        self.playing = None;
    }

    fn duplicate_item(&mut self) {
        let Some(i) = self.item else { return };
        let items = self.scene["items"].as_array_mut().unwrap();
        if items.len() >= 60 {
            return;
        }
        let mut copy = items[i].clone();
        copy["id"] = json!(new_key());
        copy["position"][0] = json!((num(&copy["position"][0]) + 0.6).min(1000.));
        for step in copy.get_mut("steps").and_then(Value::as_array_mut).into_iter().flatten() {
            step["position"][0] = json!((num(&step["position"][0]) + 0.6).min(1000.));
        }
        copy.as_object_mut().unwrap().remove("source");
        let kind = match copy["kind"].as_str() {
            Some("figure") => "figure",
            Some("sphere") => "kinds.sphere",
            Some("cone") => "kinds.cone",
            Some("cylinder") => "kinds.cylinder",
            _ => "kinds.box",
        };
        copy["name"] = json!(name_for(items, kind));
        self.item = Some(items.len());
        self.action = 0;
        items.push(copy);
    }

    fn remove_camera(&mut self) {
        if array(&self.scene["cameras"]).len() < 2 {
            return;
        }
        let index = camera_index(&self.scene);
        self.scene["cameras"].as_array_mut().unwrap().remove(index);
        self.scene["active"] = self.scene["cameras"][0]["id"].clone();
        self.shot = 0;
        self.deselect();
    }

    fn remove_key(&mut self) {
        let shot = self.shot;
        let keys = self.camera()["keys"].as_array_mut().unwrap();
        if keys.len() > 1 {
            keys.remove(shot);
            self.shot = shot.saturating_sub(1);
            self.item = None;
            self.mode = Mode::Camera;
            self.select_view(false);
        }
    }

    fn remove_selection(&mut self) {
        if let Some(i) = self.item {
            self.scene["items"].as_array_mut().unwrap().remove(i);
            self.deselect();
        } else if self.mode == Mode::Camera {
            if array(&active(&self.scene)["keys"]).len() > 1 { self.remove_key() } else { self.remove_camera() }
        }
    }
}

impl Canvas {
    fn director_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let d = self.director.as_mut().unwrap();
        let object = d.item.map(|n| &d.scene["items"][n]).unwrap_or_else(|| active(&d.scene));
        let id = object["id"].as_str().unwrap_or_default().to_owned();
        if d.naming.as_ref().is_none_or(|(current, _)| current != &id) {
            let name = object["name"].as_str().unwrap_or_default().to_owned();
            let input = cx.new(|cx| InputState::new(window, cx).default_value(name).validate(|s, _| s.chars().count() <= 40));
            d.naming = Some((id.clone(), input.clone()));
            cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.focus.focus(window, cx);
                }
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.edit_scene(cx, |d| {
                        let target = if let Some(n) = d.item { &mut d.scene["items"][n] } else { d.camera() };
                        if target["id"] == id {
                            target["name"] = json!(value);
                        }
                    });
                }
            })
            .detach();
        }
        ui::field::input(&d.naming.as_ref().unwrap().1, window, cx)
    }

    fn object_list(&self, p: Palette, cx: &Context<Self>) -> Div {
        let d = self.director.as_ref().unwrap();
        let items = array(&d.scene["items"]);
        let mut add = chips();
        if items.len() < 60 && !self.read_only {
            for kind in ["figure", "box", "sphere", "cylinder", "cone"] {
                let text = if kind == "figure" { title("figure") } else { title(&format!("kinds.{kind}")) };
                add = add.child(choice(kind, text, false, p).on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.edit_scene(cx, |d| {
                        add_object(&mut d.scene, kind);
                        d.select_item(array(&d.scene["items"]).len() - 1);
                    })
                })));
            }
        }
        let mut side = div()
            .id("director-objects")
            .flex_1()
            .min_h_0()
            .w(px(195.))
            .bg(p.surface)
            .v_flex()
            .p(px(12.))
            .gap(px(6.))
            .overflow_y_scroll()
            .when(!self.read_only && items.len() < 60, |s| s.child(label(title("add"), p)).child(add))
            .child(label(title("objects"), p));
        for (i, item) in items.iter().enumerate() {
            let color = u32::from_str_radix(item["color"].as_str().unwrap_or_default().trim_start_matches('#'), 16).unwrap_or(0);
            side = side.child(
                div()
                    .id(("d-item", i))
                    .h_flex()
                    .py(px(7.))
                    .px(px(9.))
                    .rounded(px(9.))
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(d.item == Some(i), |s| s.bg(p.surface_pressed))
                    .hover(|s| s.bg(p.surface_hover))
                    .child(div().size(px(11.)).rounded_full().bg(rgb(color)))
                    .child(div().min_w_0().flex_1().truncate().t_small().child(item["name"].as_str().unwrap_or_default().to_owned()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        if let Some(d) = &mut this.director {
                            d.select_item(i);
                            cx.notify();
                        }
                    })),
            );
        }
        side = side.child(label(title("cameras"), p));
        let cameras = array(&d.scene["cameras"]);
        for (i, camera) in cameras.iter().enumerate() {
            side = side.child(
                choice(("d-camera", i), camera["name"].as_str().unwrap_or_default().into(), d.scene["active"] == camera["id"], p).on_click(
                    cx.listener(move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        let switch = |d: &mut Studio| {
                            d.select_view(false);
                            d.item = None;
                            d.mode = Mode::Camera;
                            d.shot = 0;
                            d.scene["active"] = d.scene["cameras"][i]["id"].clone();
                        };
                        if !this.read_only {
                            this.edit_scene(cx, switch);
                        } else if let Some(d) = &mut this.director {
                            switch(d);
                            d.normalize();
                            cx.notify();
                        }
                    }),
                ),
            );
        }
        let mut left = div().v_flex().h_full().flex_none().bg(p.surface).w(px(195.)).child(side);
        if cameras.len() < 12 && !self.read_only {
            left = left.child(div().p(px(12.)).child(
                button::outline("d-add-camera", title("addCamera")).icon("plus").small().fill().on_click(cx.listener(
                    |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.edit_scene(cx, |d| {
                            let id = new_key();
                            let name = name_for(array(&d.scene["cameras"]), "camera");
                            let fov = if d.free { 45. } else { num(&active(&d.scene)["fov"]) };
                            let camera = json!({"id":id,"name":name,"fov":fov,"keys":[d.frame(window).0],"seconds":5});
                            d.select_view(false);
                            d.scene["cameras"].as_array_mut().unwrap().push(camera);
                            d.item = None;
                            d.shot = 0;
                            d.mode = Mode::Camera;
                            d.scene["active"] = json!(id);
                        })
                    },
                )),
            ));
        }
        left
    }

    fn action_controls(&self, count: usize, p: Palette, cx: &Context<Self>) -> Div {
        let d = self.director.as_ref().unwrap();
        let mut section = div().v_flex().gap(px(4.)).child(
            div()
                .h_flex()
                .items_center()
                .child(div().flex_1().t_caption().text_color(p.secondary).child(t("canvasDirector.steps")))
                .child(
                    tool("d-step-remove", "remove", "canvasDirector.removeStep", false, p)
                        .when(d.action == 0, |el| el.opacity(0.4).cursor_default())
                        .when(d.action > 0, |el| el.on_click(cx.listener(|this, _, _, cx| this.edit_scene(cx, Studio::remove_step)))),
                )
                .child(
                    tool("d-step-add", "plus", "canvasDirector.addStep", false, p)
                        .when(count >= motion::MAX_STEPS, |el| el.opacity(0.4).cursor_default())
                        .when(count < motion::MAX_STEPS, |el| {
                            el.on_click(cx.listener(|this, _, window, cx| {
                                this.focus.focus(window, cx);
                                this.edit_scene(cx, Studio::add_step);
                            }))
                        }),
                ),
        );
        if count <= 12 {
            let mut steps = chips();
            for index in 0..=count {
                let label = if index == 0 { t("canvasDirector.stepStart") } else { index.to_string() };
                steps = steps.child(choice(("d-step", index), label, d.action == index, p).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.focus.focus(window, cx);
                        if let Some(d) = &mut this.director {
                            d.select_step(index);
                            cx.notify();
                        }
                    },
                )));
            }
            return section.child(steps);
        }
        let name = if d.action == 0 {
            t("canvasDirector.stepStart")
        } else {
            t_with("canvasDirector.stepName", &[("number", d.action.to_string())])
        };
        let fraction = d.action as f32 / count as f32;
        let track = div()
            .id("d-step-slider")
            .w_full()
            .relative()
            .h(px(24.))
            .cursor_ew_resize()
            .role(Role::Slider)
            .aria_label(t("canvasDirector.steps"))
            .aria_min_numeric_value(0.)
            .aria_max_numeric_value(count as f64)
            .aria_numeric_value(d.action as f64)
            .aria_numeric_value_step(1.)
            .aria_value(name.clone())
            .child(d.action_bounds.track())
            .child(
                div()
                    .absolute()
                    .left(px(7.))
                    .right(px(7.))
                    .top(px(10.))
                    .h(px(4.))
                    .rounded_full()
                    .bg(p.surface_pressed)
                    .child(div().h_full().w(relative(fraction)).rounded_full().bg(p.accent))
                    .child(div().absolute().left(relative(fraction)).ml(px(-7.)).top(px(-5.)).size(px(14.)).rounded_full().bg(p.accent)),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(d) = &mut this.director {
                        d.scrubbing = true;
                        d.scrub(event.position);
                        cx.notify();
                    }
                }),
            );
        section = section.child(div().t_caption().tabular().child(format!("{name} / {count}"))).child(track);
        section
    }

    fn properties(&self, p: Palette, cx: &Context<Self>) -> Div {
        let d = self.director.as_ref().unwrap();
        let mut panel = div().v_flex().gap(px(7.));
        if let Some(i) = d.item {
            let item = &d.scene["items"][i];
            let figure = item["kind"] == "figure";
            let mut colors = chips();
            for c in COLORS {
                colors = colors.child(
                    div()
                        .id(c)
                        .size(px(19.))
                        .rounded_full()
                        .bg(rgb(u32::from_str_radix(&c[1..], 16).unwrap()))
                        .when(item["color"] == c, |e| e.border_2().border_color(p.primary))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.edit_scene(cx, |d| d.scene["items"][i]["color"] = json!(c)))),
                );
            }
            panel = panel.child(label(title("color"), p)).child(colors);
            let mut modes = chips();
            for (name, mode) in [
                ("handles.translate", Mode::Translate),
                ("handles.rotate", Mode::Rotate),
                ("handles.scale", Mode::Scale),
                ("joint", Mode::Joint),
            ] {
                if !figure && mode == Mode::Joint {
                    continue;
                }
                modes = modes.child(choice(name, title(name), mode == d.mode, p).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(d) = &mut this.director {
                        d.mode = mode;
                        cx.notify();
                    }
                })));
            }
            panel = panel.child(label(title("handle"), p)).child(modes);
            if d.mode == Mode::Joint {
                let mut joints = chips();
                for joint in JOINTS {
                    joints = joints.child(choice(joint, title(&format!("joints.{joint}")), joint == d.joint, p).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Some(d) = &mut this.director {
                                d.joint = joint;
                                cx.notify();
                            }
                        },
                    )));
                }
                panel = panel.child(joints);
            }
            let (field, step) = match d.mode {
                Mode::Scale => ("scale", 0.1),
                Mode::Rotate => ("rotation", 5.),
                Mode::Joint => ("pose", 5.),
                _ => ("position", 0.1),
            };
            let current = motion::step(item, d.action);
            let v = vector(match field {
                "pose" => &current["pose"][d.joint],
                "scale" => &item[field],
                _ => &current[field],
            });
            for (n, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                let name = if field == "pose" { title(&format!("axes.{}", ["bend", "twist", "tilt"][n])) } else { axis.to_owned() };
                if field == "scale" && figure && n != 1 {
                    continue;
                }
                panel = panel.child(slider(
                    axis,
                    if field == "scale" && figure { title("height") } else { name },
                    v[n],
                    p,
                    cx,
                    move |d, delta| {
                        let step_index = if field == "scale" { 0 } else { d.action };
                        let target = motion::step_mut(&mut d.scene["items"][i], step_index);
                        let mut xyz = if field == "pose" { vector(&target["pose"][d.joint]) } else { vector(&target[field]) };
                        xyz[n] = (xyz[n] + delta * step).clamp(if field == "scale" { 0.05 } else { -1000. }, 1000.);
                        if field == "scale" && figure {
                            xyz = [xyz[n]; 3];
                        }
                        if field == "pose" {
                            target["pose"][d.joint] = json!(xyz);
                        } else {
                            target[field] = json!(xyz);
                        }
                    },
                ));
            }
            if figure {
                let mut poses = chips();
                for name in POSES {
                    poses = poses.child(choice(name, title(&format!("poses.{name}")), current["pose"] == pose(name), p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.edit_scene(cx, |d| motion::step_mut(&mut d.scene["items"][i], d.action)["pose"] = pose(name))
                        }),
                    ));
                }
                panel = panel
                    .child(label(title("pose"), p))
                    .child(poses)
                    .child(self.action_controls(array(&item["steps"]).len(), p, cx))
                    .child(label(title("character"), p));
                let mut sources = chips();
                for node in self.nodes.iter().filter(|n| media(n) == "image" && output(n)["status"] == "succeeded") {
                    let id = key(node).to_owned();
                    let index = array(&node["generation"]["outputs"]).iter().position(|o| o == output(node)).unwrap_or(0);
                    let selected = item["source"]["node"] == id;
                    sources = sources.child(choice(SharedString::from(format!("source-{id}")), edit::title(node), selected, p).on_click(
                        cx.listener(move |this, _, _, cx| {
                            this.edit_scene(cx, |d| {
                                let item = &mut d.scene["items"][i];
                                if selected {
                                    item.as_object_mut().unwrap().remove("source");
                                } else {
                                    item["source"] = json!({"node":id,"index":index});
                                }
                            })
                        }),
                    ));
                }
                panel = panel.child(sources);
            }
            panel = panel.child(
                chips()
                    .child(
                        button::outline("d-copy", t("canvas.menu.copy"))
                            .small()
                            .disabled(array(&d.scene["items"]).len() >= 60)
                            .on_click(cx.listener(|this, _, _, cx| this.edit_scene(cx, Studio::duplicate_item))),
                    )
                    .child(
                        button::outline("d-delete", t("common.delete"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.edit_scene(cx, Studio::remove_selection))),
                    ),
            );
        } else {
            let camera = active(&d.scene);
            let mut moves = chips();
            for op in MOVES {
                moves = moves.child(choice(op, title(&format!("moves.{op}")), false, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_scene(cx, |d| {
                        let keys = move_keys(d.current(), op);
                        d.camera()["keys"] = keys;
                        d.shot = 0;
                    })
                })));
            }
            let lens = (12. / (num(&camera["fov"]).to_radians() / 2.).tan()).round();
            panel = panel
                .child(slider("fov", title("lens"), lens, p, cx, move |d, n| {
                    d.camera()["fov"] = json!(((12. / (lens + n).clamp(14., 135.)).atan().to_degrees() * 200.).round() / 100.);
                }))
                .child(slider("seconds", t("common.duration"), num(&camera["seconds"]), p, cx, |d, n| {
                    d.camera()["seconds"] = json!(((num(&active(&d.scene)["seconds"]) + n) as i32).clamp(1, 15));
                }))
                .child(label(title("move"), p))
                .child(moves);
            for field in ["position", "target"] {
                panel = panel.child(label(title(field), p));
                for (n, axis) in ["X", "Y", "Z"].into_iter().enumerate() {
                    let id = if field == "position" { axis } else { ["tx", "ty", "tz"][n] };
                    panel = panel.child(slider(id, axis.into(), num(&d.current()[field][n]), p, cx, move |d, delta| {
                        let shot = d.shot;
                        let component = &mut d.camera()["keys"][shot][field][n];
                        *component = json!((num(component) + delta * 0.1).clamp(-1000., 1000.));
                    }));
                }
            }
            panel = panel.child(
                button::outline("d-camera-delete", t("common.delete"))
                    .small()
                    .disabled(array(&d.scene["cameras"]).len() < 2)
                    .on_click(cx.listener(|this, _, _, cx| this.edit_scene(cx, Studio::remove_camera))),
            );
        }
        panel
    }
}

impl Canvas {
    fn director_stage(&self, width: f32, height: f32, at: &Value, p: Palette, cx: &Context<Self>) -> AnyElement {
        let d = self.director.as_ref().unwrap();
        let mut stage = div()
            .id("director-stage")
            .relative()
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .bg(p.surface_pressed)
            .children(d.preview.clone().map(|image| img(image).size_full()))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, window, cx| {
                let factor = (-f32::from(e.delta.pixel_delta(window.line_height()).y) * 0.003).exp();
                if let Some(d) = &mut this.director {
                    if d.playing.is_some() || d.drag.is_some() {
                        return;
                    }
                    if d.free {
                        d.view = scene::orbit(&d.view, 0., 0., factor);
                        cx.notify();
                        return;
                    }
                }
                this.edit_scene(cx, |d| {
                    let shot = d.shot;
                    let key = scene::orbit(d.current(), 0., 0., factor);
                    d.camera()["keys"][shot] = key;
                });
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(d) = &mut this.director
                        && (d.free || !this.read_only)
                    {
                        d.playing = None;
                        d.drag =
                            Some(Movement { start: e.position, mode: Mode::Camera, base: d.scene.clone(), view: d.view_key().clone() });
                        cx.notify();
                    }
                }),
            );
        if d.playing.is_none() && !self.read_only {
            let mut key = at.clone();
            if d.free {
                key["fov"] = json!(45);
            }
            for (i, item) in array(&d.scene["items"]).iter().enumerate() {
                let step = if d.item == Some(i) { d.action } else { 0 };
                let mut point = vector(&motion::step(item, step)["position"]);
                point[1] += num(&item["scale"][1]) * 0.5;
                let Some((x, y)) = render::project(&d.scene, &key, point, width, height) else { continue };
                stage = stage.child(
                    div()
                        .id(("d-hit", i))
                        .absolute()
                        .left(px(x - 22.))
                        .top(px(y - 38.))
                        .w(px(44.))
                        .h(px(76.))
                        .cursor_pointer()
                        .when(d.item == Some(i), |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .top(px(34.))
                                    .left(px(18.))
                                    .size(px(9.))
                                    .rounded_full()
                                    .border_1()
                                    .border_color(p.surface)
                                    .bg(p.accent),
                            )
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                if event.modifiers.alt {
                                    return;
                                }
                                cx.stop_propagation();
                                this.focus.focus(window, cx);
                                if let Some(d) = &mut this.director {
                                    d.select_item(i);
                                    d.drag = Some(Movement {
                                        start: event.position,
                                        mode: d.mode,
                                        base: d.scene.clone(),
                                        view: d.view_key().clone(),
                                    });
                                    cx.notify();
                                }
                            }),
                        ),
                );
            }
        }
        if d.free
            && let Some(image) = &d.inset
        {
            let w = (width * 0.27).min(186.);
            let h = w / aspect(&d.scene);
            let camera = active(&d.scene)["name"].as_str().unwrap_or_default().to_owned();
            stage = stage.child(
                div()
                    .id("d-camera-inset")
                    .absolute()
                    .right(px(12.))
                    .bottom(px(12.))
                    .w(px(w))
                    .v_flex()
                    .gap(px(3.))
                    .cursor_pointer()
                    .occlude()
                    .child(div().truncate().t_caption().text_color(p.primary).bg(p.surface).px(px(4.)).child(camera))
                    .child(div().w_full().h(px(h)).border_1().border_color(p.border_strong).child(img(image.clone()).size_full()))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        if let Some(d) = &mut this.director {
                            d.select_view(false);
                            d.item = None;
                            d.mode = Mode::Camera;
                            cx.notify();
                        }
                    })),
            );
        }
        stage.into_any_element()
    }

    pub(in crate::canvas) fn director_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let editable = !self.read_only;
        let owner = self.owner();
        if self.director.as_ref().is_some_and(|d| d.preview.is_none() && d.rendering.is_none()) {
            self.focus.focus(window, cx);
        }
        let name = editable.then(|| self.director_name(window, cx));
        let (at, frame) = self.director.as_mut().unwrap().frame(window);
        self.director_preview(&at, frame, cx);
        let d = self.director.as_ref().unwrap();
        let keys = array(&active(&d.scene)["keys"]);
        let frame_ratio = aspect(&d.scene);
        let available = window.viewport_size();
        let width = (f32::from(available.width) - 515.).min((f32::from(available.height) - 240.) * frame_ratio).max(80.);
        let height = width / frame_ratio;
        let playing = d.playing.is_some();
        let stage = self.director_stage(width, height, &at, p, cx);
        let mut header = div()
            .h_flex()
            .items_center()
            .flex_none()
            .h(px(chrome::TITLE_BAR))
            .bg(p.surface)
            .px(px(12.))
            .gap(px(7.))
            .child(chrome::traffic_lights())
            .child(tool("d-back", "chevron-left", "common.back", false, p).on_click(cx.listener(|this, _, window, cx| {
                this.focus.focus(window, cx);
                this.save_director(Some(false), cx);
            })))
            .child(div().t_body_strong().child(title("label")))
            .child(div().flex_1().h_full().window_control_area(WindowControlArea::Drag));
        let conflict = d.failed && self.node(&d.id).is_none_or(|node| !merge::same(&node["scene"], &d.original));
        if (d.failed || d.failures > 0) && editable {
            let message =
                if d.failures > 0 { t("canvasInspector.retrying") } else { title(if conflict { "conflict" } else { "saveFailed" }) };
            header = header
                .child(div().t_caption().text_color(p.warning).child(message))
                .child(button::outline("d-discard", t("canvas.composer.discard")).small().disabled(d.forking || d.saving).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.director = None;
                        this.refresh(cx);
                        cx.notify();
                    }),
                ))
                .when(d.failures == 0, |el| {
                    el.child(
                        button::outline("d-fork", title("fork"))
                            .small()
                            .disabled(d.forking || self.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.fork_director(cx))),
                    )
                });
        }
        for (undo, glyph, label) in [(true, "undo", "canvas.history.undo"), (false, "redo", "canvas.history.redo")] {
            if !editable {
                break;
            }
            header = header.child(tool(glyph, glyph, label, false, p).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = &mut this.director
                    && !d.forking
                {
                    d.step(undo);
                    if d.failed {
                        this.director_sync(cx);
                    }
                    this.plan_save(cx);
                }
            })));
        }
        if editable {
            header = header.child(
                button::outline("d-save", t("common.save"))
                    .small()
                    .disabled(d.finish.is_some() || d.forking || d.retry.is_some() || conflict)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.focus.focus(window, cx);
                        this.save_director(Some(false), cx);
                    })),
            );
        }
        let mut ratios = chips();
        for (id, free) in [("free", true), ("camera", false)] {
            ratios = ratios.child(choice(SharedString::from(format!("view-{id}")), title(id), d.free == free, p).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(d) = &mut this.director {
                        d.select_view(free);
                        cx.notify();
                    }
                },
            )));
        }
        for ratio in RATIOS {
            if !editable {
                if d.scene["ratio"] == ratio {
                    ratios = ratios.child(label(ratio, p));
                }
                continue;
            }
            ratios =
                ratios.child(choice(ratio, ratio.into(), d.scene["ratio"] == ratio, p).on_click(cx.listener(move |this, _, _, cx| {
                    this.edit_scene(cx, |d| d.scene["ratio"] = json!(ratio));
                })));
        }
        let mut shots = chips().items_center();
        if motion::playable(&d.scene) {
            let progress = if let Frame::At(t) = frame { t } else { 0. };
            let duration = num(&active(&d.scene)["seconds"]).to_string();
            shots = shots
                .child(
                    tool(
                        "d-play",
                        if playing { "pause" } else { "play" },
                        if playing { "canvas.director.stop" } else { "canvasDirector.play" },
                        playing,
                        p,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(d) = &mut this.director {
                            d.playing = d.playing.is_none().then(|| (Instant::now(), Arc::new(d.scene.clone())));
                            cx.notify();
                        }
                    })),
                )
                .child(
                    div()
                        .w(px(86.))
                        .h(px(4.))
                        .rounded_full()
                        .bg(p.surface_pressed)
                        .child(div().h_full().w(relative(progress)).rounded_full().bg(p.accent)),
                )
                .child(
                    div()
                        .t_caption()
                        .tabular()
                        .text_color(p.secondary)
                        .child(t_with("canvas.director.secondsValue", &[("count", duration)])),
                );
        }
        for i in 0..keys.len() {
            shots = shots.child(choice(("d-shot", i), (i + 1).to_string(), i == d.shot, p).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    if let Some(d) = &mut this.director {
                        d.shot = i;
                        d.select_view(false);
                        d.item = None;
                        d.mode = Mode::Camera;
                        cx.notify();
                    }
                },
            )));
        }
        if editable {
            shots = shots
                .child(tool("d-key-add", "plus", "canvas.director.addKey", false, p).on_click(cx.listener(move |this, _, window, cx| {
                    this.focus.focus(window, cx);
                    this.edit_scene(cx, |d| {
                        let shot = d.shot + 1;
                        let keys = d.camera()["keys"].as_array_mut().unwrap();
                        if keys.len() < 12 {
                            keys.insert(shot, at.clone());
                            d.shot = shot;
                            d.item = None;
                            d.mode = Mode::Camera;
                            d.select_view(false);
                        }
                    })
                })))
                .child(
                    tool("d-key-remove", "remove", "canvas.director.removeKey", false, p)
                        .on_click(cx.listener(|this, _, _, cx| this.edit_scene(cx, Studio::remove_key))),
                );
        }
        let mut choices = chips();
        let draftable = owner && self.director_draftable(&d.outputs, cx);
        for kind in ["color", "depth", "skeleton", "video", "bones", "drafts"] {
            if kind == "drafts" && !draftable {
                choices = choices.child(div().px(px(9.)).py(px(6.)).t_caption().text_color(p.secondary).opacity(0.55).child(title(kind)));
                continue;
            }
            let active = if kind == "drafts" { d.drafts } else { d.outputs.iter().any(|k| k == kind) };
            let text = if kind == "drafts" { title("drafts") } else { output::label(kind) };
            choices = choices.child(choice(kind, text, active, p).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(d) = &mut this.director {
                    if kind == "drafts" {
                        d.drafts = !d.drafts;
                    } else if output::is_video(kind) && !motion::playable(&d.scene) {
                        toast::error(cx, t("canvasDirector.videoNeedsKeys"));
                    } else if active {
                        d.outputs.retain(|k| k != kind);
                    } else {
                        d.outputs.push(kind.to_owned());
                    }
                    cx.notify();
                }
            })));
        }
        let center = div()
            .v_flex()
            .h_full()
            .flex_1()
            .min_w_0()
            .items_center()
            .p(px(12.))
            .gap(px(10.))
            .child(ratios)
            .child(div().flex().flex_1().items_center().child(stage))
            .child(shots);
        let side = div()
            .h_full()
            .w(px(282.))
            .flex_none()
            .bg(p.surface)
            .v_flex()
            .p(px(14.))
            .gap(px(8.))
            .when_some(name, |side, name| {
                side.child(
                    div()
                        .id("director-properties")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .v_flex()
                        .gap(px(6.))
                        .child(label(title("name"), p))
                        .child(name)
                        .child(self.properties(p, cx)),
                )
            })
            .when(!editable, |side| {
                side.child(label(t("canvas.share.view"), p))
                    .child(label(title("camera"), p))
                    .child(active(&d.scene)["name"].as_str().unwrap_or_default().to_owned())
                    .child(label(t("common.duration"), p))
                    .child(format!("{} s", num(&active(&d.scene)["seconds"])))
            })
            .when(owner, |side| {
                side.child(choices).child(
                    button::primary("d-render", t_with("canvas.director.renderCount", &[("count", d.outputs.len().to_string())]))
                        .disabled(d.outputs.is_empty() || d.finish.is_some() || self.fetching || d.failed || d.failures > 0)
                        .fill()
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.focus.focus(window, cx);
                            this.save_director(Some(true), cx);
                        })),
                )
            });
        div()
            .size_full()
            .v_flex()
            .track_focus(&self.focus)
            .bg(p.background)
            .text_color(p.primary)
            .child(header.child(chrome::window_controls()))
            .child(div().h_flex().flex_1().min_h_0().child(self.object_list(p, cx)).child(center).child(side))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if e.pressed_button == Some(MouseButton::Left) {
                    this.move_object(e.position, cx);
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(d) = &mut this.director {
                        d.scrubbing = false;
                        let Some(move_op) = d.drag.take() else { return };
                        d.last_frame = None;
                        if !this.read_only && d.scene != move_op.base {
                            d.checkpoint(move_op.base);
                            this.plan_save(cx);
                        } else {
                            cx.notify();
                        }
                        this.director_sync(cx);
                    }
                }),
            )
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                let key = &e.keystroke;
                if !this.focus.is_focused(window) || key.modifiers.alt {
                    return;
                }
                let Some(d) = &mut this.director else { return };
                if d.drag.is_some() || d.finish.is_some() || d.forking {
                    return;
                }
                let command = key.modifiers.platform || key.modifiers.control;
                match (command, key.key.as_str()) {
                    (false, "escape") if d.selected() => d.deselect(),
                    (false, "escape") => this.save_director(Some(false), cx),
                    _ if this.read_only => return,
                    (true, "z") => {
                        d.step(!key.modifiers.shift);
                        if d.failed {
                            this.director_sync(cx);
                        }
                        this.plan_save(cx);
                    }
                    (true, "d") if d.item.is_some() => this.edit_scene(cx, Studio::duplicate_item),
                    (false, "delete" | "backspace") if d.item.is_some() && d.action > 0 => this.edit_scene(cx, Studio::remove_step),
                    (false, "delete" | "backspace") if d.selected() => this.edit_scene(cx, Studio::remove_selection),
                    (false, "left" | "right") if d.item.is_some() => {
                        d.select_step(if key.key == "left" { d.action.saturating_sub(1) } else { d.action + 1 });
                    }
                    (false, "w") if d.item.is_some() => d.mode = Mode::Translate,
                    (false, "e") if d.item.is_some() => d.mode = Mode::Rotate,
                    (false, "r") if d.item.is_some() => d.mode = Mode::Scale,
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }
}
