//! 多角度与灯光共用参考图和图片生成参数，每个选中的视角建立一个下游草稿

mod orbit;
mod settings;

use crate::ui::wash::Wash as _;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use shotpoet_core::api::models::{InputMode, Kind, Model};

use super::{
    Canvas, Rect, key, layout, media, new_key, output,
    photo::bar::{self, Leave, Opened},
};
use crate::{
    i18n::{t, t_with},
    images::Images,
    theme::{Palette, ThemeExt, Typography},
    ui::{
        icon, menu,
        popup::{Align, BoundsCell, Place, Side},
        segmented::segmented,
        switch::switch,
        toast, tooltip,
    },
};
use orbit::{Drag, Slider};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Single,
    Turnaround,
    Cameras,
    Light,
}

const SHOTS: [&str; 4] = ["closeUp", "medium", "full", "wide"];
/// 各景别在滑杆上的位置，中景居中
const DISTANCES: [i32; 4] = [0, 50, 75, 100];
/// 预设视角：名称、水平角度、俯仰与景别。第一项为自定义
const VIEWS: [(&str, i32, i32, &str); 7] = [
    ("custom", 45, 0, "medium"),
    ("fisheye", 0, 0, "medium"),
    ("dutch", 0, 0, "medium"),
    ("high", 0, 45, "medium"),
    ("low", 0, -30, "medium"),
    ("overhead", 0, 60, "full"),
    ("back", 180, 0, "medium"),
];
/// 主光源的六个方位
const LAMPS: [(&str, i32, i32); 6] =
    [("left", -90, 0), ("top", 0, 90), ("right", 90, 0), ("front", 0, 0), ("bottom", 0, -90), ("back", 180, 0)];
/// 可选的灯光颜色
const TINTS: [(&str, u32); 8] = [
    ("amber", 0xFFB353),
    ("gold", 0xFFDD99),
    ("red", 0xE0523F),
    ("pink", 0xF08CB4),
    ("purple", 0x9A7BE0),
    ("blue", 0x5B8DEF),
    ("cyan", 0x5CC8D0),
    ("green", 0x7DBB6E),
];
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

pub(super) struct Reshoot {
    draft: Value,
    prompts: Vec<String>,
}

impl EventEmitter<Reshoot> for Camera {}
impl EventEmitter<Leave> for Camera {}

pub(super) struct Camera {
    image: Option<Arc<Image>>,
    mode: Mode,
    yaw: i32,
    pitch: i32,
    /// 球体累计转过的水平角度，跨过正后方时继续同向转动
    spin: f32,
    shot: &'static str,
    /// 选用的预设视角，调整任一参数后回到自定义
    view: usize,
    /// 在提示词中加入补充描述
    noting: bool,
    note: Entity<InputState>,
    brightness: i32,
    tint: Option<usize>,
    /// 由模型决定灯光
    smart: bool,
    /// 轮廓光
    rim: bool,
    /// 从正前方查看灯光
    facing: bool,
    turnaround: [bool; 3],
    cameras: [bool; 8],
    drag: Option<Drag>,
    sliders: [(FocusHandle, BoundsCell); 4],
    models: Vec<Model>,
    icons: Images,
    pub(super) draft: Value,
    menu: Opened,
    /// 打开生成参数面板
    tuning: bool,
    /// 模式、模型、参数与颜色按钮的位置
    anchors: [BoundsCell; 4],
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
        let note = cx.new(|cx| InputState::new(window, cx).placeholder(t("desktop.canvas.angle.note")));
        cx.subscribe(&note, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })
        .detach();
        let mut camera = Self {
            image,
            mode: if light { Mode::Light } else { Mode::Single },
            yaw: 0,
            pitch: 0,
            spin: 0.,
            shot: "medium",
            view: 0,
            noting: false,
            note,
            brightness: 50,
            tint: None,
            smart: false,
            rim: false,
            facing: false,
            turnaround: [true; 3],
            cameras: [true; 8],
            drag: None,
            sliders: std::array::from_fn(|_| (cx.focus_handle().tab_stop(true), BoundsCell::default())),
            draft: settings::reference_draft(node, &models, previous),
            models,
            icons: Images::default(),
            menu: None,
            tuning: false,
            anchors: Default::default(),
        };
        if !light {
            camera.choose(0);
        }
        camera
    }

    pub(super) fn with_icons(mut self, icons: Images) -> Self {
        self.icons = icons;
        self
    }

    /// 焦点在补充描述的输入框里
    pub(super) fn typing(&self, window: &Window, cx: &App) -> bool {
        self.note.read(cx).focus_handle(cx).is_focused(window)
    }

    pub(super) fn set_image(&mut self, image: Arc<Image>, cx: &mut Context<Self>) {
        self.image = Some(image);
        cx.notify();
    }

    pub(super) fn height(&self) -> f32 {
        match self.mode {
            Mode::Light | Mode::Single => 408.,
            Mode::Turnaround => 156.,
            Mode::Cameras => 236.,
        }
    }

    /// 手动调整参数后不再属于预设
    fn touch(&mut self) {
        self.view = 0;
    }

    fn choose(&mut self, view: usize) {
        let (_, yaw, pitch, shot) = VIEWS[view];
        self.turn_to(yaw, pitch);
        self.shot = shot;
        self.view = view;
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Light {
            self.turn_to(0, 0);
            self.brightness = 50;
            (self.tint, self.smart, self.rim) = (None, false, false);
        } else {
            self.choose(0);
            self.noting = false;
            self.note.update(cx, |input, cx| input.set_value("", window, cx));
            (self.turnaround, self.cameras) = ([true; 3], [true; 8]);
        }
        cx.notify();
    }

    fn tint(&self) -> Option<u32> {
        self.tint.map(|i| TINTS[i].1)
    }

    fn lamp(&self) -> Option<&'static str> {
        LAMPS.iter().find(|(_, yaw, pitch)| *pitch == self.pitch && (pitch.abs() == 90 || (*yaw - self.yaw) % 360 == 0)).map(|lamp| lamp.0)
    }

    fn light_prompt(&self) -> String {
        let rim = if self.rim { t("desktop.canvas.light.prompt.rim") } else { String::new() };
        if self.smart {
            return t_with("desktop.canvas.light.prompt.smart", &[("rim", rim)]);
        }
        let side = match self.lamp() {
            Some(name) => t(&format!("desktop.canvas.light.side.{name}")),
            None => side(self.yaw),
        };
        let tint = match self.tint {
            Some(i) => t_with("desktop.canvas.light.prompt.tint", &[("color", t(&format!("desktop.canvas.light.color.{}", TINTS[i].0)))]),
            None => t("desktop.canvas.light.prompt.plain"),
        };
        t_with(
            "desktop.canvas.light.prompt.main",
            &[
                ("side", side),
                ("yaw", self.yaw.to_string()),
                ("pitch", self.pitch.to_string()),
                ("brightness", self.brightness.to_string()),
                ("tint", tint),
                ("rim", rim),
            ],
        )
    }

    fn prompts(&self, cx: &App) -> Vec<String> {
        let mut prompts = match self.mode {
            Mode::Light => vec![self.light_prompt()],
            Mode::Single => {
                let lens = match VIEWS[self.view].0 {
                    lens @ ("fisheye" | "dutch") => t(&format!("desktop.canvas.angle.lens.{lens}")),
                    _ => String::new(),
                };
                vec![format!("{}{lens}", view_prompt(self.yaw, self.pitch, self.shot))]
            }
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
                .collect::<Vec<_>>(),
        };
        let note = self.note.read(cx).value();
        if self.mode == Mode::Single && self.noting && !note.trim().is_empty() {
            for prompt in &mut prompts {
                prompt.push('\n');
                prompt.push_str(note.trim());
            }
        }
        prompts
    }

    /// 要生成的视角数
    fn count(&self) -> usize {
        match self.mode {
            Mode::Turnaround => self.turnaround.iter().filter(|&&on| on).count(),
            Mode::Cameras => self.cameras.iter().filter(|&&on| on).count(),
            _ => 1,
        }
    }

    fn open_menu(&mut self, at: &BoundsCell, entries: Vec<menu::Entry>, width: f32, cx: &mut Context<Self>) {
        let view = cx.new(|_| menu::MenuView::new(entries, width).max_height(360.));
        cx.subscribe(&view, |this, _, _, cx| {
            this.menu = None;
            cx.notify();
        })
        .detach();
        self.menu = Some((at.get(), view));
        cx.notify();
    }

    fn chip(&self, id: impl Into<ElementId>, label: String, on: bool, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .h(px(32.))
            .px(px(8.))
            .min_w_0()
            .rounded(px(8.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .bg(if on { p.primary } else { p.background })
            .text_color(if on { p.surface } else { p.primary })
            .when(!on, |d| d.wash(p.surface_hover).t_body())
            .when(on, |d| d.t_body_strong())
            .tooltip(tooltip::text(label.clone()))
            .child(div().min_w_0().truncate().child(label))
    }

    /// 三视图与多机位的视角，可以多选
    fn set(&self, p: Palette, cx: &Context<Self>) -> Div {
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
        div().v_flex().gap(px(8.)).children(labels.chunks(3).enumerate().map(|(row, items)| {
            div().h_flex().gap(px(8.)).children(items.iter().enumerate().map(|(column, (label, on))| {
                let (i, on) = (row * 3 + column, *on);
                self.chip(("view-preset", i), label.clone(), on, p).w(px(200.)).on_click(cx.listener(move |this, _, _, cx| {
                    if views {
                        this.turnaround[i] = !on;
                    } else {
                        this.cameras[i] = !on;
                    }
                    cx.notify();
                }))
            }))
        }))
    }

    /// 一行参数：名称、滑杆与数值
    fn line(&self, slider: Slider, p: Palette, cx: &Context<Self>) -> Div {
        div()
            .h_flex()
            .items_center()
            .h(px(32.))
            .child(div().w(px(76.)).flex_none().truncate().t_body().text_color(p.secondary).child(t(slider.name())))
            .child(div().w(px(200.)).flex_none().child(self.slider(slider, true, cx)))
            .child(
                div()
                    .ml(px(12.))
                    .w(px(64.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .flex()
                    .items_center()
                    .t_body_strong()
                    .tabular()
                    .child(div().min_w_0().truncate().child(slider.label(self))),
            )
    }

    fn single(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let views = VIEWS.iter().enumerate().map(|(i, (name, ..))| {
            self.chip(("camera-view", i), t(&format!("desktop.canvas.angle.view.{name}")), self.view == i, p).w(px(80.)).on_click(
                cx.listener(move |this, _, _, cx| {
                    this.choose(i);
                    cx.notify();
                }),
            )
        });
        let views = div().h_flex().gap(px(8.)).children(views.collect::<Vec<_>>());
        let entity = cx.entity().downgrade();
        let toggle = switch("camera-note", self.noting, window, cx, move |on, window, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.noting = on;
                if on {
                    this.note.update(cx, |input, cx| input.focus(window, cx));
                }
                cx.notify();
            });
        })
        .into_any_element();
        let note = self.noting.then(|| {
            div()
                .h(px(36.))
                .w(px(352.))
                .px(px(4.))
                .rounded(px(8.))
                .bg(p.background)
                .flex()
                .items_center()
                .child(Input::new(&self.note).appearance(false).bordered(false).aria_label(t("desktop.canvas.angle.prompt")))
        });
        let orbit = self.orbit(240., 240., window, cx);
        let lines = div()
            .v_flex()
            .pt(px(12.))
            .gap(px(16.))
            .child(self.line(Slider::Yaw, p, cx))
            .child(self.line(Slider::Pitch, p, cx))
            .child(self.line(Slider::Shot, p, cx))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .h(px(32.))
                    .child(div().w(px(76.)).flex_none().truncate().t_body().text_color(p.secondary).child(t("desktop.canvas.angle.prompt")))
                    .child(toggle),
            )
            .children(note.map(|d| d.mt(px(-8.))));
        div().v_flex().gap(px(12.)).child(views).child(div().flex().gap(px(20.)).child(orbit).child(lines))
    }

    fn light(&self, p: Palette, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let entity = cx.entity().downgrade();
        let side = segmented(
            "light-view",
            vec![(false, t("desktop.canvas.light.perspective").into()), (true, t("desktop.canvas.light.front").into())],
            &self.facing,
            cx,
            move |facing, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.facing = facing;
                    cx.notify();
                });
            },
        );
        let orbit = self.orbit(216., 236., window, cx);
        let entity = cx.entity().downgrade();
        let smart = switch("light-smart", self.smart, window, cx, move |on, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.smart = on;
                cx.notify();
            });
        })
        .into_any_element();
        let entity = cx.entity().downgrade();
        let rim = switch("light-rim", self.rim, window, cx, move |on, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.rim = on;
                cx.notify();
            });
        })
        .into_any_element();
        let name = |key: &str| div().flex_none().t_body().text_color(p.secondary).child(t(&format!("desktop.canvas.light.{key}")));
        let help = |id: &'static str| {
            div()
                .id(id)
                .size(px(24.))
                .ml(px(4.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon("help-circle", 16, p.tertiary))
                .tooltip(tooltip::text(t(&format!("desktop.canvas.light.help.{id}"))))
        };
        let enabled = !self.smart;
        let at = self.anchors[3].clone();
        let swatch = div()
            .id("light-color")
            .relative()
            .w(px(52.))
            .h(px(24.))
            .rounded(px(8.))
            .border_1()
            .border_color(p.border)
            .bg(self.tint().map_or(p.surface, rgb))
            .child(self.anchors[3].track())
            .when(self.tint.is_none(), |d| d.child(slash(p)))
            .when(enabled, |d| {
                d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    let target = cx.weak_entity();
                    let entry = menu::Entry::Custom(std::rc::Rc::new(move |_, cx, close| tints(target.clone(), close, cx)));
                    this.open_menu(&at, vec![entry], 164., cx);
                }))
            });
        let lamp = self.lamp();
        let lamps = LAMPS.chunks(3).map(|row| {
            div().h_flex().gap(px(8.)).children(row.iter().map(|&(name, yaw, pitch)| {
                let label = t(&format!("desktop.canvas.light.side.{name}"));
                self.chip(SharedString::from(format!("light-{name}")), label, enabled && lamp == Some(name), p).flex_1().when(
                    enabled,
                    |d| {
                        d.on_click(cx.listener(move |this, _, _, cx| {
                            this.turn_to(yaw, pitch);
                            cx.notify();
                        }))
                    },
                )
            }))
        });
        let heading = |key: &str| div().t_body_strong().font_weight(FontWeight::SEMIBOLD).child(t(&format!("desktop.canvas.light.{key}")));
        let global = div()
            .h_flex()
            .h(px(24.))
            .items_center()
            .child(heading("global"))
            .child(div().flex_1())
            .child(name("smart"))
            .child(div().ml(px(8.)).child(smart));
        let brightness = div()
            .h_flex()
            .h(px(32.))
            .mt(px(10.))
            .items_center()
            .child(name("brightness"))
            .child(help("brightness"))
            .child(div().ml(px(8.)).flex_1().min_w_0().child(self.slider(Slider::Brightness, enabled, cx)))
            .child(
                div()
                    .ml(px(8.))
                    .w(px(76.))
                    .h(px(32.))
                    .px(px(8.))
                    .rounded(px(8.))
                    .bg(p.background)
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .t_caption_strong()
                    .tabular()
                    .text_color(p.secondary)
                    .child(icon("sun", 16, p.secondary))
                    .child(Slider::Brightness.label(self)),
            );
        let color = div()
            .h_flex()
            .h(px(24.))
            .mt(px(10.))
            .items_center()
            .child(name("tint"))
            .child(help("tint"))
            .child(div().ml(px(8.)).child(swatch));
        let controls = div()
            .v_flex()
            .w(px(264.))
            .child(global)
            .child(
                div()
                    .v_flex()
                    .when(!enabled, |d| d.opacity(0.36))
                    .child(brightness)
                    .child(color)
                    .child(div().mt(px(18.)).child(heading("main")))
                    .child(div().v_flex().mt(px(16.)).gap(px(8.)).children(lamps)),
            )
            .child(
                div().h_flex().h(px(24.)).mt(px(22.)).items_center().child(name("rim")).child(help("rim")).child(div().flex_1()).child(rim),
            );
        div().flex().gap(px(16.)).child(div().v_flex().w(px(216.)).flex_none().gap(px(8.)).child(side).child(orbit)).child(controls)
    }

    fn mode_button(&self, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let modes = [(Mode::Single, "single"), (Mode::Turnaround, "turnaround"), (Mode::Cameras, "cameras")];
        let name = |key: &str| t(&format!("canvas.camera.modes.{key}"));
        let current = modes.iter().find(|(mode, _)| *mode == self.mode).map_or("single", |(_, key)| key);
        let at = self.anchors[0].clone();
        bar::select("camera-mode", None, name(current), true, &self.anchors[0], p).on_click(cx.listener(move |this, _, _, cx| {
            let entries = modes
                .iter()
                .map(|&(mode, key)| bar::choice(name(key), this.mode == mode, cx, move |this: &mut Self, _, _| this.mode = mode))
                .collect();
            this.open_menu(&at, entries, 160., cx);
        }))
    }
}

/// 没有颜色时的斜线
fn slash(p: Palette) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let mut path = PathBuilder::stroke(px(2.));
            path.move_to(bounds.origin + point(px(3.), bounds.size.height - px(3.)));
            path.line_to(bounds.origin + point(bounds.size.width - px(3.), px(3.)));
            if let Ok(path) = path.build() {
                window.paint_path(path, p.accent);
            }
        },
    )
    .absolute()
    .inset_0()
}

/// 灯光颜色的色样，第一格为无色
fn tints(target: WeakEntity<Camera>, close: menu::Action, cx: &mut App) -> AnyElement {
    let p = cx.theme();
    let current = target.upgrade().and_then(|this| this.read(cx).tint);
    let options = std::iter::once(None).chain((0..TINTS.len()).map(Some));
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.))
        .p(px(4.))
        .children(options.enumerate().map(|(i, tint)| {
            let target = target.clone();
            let close = close.clone();
            let name = tint.map_or("none", |i| TINTS[i].0);
            div()
                .id(("light-tint", i))
                .size(px(40.))
                .rounded(px(10.))
                .border_2()
                .border_color(if current == tint { p.accent } else { p.surface })
                .p(px(2.))
                .cursor_pointer()
                .hover(|d| d.border_color(if current == tint { p.accent } else { p.border_strong }))
                .tooltip(tooltip::text(t(&format!("desktop.canvas.light.color.{name}"))))
                .child(
                    div()
                        .relative()
                        .size_full()
                        .rounded(px(7.))
                        .border_1()
                        .border_color(p.border)
                        .bg(tint.map_or(p.surface, |i| rgb(TINTS[i].1)))
                        .when(tint.is_none(), |d| d.child(slash(p))),
                )
                .on_click(move |_, window, cx| {
                    let _ = target.update(cx, |this, cx| {
                        this.tint = tint;
                        cx.notify();
                    });
                    close(window, cx);
                })
        }))
        .into_any_element()
}

impl Render for Camera {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let light = self.mode == Mode::Light;
        let width = if light { 528. } else { 648. };
        let title = t(if light { "desktop.canvas.light.title" } else { "desktop.canvas.angle.title" });
        let head = div()
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(56.))
            .gap(px(8.))
            .child(div().flex_none().t_heading().child(title))
            .when(!light, |d| d.child(self.mode_button(p, cx)))
            .child(div().flex_1())
            .child(bar::close("close-photo", t("common.close"), p).on_click(cx.listener(|_, _, _, cx| cx.emit(Leave))));
        let main = match self.mode {
            Mode::Single => self.single(p, window, cx),
            Mode::Light => self.light(p, window, cx),
            _ => self.set(p, cx),
        };
        let count = self.count();
        let problem = if self.models.is_empty() {
            Some(t("composer.noModels"))
        } else if count == 0 {
            Some(t("desktop.canvas.angle.pick"))
        } else {
            None
        };
        let price = self.price().map(|price| price * count as i64);
        let send = bar::spend("camera-add", 36., price, t("composer.generate"), problem.is_some(), p).on_click(cx.listener(
            move |this, _, _, cx| match &problem {
                Some(problem) => toast::show(cx, problem.clone(), false),
                None => cx.emit(Reshoot { draft: this.draft.clone(), prompts: this.prompts(cx) }),
            },
        ));
        let foot = div()
            .absolute()
            .left(px(4.))
            .right(px(15.))
            .bottom(px(15.))
            .h(px(36.))
            .h_flex()
            .items_center()
            .gap(px(4.))
            .child(
                bar::press("camera-reset", "refresh", t("desktop.canvas.angle.reset"), true, p)
                    .h(px(36.))
                    .pl(px(11.))
                    .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
            )
            .child(self.buttons(light, p, cx))
            .child(div().flex_1())
            .child(send);
        let dropdown = self.menu.as_ref().map(|(bounds, view)| {
            let target = cx.weak_entity();
            menu::show(window, cx, view, *bounds, Place::new(Side::Below, Align::Start, 8.).menu(), move |_, cx| {
                let _ = target.update(cx, |this, cx| {
                    this.menu = None;
                    cx.notify();
                });
            })
        });
        bar::panel("camera-panel", width, 24., p)
            .h(px(self.height()))
            .px(px(15.))
            .child(head)
            .child(main)
            .child(foot)
            .when(self.drag.is_some(), |d| d.child(self.gesture_layer(cx)))
            .children(dropdown)
            .children(self.tuning(window, cx))
    }
}

impl Canvas {
    pub(super) fn reshoot(&mut self, id: &str, event: &Reshoot, cx: &mut Context<Self>) {
        if self.busy || !self.can_import(cx) || self.board.is_empty() || !self.reshoot_pending.is_empty() || event.prompts.is_empty() {
            return;
        }
        let Some(source) = self.node(id) else { return };
        let Some(guard) = media::Original::picture(source).and_then(|original| media::Derivative::capture(self, original)) else {
            return toast::error(cx, t("canvas.run.reason.changed"));
        };
        let models = &self.store.read(cx).acct.models;
        if !models.iter().any(|m| m.id == event.draft["model"] && editable(m)) {
            return toast::error(cx, t("canvas.run.reason.changed"));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as i64;
        let order = self.nodes.iter().filter_map(|n| n["order"].as_i64()).fold(now, |next, v| next.max(v.saturating_add(1)));
        let inputs = json!([{"node":id,"role":"ref","index":layout::output_index(source)}]);
        let frame = source["frame"].as_str().filter(|id| !id.is_empty() && !self.locked(source));
        let mut placed = self.boxes.values().copied().collect::<Vec<_>>();
        let origin = self.boxes[id];
        let mut nodes = Vec::with_capacity(event.prompts.len());
        for (i, prompt) in event.prompts.iter().enumerate() {
            let mut node = json!({"key":new_key(),"kind":"draft","draft":event.draft,"inputs":inputs,
                "chosen":0,"x":null,"y":null,"order":order.saturating_add(i as i64),"createdAt":now+i as i64});
            node["draft"]["prompt"] = json!([prompt]);
            self.normalize_draft(&mut node, cx);
            if let Some(frame) = frame {
                node["frame"] = json!(frame);
            }
            if !self.auto && layout::positioned(source) {
                let start = Rect { x: origin.x + origin.w + 160., y: origin.y, ..Rect::from_node(&node) };
                let at = layout::free_spot(start, placed.iter().copied());
                node["x"] = json!(at.x);
                node["y"] = json!(at.y);
                placed.push(at);
            }
            nodes.push(node);
        }
        self.flush_inspector(cx);
        self.reshoot_pending = nodes.iter().map(|node| key(node).to_owned()).collect();
        self.send_derived(nodes, vec![], guard, false, cx);
    }
}
