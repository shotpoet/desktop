//! 多角度与灯光共用参考图和图片生成参数，每个选中的视角建立一个下游草稿

mod orbit;
mod settings;

use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use shotpoet_core::api::models::{InputMode, Kind, Model};

use super::{Canvas, HEAD, LAYOUT_VERSION, Rect, array, key, new_key, output};
use crate::{
    i18n::{t, t_with},
    images::Images,
    theme::{ThemeExt, Typography},
    ui::{button, popup::BoundsCell, segmented::segmented, toast},
};
use orbit::{Drag, Slider};
use settings::Menu;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Single,
    Turnaround,
    Cameras,
    Light,
}

const SHOTS: [&str; 4] = ["closeUp", "medium", "full", "wide"];
const CAMERAS: [(i32, i32, &str); 8] = [
    (0, 0, "closeUp"),
    (45, 0, "medium"),
    (-45, 0, "medium"),
    (90, 0, "full"),
    (180, 0, "full"),
    (0, -35, "medium"),
    (30, 40, "wide"),
    (0, 85, "wide"),
];

fn side(yaw: i32) -> String {
    let names = ["front", "frontRight", "right", "backRight", "back", "backLeft", "left", "frontLeft"];
    let index = (yaw + 22).div_euclid(45).rem_euclid(8) as usize;
    t(&format!("canvas.camera.sides.{}", names[index]))
}

fn elevation(pitch: i32) -> String {
    let height = match pitch {
        70.. => "top",
        15.. => "high",
        -14.. => "level",
        _ => "low",
    };
    t(&format!("canvas.camera.heights.{height}"))
}

fn shot_name(shot: &str) -> String {
    t(&format!("canvas.camera.shots.{shot}"))
}

fn view_prompt(yaw: i32, pitch: i32, shot: &str) -> String {
    t_with(
        "canvas.camera.viewPrompt",
        &[
            ("side", side(yaw)),
            ("yaw", yaw.abs().to_string()),
            ("height", elevation(pitch)),
            ("pitch", pitch.abs().to_string()),
            ("shot", shot_name(shot)),
        ],
    )
}

fn editable(model: &Model) -> bool {
    model.kind == Kind::Image && model.capabilities_of(Some(InputMode::Image)).max_references > 0
}

pub(super) fn can_reshoot(models: &[Model]) -> bool {
    models.iter().any(editable)
}

fn output_index(node: &Value) -> usize {
    let item = output(node);
    array(&node["generation"]["outputs"]).iter().position(|v| std::ptr::eq(v, item)).unwrap_or(0)
}

pub(super) struct Reshoot {
    source: String,
    index: usize,
    version: Value,
    image_id: Value,
    draft: Value,
    prompts: Vec<String>,
}

impl EventEmitter<Reshoot> for Camera {}

pub(super) struct Camera {
    source: String,
    version: Value,
    image_id: Value,
    index: usize,
    image: Option<Arc<Image>>,
    mode: Mode,
    yaw: i32,
    pitch: i32,
    shot: &'static str,
    brightness: i32,
    temperature: i32,
    soft: bool,
    turnaround: [bool; 3],
    cameras: [bool; 8],
    camera_rows: usize,
    drag: Option<Drag>,
    sliders: [(FocusHandle, BoundsCell); 4],
    models: Vec<Model>,
    icons: Images,
    pub(super) draft: Value,
    search: Entity<InputState>,
    menu: Option<Menu>,
    model_button: BoundsCell,
    settings_button: BoundsCell,
}

impl Camera {
    pub(super) fn new(
        light: bool,
        node: &Value,
        models: &[Model],
        previous: &Value,
        image: Option<Arc<Image>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let models = models.iter().filter(|m| editable(m)).cloned().collect::<Vec<_>>();
        let search = cx.new(|cx| InputState::new(window, cx).placeholder(t("common.search")));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        Self {
            source: key(node).to_owned(),
            version: node["generation"]["key"].clone(),
            image_id: output(node)["id"].clone(),
            index: output_index(node),
            image,
            mode: if light { Mode::Light } else { Mode::Single },
            yaw: 45,
            pitch: if light { 30 } else { 0 },
            shot: "medium",
            brightness: 3,
            temperature: 5500,
            soft: true,
            turnaround: [true; 3],
            cameras: [true; 8],
            camera_rows: 3,
            drag: None,
            sliders: std::array::from_fn(|_| (cx.focus_handle().tab_stop(true), BoundsCell::default())),
            draft: settings::reference_draft(node, &models, previous),
            models,
            icons: Images::default(),
            search,
            menu: None,
            model_button: BoundsCell::default(),
            settings_button: BoundsCell::default(),
        }
    }

    pub(super) fn with_icons(mut self, icons: Images) -> Self {
        self.icons = icons;
        self
    }

    pub(super) fn searching(&self, window: &Window, cx: &App) -> bool {
        self.search.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn set_image(&mut self, image: Arc<Image>, cx: &mut Context<Self>) {
        self.image = Some(image);
        cx.notify();
    }

    pub(super) fn height(&self) -> f32 {
        match self.mode {
            Mode::Light => 404.,
            Mode::Single => 332.,
            Mode::Turnaround => 160.,
            Mode::Cameras => 120. + self.camera_rows as f32 * 40.,
        }
    }

    fn light_prompt(&self) -> String {
        let tone = if self.temperature < 4500 {
            "warm"
        } else if self.temperature > 6000 {
            "cool"
        } else {
            "neutral"
        };
        t_with(
            "canvas.camera.lightPrompt",
            &[
                ("side", side(self.yaw)),
                ("yaw", self.yaw.abs().to_string()),
                ("pitch", self.pitch.to_string()),
                ("brightness", t(&format!("canvas.camera.levels.{}", self.brightness))),
                ("temperature", self.temperature.to_string()),
                ("tone", t(&format!("canvas.camera.tones.{tone}"))),
                ("quality", t(if self.soft { "canvas.camera.softLight" } else { "canvas.camera.hardLight" })),
            ],
        )
    }

    fn prompts(&self) -> Vec<String> {
        match self.mode {
            Mode::Light => vec![self.light_prompt()],
            Mode::Single => vec![view_prompt(self.yaw, self.pitch, self.shot)],
            Mode::Turnaround => [0, 90, 180]
                .into_iter()
                .zip(self.turnaround)
                .filter(|(_, on)| *on)
                .map(|(yaw, _)| t_with("canvas.camera.turnaroundPrompt", &[("side", side(yaw))]))
                .collect(),
            Mode::Cameras => CAMERAS
                .into_iter()
                .zip(self.cameras)
                .filter(|(_, on)| *on)
                .map(|((yaw, pitch, shot), _)| view_prompt(yaw, pitch, shot))
                .collect(),
        }
    }

    fn presets(&self, cx: &Context<Self>) -> Div {
        let p = cx.theme();
        let views = self.mode == Mode::Turnaround;
        let labels: Vec<_> = if views {
            [0, 90, 180].into_iter().map(side).zip(self.turnaround).collect()
        } else {
            CAMERAS
                .into_iter()
                .map(|(yaw, pitch, shot)| format!("{} · {} · {}", side(yaw), elevation(pitch), shot_name(shot)))
                .zip(self.cameras)
                .collect()
        };
        let entity = cx.entity().downgrade();
        let old_rows = self.camera_rows;
        div()
            .h_flex()
            .flex_wrap()
            .flex_none()
            .gap(px(8.))
            .on_children_prepainted(move |items, _, cx| {
                if views || items.is_empty() {
                    return;
                }
                let rows = 1 + items.windows(2).filter(|pair| pair[0].origin.y != pair[1].origin.y).count();
                if rows != old_rows {
                    let camera = entity.clone();
                    cx.defer(move |cx| {
                        let _ = camera.update(cx, |this, cx| {
                            this.camera_rows = rows;
                            cx.notify();
                        });
                    });
                }
            })
            .children(labels.into_iter().enumerate().map(|(i, (label, on))| {
                div()
                    .id(("view-preset", i))
                    .role(Role::Button)
                    .aria_label(label.clone())
                    .aria_toggled(if on { Toggled::True } else { Toggled::False })
                    .flex_none()
                    .h(px(32.))
                    .px(px(12.))
                    .rounded_full()
                    .h_flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .bg(if on { p.primary } else { p.surface_hover })
                    .text_color(if on { p.inverse } else { p.secondary })
                    .when(!on, |el| el.hover(|style| style.bg(p.surface_pressed)))
                    .t_small()
                    .whitespace_nowrap()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if views {
                            this.turnaround[i] = !on;
                        } else {
                            this.cameras[i] = !on;
                        }
                        cx.notify();
                    }))
            }))
    }

    fn controls(&self, cx: &Context<Self>) -> Div {
        let entity = cx.entity().downgrade();
        let controls =
            div().v_flex().flex_1().min_w_0().gap(px(12.)).child(self.slider(Slider::Yaw, cx)).child(self.slider(Slider::Pitch, cx));
        let controls = if self.mode == Mode::Light {
            controls.child(self.slider(Slider::Brightness, cx)).child(self.slider(Slider::Temperature, cx)).child(segmented(
                "light-quality",
                vec![(true, t("canvas.camera.soft").into()), (false, t("canvas.camera.hard").into())],
                &self.soft,
                cx,
                move |soft, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.soft = soft;
                        cx.notify();
                    });
                },
            ))
        } else {
            let options = SHOTS.into_iter().map(|s| (s, shot_name(s).into())).collect();
            controls.child(field("shot", cx).child(segmented("camera-shot", options, &self.shot, cx, move |shot, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.shot = shot;
                    cx.notify();
                });
            })))
        };
        div().flex().gap(px(16.)).child(self.orbit(cx)).child(controls)
    }
}

fn field(name: &str, cx: &App) -> Div {
    div().v_flex().gap(px(4.)).child(div().t_caption().text_color(cx.theme().secondary).child(t(&format!("canvas.camera.{name}"))))
}

impl Render for Camera {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body =
            div().relative().v_flex().w(px(520.)).h(px(self.height())).px(px(16.)).pt(px(8.)).pb(px(16.)).text_color(cx.theme().primary);
        if self.mode != Mode::Light {
            let entity = cx.entity().downgrade();
            let modes = [(Mode::Single, "single"), (Mode::Turnaround, "turnaround"), (Mode::Cameras, "cameras")]
                .into_iter()
                .map(|(mode, key)| (mode, t(&format!("canvas.camera.modes.{key}")).into()))
                .collect();
            body = body
                .child(segmented("camera-mode", modes, &self.mode, cx, move |mode, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.mode = mode;
                        cx.notify();
                    });
                }))
                .child(div().h(px(12.)).flex_none());
        }
        let main = match self.mode {
            Mode::Single | Mode::Light => self.controls(cx),
            _ => self.presets(cx),
        };
        let count = match self.mode {
            Mode::Turnaround => self.turnaround.iter().filter(|&&on| on).count(),
            Mode::Cameras => self.cameras.iter().filter(|&&on| on).count(),
            _ => 1,
        };
        let add = button::dark("camera-add", t_with("canvas.script.add", &[("count", count.to_string())]))
            .disabled(count == 0 || self.models.is_empty())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.emit(Reshoot {
                    source: this.source.clone(),
                    index: this.index,
                    version: this.version.clone(),
                    image_id: this.image_id.clone(),
                    draft: this.draft.clone(),
                    prompts: this.prompts(),
                });
            }));
        body.child(main)
            .child(div().h_flex().mt(px(16.)).gap(px(4.)).child(self.buttons(cx)).child(div().flex_1()).child(add))
            .when(self.drag.is_some(), |el| el.child(self.gesture_layer(cx)))
            .children(self.menu(window, cx))
    }
}

impl Canvas {
    pub(super) fn reshoot(&mut self, event: &Reshoot, cx: &mut Context<Self>) {
        if self.busy || !self.owner() || self.board.is_empty() || !self.reshoot_pending.is_empty() || event.prompts.is_empty() {
            return;
        }
        let Some(source) = self.nodes.iter().find(|n| {
            key(n) == event.source
                && n["generation"]["key"] == event.version
                && output_index(n) == event.index
                && output(n)["id"] == event.image_id
                && output(n)["status"] == "succeeded"
                && output(n)["deletedAt"].is_null()
        }) else {
            toast::error(cx, t("canvas.run.reason.changed"));
            return;
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        let order = self.nodes.iter().filter_map(|n| n["order"].as_i64()).fold(now, |next, v| next.max(v.saturating_add(1)));
        let inputs = json!([{"node":event.source,"role":"ref","index":event.index}]);
        let free = |node: &Value| node["x"].is_number() && node["y"].is_number();
        let mut placed = self.nodes.iter().filter(|n| free(n)).map(Rect::from_node).collect::<Vec<_>>();
        let origin = Rect::from_node(source);
        let mut nodes = Vec::with_capacity(event.prompts.len());
        for (i, prompt) in event.prompts.iter().enumerate() {
            let mut node = json!({"key":new_key(),"kind":"draft","draft":event.draft,"inputs":inputs,
                "chosen":0,"x":null,"y":null,"order":order.saturating_add(i as i64),"createdAt":now+i as i64});
            node["draft"]["prompt"] = json!([prompt]);
            if source["frame"].as_str().is_some_and(|s| !s.is_empty()) {
                node["frame"] = source["frame"].clone();
            }
            if !self.auto && free(source) {
                let mut at = Rect { x: origin.x + origin.w + 160., y: origin.y, ..Rect::from_node(&node) };
                while let Some(other) = placed.iter().find(|b| {
                    at.x < b.x + b.w + 16. && at.x + at.w + 16. > b.x && at.y - HEAD < b.y + b.h + 16. && at.y + at.h + 16. > b.y - HEAD
                }) {
                    at.y += ((other.y + other.h + 16. + HEAD - at.y) / 40.).ceil().max(1.) * 40.;
                }
                node["x"] = json!(at.x);
                node["y"] = json!(at.y);
                placed.push(at);
            }
            nodes.push(node);
        }
        self.flush_inspector(cx);
        self.reshoot_pending = nodes.iter().map(|node| key(node).to_owned()).collect();
        self.send(
            reqwest::Method::POST,
            self.endpoint("nodes/batch"),
            json!({"nodes":nodes,"frames":[],"layoutVersion":LAYOUT_VERSION}),
            cx,
        );
    }
}
