//! 节点下方的浮动生成器：影视指导、参考、提示词、模型与参数。宽度固定，不随画布缩放

mod guide;
mod library;
mod menus;

use super::controls::label;
use super::panel::token_chip;
use super::*;
use crate::canvas::key;
use crate::canvas::layout::{media, preview};
use crate::canvas::surface::Glide;
use crate::ui::motion::{cubic_out, element_tween};
use crate::ui::wash::Wash as _;
use crate::ui::{segmented::segmented, tooltip};
use gpui_kit::component::input::RopeExt as _;
use guide::Topic;

const WIDTH: f32 = 660.;
/// 与节点卡片、与画布下边缘的距离
const SPACE: f32 = 24.;
const PILLS: f32 = 52.;
const CARD: f32 = 184.;
const ACTIONS: f32 = 40.;
const FOOTER: f32 = 52.;
const REFS: f32 = 60.;
/// 展开后提示词增加的高度
const TALLER: f32 = 240.;
/// 语气、歌词与音效示例占用的高度
const EXTRA: f32 = 56.;
const SOUNDS: [&str; 6] = ["footsteps", "door", "rain", "wind", "keyboard", "glass"];

#[derive(Default)]
pub(in crate::canvas) struct Maker {
    /// 已有结果的节点选了重新生成
    open: Option<String>,
    pub(super) expanded: bool,
    popup: Option<menus::Popup>,
    frequent: bool,
    query: Option<Entity<InputState>>,
    library: Option<(Entity<library::Library>, [Subscription; 2])>,
    model: BoundsCell,
    params: BoundsCell,
    settings: BoundsCell,
    more: BoundsCell,
    duration: BoundsCell,
    /// 已经为生成器让出位置的节点
    /// 已为其让位的节点，以及当时生成器的高度
    revealed: Option<(String, f32)>,
    /// 已发起生成的节点与当时的版本，完成后定位到结果
    launched: HashMap<String, String>,
}

fn chip(id: &'static str, glyph: &'static str, text: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h_flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .pl(px(8.))
        .pr(px(12.))
        .gap(px(4.))
        .rounded(px(8.))
        .bg(p.background)
        .t_caption()
        .cursor_pointer()
        .wash_press(p.surface_hover, p.surface_pressed)
        .child(icon(glyph, 16, p.primary))
        .child(text)
}

fn square(id: &'static str, glyph: &'static str, side: f32, size: u32, tip: String, on: bool, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .flex_none()
        .size(px(side))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .when(on, |d| d.bg(p.surface_pressed))
        .wash_press(p.surface_hover, p.surface_pressed)
        .child(icon(glyph, size, p.secondary))
        .tooltip(tooltip::text(tip))
}

impl Canvas {
    pub(super) fn makes(&self, node: &Value) -> bool {
        match string(&node["kind"]) {
            "draft" => true,
            "script" => {
                let id = string(&node["key"]);
                !self.working(id) && (!node["script"].is_object() || self.inspector.maker.open.as_deref() == Some(id))
            }
            "generation" => {
                !tool(node)
                    && (self.inspector.maker.open.as_deref() == Some(string(&node["key"]))
                        || self.inspector.active.as_ref().is_some_and(|edit| edit.matches(node) && edit.modified())
                        || cancel::generation_error(node).is_some())
            }
            _ => false,
        }
    }

    /// 已有结果的节点可以打开生成器再生成一次
    pub(in crate::canvas) fn can_regenerate(&self, node: &Value) -> bool {
        node["kind"] == "generation"
            && !tool(node)
            && !running(node)
            && !self.in_run(string(&node["key"]))
            && crate::canvas::output(node)["status"] == "succeeded"
    }

    /// 单选节点下方是否显示生成器
    pub(in crate::canvas) fn maker_shown(&self) -> bool {
        self.owner()
            && !self.read_only
            && self.panel.is_none_or(|panel| {
                matches!(
                    panel,
                    super::super::Panel::Selection | super::super::Panel::Menu | super::super::Panel::Inputs | super::super::Panel::Feed
                )
            })
            && self.inspector.inline.is_none()
            && self.single_card().is_some_and(|(node, _)| {
                self.makes(node) && !running(node) && !self.in_run(string(&node["key"])) && !self.renaming_node(node)
            })
    }

    pub(in crate::canvas) fn toggle_maker(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let maker = &mut self.inspector.maker;
        if maker.open.as_deref() == Some(id) {
            maker.open = None;
        } else {
            maker.open = Some(id.to_owned());
            self.focus_maker(window, cx);
        }
        cx.notify();
    }

    pub(in crate::canvas) fn focus_maker(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edit) = &self.inspector.active {
            edit.editor.update(cx, |state, cx| state.focus(window, cx));
        }
    }

    pub(super) fn launched(&mut self, id: &str, cx: &mut Context<Self>) {
        let version = self.node(id).map(|node| key(&node["generation"]).to_owned()).unwrap_or_default();
        let maker = &mut self.inspector.maker;
        maker.launched.insert(id.to_owned(), version);
        maker.open = None;
        cx.notify();
    }

    /// 已发起的生成完成后，按设置移到结果所在位置
    pub(in crate::canvas) fn follow_results(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let done = self.inspector.maker.launched.iter().find(|(id, version)| {
            self.node(id).is_none_or(|node| {
                node["kind"] == "generation" && key(&node["generation"]) != version.as_str() && !running(node) && !self.in_run(id)
            })
        });
        let Some(id) = done.map(|(id, _)| id.clone()) else { return };
        self.inspector.maker.launched.remove(&id);
        if self.tools.locate && self.drag.is_none() && self.panel.is_none() && self.viewer.is_none() {
            self.reveal(id, window, cx);
        }
    }

    /// 在光标处输入触发字符，打开预设或引用列表
    fn type_trigger(&mut self, symbol: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.inspector.active else { return };
        edit.editor.update(cx, |state, cx| {
            state.focus(window, cx);
            let value = state.value();
            let before = value.get(..state.cursor()).unwrap_or_default();
            let space = before.chars().next_back().is_some_and(|c| !c.is_whitespace());
            state.insert(format!("{}{symbol}", if space { " " } else { "" }), window, cx);
        });
    }

    fn guide_pills(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Div {
        let prompt = &edit.value["draft"]["prompt"];
        let images = &self.store.read(cx).images;
        let styles = self.store.read(cx).start.styles.as_deref().unwrap_or_default();
        div().h_flex().gap(px(8.)).children(Topic::all(edit.value["draft"]["kind"] == "video").iter().map(|&topic| {
            let chosen = topic.chosen(prompt).into_iter().next();
            let at = BoundsCell::default();
            let bounds = at.clone();
            let picture = chosen.as_deref().and_then(|name| match topic {
                Topic::Style => styles
                    .iter()
                    .find(|style| style.name == name && !style.cover.is_empty())
                    .map(|style| crate::pages::widgets::cover(images, Some(&style.cover))),
                _ => topic.picture(name).map(|path| img(path).size_full().rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()),
            });
            let art = match picture {
                Some(picture) => div()
                    .size_full()
                    .p(px(2.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(p.secondary)
                    .child(div().size_full().rounded(px(4.)).overflow_hidden().child(picture))
                    .into_any_element(),
                None => img(format!("illustrations/{}-{}.webp", topic.id(), if p.dark { "dark" } else { "light" }))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
            };
            let on = chosen.is_some();
            pill(SharedString::from(format!("maker-{}", topic.id())), art, chosen.unwrap_or_else(|| topic.label()), p)
                .child(at.track())
                .when(on, |d| {
                    d.child(
                        div()
                            .id(SharedString::from(format!("maker-clear-{}", topic.id())))
                            .flex_none()
                            .cursor_pointer()
                            .hover(|d| d.opacity(0.7))
                            .child(icon("clear-solid", 16, p.tertiary))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.clear_guide(topic, window, cx);
                            })),
                    )
                })
                .on_click(cx.listener(move |this, _, window, cx| this.open_guide(topic, bounds.get(), window, cx)))
        }))
    }

    fn audio_pills(&self, draft: &Value, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let model = self.audio_model(draft)?;
        let spec = &draft["audio"];
        let art = |name: &str| {
            img(format!("illustrations/{name}-{}.webp", if p.dark { "dark" } else { "light" }))
                .size_full()
                .object_fit(ObjectFit::Contain)
                .into_any_element()
        };
        let text = |label: String, value: String| t_with("desktop.canvas.maker.chosen", &[("label", label), ("value", value)]);
        let mut pills = vec![];
        let voices = array(&model["voices"]);
        if !voices.is_empty() {
            let name = voices.iter().find(|voice| voice["id"] == spec["voice"]).map_or("—", |voice| string(&voice["name"])).to_owned();
            let at = BoundsCell::default();
            let bounds = at.clone();
            pills.push(
                pill("maker-voice".into(), art("voice"), text(t("canvas.audio.voice"), name), p)
                    .child(at.track())
                    .on_click(cx.listener(move |this, _, window, cx| this.open_voices(bounds.get(), window, cx))),
            );
        }
        let mut choice = |id: &'static str, name: &'static str, title: String, value: Value, options: Vec<(String, Value)>| {
            let current = options.iter().find(|(_, other)| *other == value).map_or("—".to_owned(), |(label, _)| label.clone());
            let at = BoundsCell::default();
            let bounds = at.clone();
            pills.push(
                pill(SharedString::from(format!("maker-{id}")), art(name), text(title, current), p)
                    .child(at.track())
                    .on_click(cx.listener(move |this, _, window, cx| this.parameter_menu(id, &value, &options, bounds.get(), window, cx))),
            );
        };
        let speed = spec["speed"].as_f64().unwrap_or(1.);
        let speeds = fixed::speeds(model, speed);
        if !speeds.is_empty() {
            choice("audio.speed", "expression", t("canvas.audio.speed"), json!(speed), speeds);
        }
        if model["instrumental"] == true {
            let options = vec![(t("canvas.audio.lyrics"), json!(false)), (t("canvas.audio.instrumental"), json!(true))];
            choice("audio.instrumental", "input", t("desktop.canvas.maker.input"), json!(spec["instrumental"] == true), options);
        }
        if model["loop"] == true {
            choice("audio.loop", "genre", t("canvas.audio.loop"), json!(spec["loop"] == true), controls::toggle());
        }
        (!pills.is_empty()).then(|| div().h_flex().gap(px(8.)).children(pills))
    }

    fn maker_refs(&self, edit: &Edit, p: Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let inputs = array(&edit.value["inputs"]);
        if inputs.is_empty() {
            return None;
        }
        let store = self.store.read(cx);
        let tiles = inputs.iter().enumerate().filter_map(|(index, input)| {
            let source = self.node(string(&input["node"]))?;
            let (resolved, result) = self.input_source(input).unwrap_or((source, &Value::Null));
            let cover =
                result["image"].as_str().filter(|path| !path.is_empty()).or_else(|| preview(resolved)).and_then(|path| store.image(path));
            let glyph = match media(resolved) {
                "text" | "script" => "text-node",
                "audio" => "music",
                "video" => "clapper",
                _ => "picture",
            };
            let name = controls::source_name(source, Some(result), index);
            let role = match string(&input["role"]) {
                "start" => Some("composer.frames.start"),
                "end" => Some("composer.frames.end"),
                _ => None,
            };
            let name = role.map_or(name.clone(), |role| t_with("desktop.canvas.maker.chosen", &[("label", t(role)), ("value", name)]));
            let group = SharedString::from(format!("maker-ref-{index}"));
            Some(
                div()
                    .id(group.clone())
                    .group(group.clone())
                    .relative()
                    .flex_none()
                    .size(px(48.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(p.background)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .map(|d| match cover {
                        Some(image) => d.child(img(image).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover)),
                        None => d.child(icon(glyph, 20, p.tertiary)),
                    })
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .rounded(px(8.))
                            .bg(p.shade())
                            .flex()
                            .items_center()
                            .justify_center()
                            .opacity(0.)
                            .group_hover(group, |d| d.opacity(1.))
                            .child(icon("delete", 20, p.on_image)),
                    )
                    .tooltip(tooltip::text(t_with("desktop.canvas.maker.removeInput", &[("name", name)])))
                    .on_click(cx.listener(move |this, _, window, cx| this.drop_input(index, window, cx))),
            )
        });
        Some(
            div()
                .id("maker-refs")
                .h_flex()
                .gap(px(8.))
                .h(px(48.))
                .overflow_x_scroll()
                .children(tiles.collect::<Vec<_>>())
                .into_any_element(),
        )
    }

    /// 可以标记的图片：节点自身的画面，没有画面时为第一张参考图
    fn marked_source(&self, node: &Value, edit: &Edit) -> Option<String> {
        let still = |node: &Value| media(node) == "image" && preview(node).is_some();
        if still(node) {
            return Some(key(node).to_owned());
        }
        array(&edit.value["inputs"])
            .iter()
            .map(|input| string(&input["node"]))
            .find(|id| self.node(id).is_some_and(still))
            .map(str::to_owned)
    }

    fn maker_actions(&self, node: &Value, edit: &Edit, visual: bool, p: Palette, cx: &Context<Self>) -> Div {
        let draft = &edit.value["draft"];
        let inputs = self.accepts_inputs(node) && edit.save_error.is_none();
        let presets = visual && inputs;
        let effects = Topic::Effect.chosen(&draft["prompt"]).len();
        let expanded = self.inspector.maker.expanded;
        div()
            .h_flex()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .when(inputs, |d| {
                d.child(
                    chip("maker-upload", "upload-line", t("common.upload"), p)
                        .on_click(cx.listener(|this, _, _, cx| this.upload_input(cx))),
                )
                .child(
                    chip("maker-canvas", "link-line", t("desktop.canvas.maker.fromCanvas"), p)
                        .on_click(cx.listener(|this, _, window, cx| this.open_inputs(false, window, cx))),
                )
            })
            .when(edit.kind == "script" && edit.save_error.is_none(), |d| {
                d.child(
                    chip("maker-upload", "upload-line", t("common.upload"), p)
                        .on_click(cx.listener(|this, _, window, cx| this.import_story(window, cx))),
                )
            })
            .when(presets, |d| {
                d.child(
                    chip("maker-presets", "prompt", t("desktop.canvas.maker.presets"), p)
                        .on_click(cx.listener(|this, _, window, cx| this.type_trigger("/", window, cx))),
                )
            })
            .when(presets && !draft["videoEdit"].is_object(), |d| {
                let library = |topic: Topic| {
                    cx.listener(move |this: &mut Self, _: &ClickEvent, window, cx| this.open_guide(topic, Bounds::default(), window, cx))
                };
                let label = Topic::Effect.label();
                d.child(chip("maker-characters", "mask-sm", t("desktop.canvas.maker.characters"), p).on_click(library(Topic::Role))).child(
                    chip("maker-effects", "wand", if effects > 0 { format!("{label} {effects}") } else { label }, p)
                        .on_click(library(Topic::Effect)),
                )
            })
            .when(presets && draft["kind"] == "image" && self.marked_source(node, edit).is_some(), |d| {
                d.child(chip("maker-marks", "mark", t("desktop.canvas.maker.marks"), p).on_click(cx.listener(|this, _, window, cx| {
                    let Some((node, edit)) = this.single_card().map(|(node, _)| node).zip(this.inspector.active.as_ref()) else { return };
                    let Some(id) = this.marked_source(node, edit) else { return };
                    if this.selected != [id.as_str()] {
                        this.select(vec![id], cx);
                    }
                    this.open_marks(window, cx);
                })))
            })
            .when(draft["kind"] == "video" || (!draft.is_null() && self.frame_ratio(&edit.value, cx).is_some()), |d| {
                d.child(
                    square("maker-more", "more", 24., 16, t("common.more"), false, p)
                        .child(self.inspector.maker.more.track())
                        .on_click(cx.listener(|this, _, window, cx| this.open_maker_more(window, cx))),
                )
            })
            .child(div().flex_1())
            .when(visual, |d| {
                d.child(square("maker-guide", "guide", 24., 16, t("desktop.guide.title"), self.tools.guide, p).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.tools.guide = !this.tools.guide;
                        this.tools.save();
                        cx.notify();
                    },
                )))
            })
            .child(
                square(
                    "maker-expand",
                    if expanded { "shrink" } else { "expand-sm" },
                    24.,
                    16,
                    t(if expanded { "composer.shrink" } else { "composer.enlarge" }),
                    false,
                    p,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector.maker.expanded = !this.inspector.maker.expanded;
                    cx.notify();
                })),
            )
    }

    fn maker_footer(&self, node: &Value, edit: &Edit, visual: bool, p: Palette, cx: &Context<Self>) -> Div {
        let script = edit.kind == "script";
        let (problem, price) = if script {
            (self.story_blocked(node, edit, cx).then(|| t("canvas.script.placeholder")), None)
        } else {
            let value = self.sending_fields(edit, cx);
            (self.blocked(&value, cx), self.estimated_credits(&value, cx))
        };
        let blocked = edit.save_error.is_some() || self.busy || problem.is_some() || self.enhancing(edit.editor.entity_id());
        let action = if script {
            t("canvas.script.breakdown")
        } else if edit.modified() {
            t("canvas.composer.newVersion")
        } else if edit.kind == "generation" {
            t("create.rerun")
        } else {
            t("composer.generate")
        };
        let tip = problem.clone().unwrap_or_else(|| action.clone());
        let generate = div()
            .id("canvas-generate")
            .h_flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .min_w(px(63.))
            .px(px(12.))
            .gap(px(6.))
            .rounded(px(8.))
            .bg(if blocked { p.disabled } else { p.accent })
            .text_color(if blocked { p.surface } else { p.on_image })
            .t_body()
            .cursor_pointer()
            .when(!blocked, |d| d.hover(|d| d.opacity(0.9)))
            .child(icon("credit-solid", 18, if blocked { p.surface } else { p.on_image }))
            .child(price.map(crate::ui::number::integer).unwrap_or(action))
            .tooltip(tooltip::text(tip))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                if event.click_count() > 1 {
                    return;
                }
                match &problem {
                    Some(problem) => toast::show(cx, problem.clone(), false),
                    None => this.generate_selected(cx),
                }
            }));
        div()
            .h_flex()
            .items_center()
            .gap(px(8.))
            .h(px(36.))
            .when(!script, |d| d.child(self.model_button(edit, p, cx)).children(self.params_button(edit, p, cx)))
            .child(div().flex_1())
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .gap(px(4.))
                    .when(visual, |d| d.children(self.enhance_buttons(p, cx)))
                    .when(!script, |d| {
                        d.child(
                            square("maker-settings", "sliders-line", 36., 20, t("desktop.canvas.maker.advanced"), false, p)
                                .child(self.inspector.maker.settings.track())
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.inspector.maker.popup = Some(menus::Popup::Advanced);
                                    cx.notify();
                                })),
                        )
                    })
                    .when(edit.modified(), |d| {
                        d.child(square("maker-discard", "undo", 36., 20, t("canvas.composer.discard"), false, p).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.flush_inspector(cx);
                                this.discard_extra();
                                this.inspector.active = None;
                                cx.notify();
                            },
                        )))
                    })
                    .child(div().ml(px(4.)).child(generate)),
            )
    }

    pub(in crate::canvas) fn enhance_buttons(&self, p: Palette, cx: &Context<Self>) -> Option<Div> {
        let (undo, waiting, disabled) = self.enhancement_state(cx)?;
        let tip = t(if waiting { "composer.enhance.running" } else { "composer.enhance.button" });
        Some(
            div()
                .h_flex()
                .gap(px(4.))
                .when(undo, |d| {
                    d.child(
                        square("maker-unoptimize", "undo", 36., 20, t("composer.undoEnhancement"), false, p)
                            .on_click(cx.listener(|this, _, window, cx| this.optimize_prompt(true, window, cx))),
                    )
                })
                .child(
                    square("maker-optimize", "wand", 36., 20, tip, waiting, p)
                        .when(disabled, |d| d.opacity(0.42))
                        .when(!disabled, |d| d.on_click(cx.listener(|this, _, window, cx| this.optimize_prompt(false, window, cx)))),
                ),
        )
    }

    pub(in crate::canvas) fn maker_view(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.maker_shown() {
            self.inspector.maker.popup = None;
            self.inspector.maker.revealed = None;
            return None;
        }
        let (node, card) = self.single_card().map(|(node, card)| (node.clone(), card))?;
        self.inspector.active.as_ref().filter(|edit| edit.matches(&node))?;
        let p = cx.theme();
        let area = self.overlay_area();
        let id = string(&node["key"]).to_owned();
        let edit = self.inspector.active.as_ref()?;
        let draft = &edit.value["draft"];
        let (script, audio) = (edit.kind == "script", draft["kind"] == "audio");
        let visual = presets::available(draft);
        let width = WIDTH.min(area.w);
        let guide = visual && self.tools.guide && self.accepts_inputs(&node);
        let modes: Vec<(String, SharedString)> = if audio && edit.kind == "draft" {
            Self::AUDIO_OPERATIONS
                .into_iter()
                .filter(|op| draft["audio"]["operation"] == *op || self.operation_available(op, false))
                .map(|op| (op.to_owned(), t(&format!("canvasInspector.audioTools.{op}")).into()))
                .collect()
        } else {
            vec![]
        };
        let audio_pills = if audio { self.audio_pills(draft, p, cx) } else { None };
        let refs = self.maker_refs(edit, p, cx);
        let extra = audio && self.wants_style(draft);
        let sounds = draft["audio"]["operation"] == "effect";
        let speaks = !(audio && draft["audio"]["operation"] == "separate") && self.video_prompt_enabled(draft);
        let conflict = edit.save_error.is_some();
        let bypass = node["bypass"] == true;

        let key = |part: &str| SharedString::from(format!("maker-{part}"));
        let tall = self.inspector.maker.expanded;
        let grow = element_tween(window, cx, key("grow"), if tall { 1. } else { 0. }, 360, cubic_out);
        let raised = element_tween(window, cx, key("guide-height"), if guide { 1. } else { 0. }, 320, cubic_out);
        let shelf = element_tween(window, cx, key("refs-height"), if refs.is_some() { 1. } else { 0. }, 320, cubic_out);
        let mut top = PILLS * raised;
        if !modes.is_empty() {
            top += PILLS;
        }
        if audio_pills.is_some() {
            top += if modes.is_empty() { PILLS } else { 44. };
        }
        let room = (area.h - 16.).max(200.);
        let notice = if conflict || bypass { 112. } else { 0. };
        let rest = CARD + notice + if extra { EXTRA } else { 0. } + if sounds { 36. } else { 0. };
        let height = (top + rest + REFS * shelf + TALLER * grow).min(room);
        // 过渡结束后的高度，画布按它让位
        let settled = (top
            + PILLS * (if guide { 1. } else { 0. } - raised)
            + rest
            + if refs.is_some() { REFS } else { 0. }
            + if tall { TALLER } else { 0. })
        .min(room);
        let prompt_height = (height
            - top
            - 32.
            - ACTIONS
            - FOOTER
            - REFS * shelf
            - notice
            - if extra { EXTRA } else { 0. }
            - if sounds { 36. } else { 0. })
        .max(40.);

        let edit = self.inspector.active.as_ref()?;
        let draft = &edit.value["draft"];
        let hint = if script {
            t(if edit.video_notes { "canvas.script.notesPlaceholder" } else { "desktop.canvas.maker.scriptHint" })
        } else if sounds {
            t("desktop.canvas.maker.soundHint")
        } else if audio {
            t(&format!("canvas.audio.placeholder.{}", string(&draft["audio"]["operation"])))
        } else if draft["kind"] == "video" {
            t("desktop.canvas.maker.videoHint")
        } else {
            t("desktop.canvas.maker.imageHint")
        };
        let aside = t(if audio_key(&edit.value) == "lyrics" { "canvas.audio.lyricsPlaceholder" } else { "canvas.audio.stylePlaceholder" });
        let blank = edit.editor.read(cx).value().is_empty();
        let mut input =
            Textarea::new(&edit.editor).appearance(false).bordered(false).p(px(0.)).h(px(prompt_height + 16.)).token(token_chip);
        if visual {
            input = input.on_token_click(cx.listener(|this, event, window, cx| this.click_token(event, window, cx)));
        }
        if self.accepts_inputs(&node) && !conflict {
            let canvas = cx.entity().downgrade();
            let key = id.clone();
            input = input.on_paste(move |item, _, cx| canvas.update(cx, |this, cx| this.paste_input(&key, item, cx)).unwrap_or(false));
        }
        let prompt = div()
            .relative()
            .h(px(prompt_height))
            .when(blank, |d| d.child(div().absolute().top_0().left_0().right_0().t_body().text_color(p.disabled).child(hint)))
            // 输入框自带左右 10、上下 8 的内边距，外移后文字与占位对齐
            .child(div().absolute().top(px(-8.)).left(px(-10.)).right(px(-10.)).child(input));
        let notice = if conflict {
            Some(self.conflict(edit, cx).into_any_element())
        } else if bypass {
            Some(self.bypass_notice(edit, p, cx).into_any_element())
        } else {
            None
        };
        let inner = div()
            .absolute()
            .left(px(-1.))
            .right(px(-1.))
            .bottom(px(-1.))
            .top(px(top - 1.))
            .v_flex()
            .p(px(15.))
            .rounded(px(24.))
            .bg(p.surface)
            .border_1()
            .border_color(p.border)
            .child(self.maker_actions(&node, edit, visual, p, cx))
            .child(
                div()
                    .flex_none()
                    .h(px(REFS * shelf))
                    .overflow_hidden()
                    .opacity(shelf)
                    .children(refs.map(|refs| div().pt(px(12.)).child(refs))),
            )
            .child(div().flex_none().h(px(16.)))
            .children(notice.map(|notice| div().id("maker-notice").h(px(112.)).pb(px(12.)).overflow_y_scroll().child(notice)))
            .children(
                hints::typed_reference(&edit.value)
                    .filter(|_| visual)
                    .map(|text| div().flex_none().pb(px(4.)).t_caption().text_color(p.warning).child(text)),
            )
            .child(if speaks {
                prompt.into_any_element()
            } else {
                div().h(px(prompt_height)).child(label(t("canvas.audio.sources"), p)).into_any_element()
            })
            .when(extra, |d| {
                d.child(
                    div()
                        .flex_none()
                        .h(px(EXTRA))
                        .pt(px(7.))
                        .border_t_1()
                        .border_color(p.border)
                        .relative()
                        .when(edit.audio_input.read(cx).value().is_empty(), |d| {
                            d.child(div().absolute().top(px(7.)).left_0().right_0().t_body().text_color(p.disabled).truncate().child(aside))
                        })
                        // 与提示词相同，抵消输入框自带的内边距
                        .child(
                            div().relative().h(px(EXTRA - 8.)).child(
                                div()
                                    .absolute()
                                    .top(px(-8.))
                                    .left(px(-10.))
                                    .right(px(-10.))
                                    .child(Textarea::new(&edit.audio_input).appearance(false).bordered(false).p(px(0.)).h(px(EXTRA))),
                            ),
                        ),
                )
            })
            .when(sounds, |d| {
                d.child(div().flex_none().h(px(36.)).h_flex().items_start().gap(px(4.)).children(SOUNDS.map(|sound| {
                    let text = t(&format!("desktop.canvas.maker.sounds.{sound}"));
                    div()
                        .id(SharedString::from(format!("maker-sound-{sound}")))
                        .h(px(24.))
                        .px(px(12.))
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(p.background)
                        .t_caption()
                        .cursor_pointer()
                        .wash(p.surface_hover)
                        .child(text.clone())
                        .on_click(cx.listener(move |this, _, window, cx| this.add_words(&text, window, cx)))
                })))
            })
            .child(div().flex_none().h(px(FOOTER)).pt(px(FOOTER - 36.)).child(self.maker_footer(&node, edit, visual, p, cx)));
        let operation = string(&draft["audio"]["operation"]).to_owned();
        let pick = cx.weak_entity();
        let head = div()
            .absolute()
            .top(px(7.))
            .left(px(7.))
            .right(px(7.))
            .v_flex()
            .gap(px(8.))
            .when(!modes.is_empty(), |d| {
                d.child(segmented("maker-audio-mode", modes, &operation, cx, move |op: String, window, cx| {
                    let _ = pick.update(cx, |this, cx| this.choose_parameter("operation", json!(op), window, cx));
                }))
            })
            .children(audio_pills)
            .when(visual && raised > 0., |d| {
                d.child(div().opacity(raised).top(px(6. * (1. - raised))).relative().child(self.guide_pills(edit, p, cx)))
            });
        let picker = self.prompt_picker(p, window, cx).map(|picker| {
            div()
                .absolute()
                .left(px(16.))
                .bottom(px(height - top - 48.))
                .w(px(360.))
                .child(picker.bg(p.surface).rounded(px(16.)).border_1().border_color(p.border).shadow(p.popover()).p(px(8.)).occlude())
        });

        let x = (card.x + (card.w - width) / 2.).min(area.x + area.w - width).max(area.x).round();
        let bottom = area.y + area.h;
        let wanted = card.y + card.h + SPACE;
        let y = wanted.min(bottom - height).max(area.y).round();
        self.make_room(&id, settled, wanted + settled - bottom, card.y - area.y, cx);

        let still = cx.reduce_motion();
        let node_key = id.clone();
        let shell = div()
            .id("canvas-maker")
            .relative()
            .size_full()
            .rounded(px(24.))
            .bg(p.background)
            .border_1()
            .border_color(p.border)
            .shadow(p.maker())
            .text_color(p.primary)
            .child(head)
            .child(inner)
            .children(picker);
        let shell = self.composer_keys(shell, !script, cx).on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
            this.drop_files(paths, window, cx);
        }));
        let view = div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height)).occlude().child(shell);
        Some(if still {
            view.into_any_element()
        } else {
            view.with_animation(
                SharedString::from(format!("maker-in-{node_key}")),
                Animation::new(Duration::from_millis(360)),
                move |view, t| {
                    let t = cubic_out(t);
                    view.opacity(t).top(px(y + 14. * (1. - t)))
                },
            )
            .into_any_element()
        })
    }

    /// 生成器放不下时画布上移，最多移到节点标题贴近上边缘。打开时与内容增高时各移一次
    fn make_room(&mut self, id: &str, height: f32, over: f32, above: f32, cx: &mut Context<Self>) {
        let known = self.inspector.maker.revealed.as_ref().is_some_and(|(seen, past)| seen == id && *past >= height);
        if known || self.focus_glide.is_some() || self.drag.is_some() {
            return;
        }
        self.inspector.maker.revealed = Some((id.to_owned(), height));
        let shift = over.min(above - 88.);
        if shift <= 0. {
            return;
        }
        self.viewport_changed(cx);
        let from = (self.camera, self.scale);
        let to = ((self.camera.0, self.camera.1 - shift), self.scale);
        if cx.reduce_motion() {
            self.camera = to.0;
        } else {
            self.focus_glide = Some(Glide::new(from, to));
        }
        cx.notify();
    }

    /// 读取文本文件，接在已有正文之后
    fn import_story(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.inspector.active.as_ref().map(|edit| edit.key.clone()) else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = cx.background_executor().spawn(async move { read_story(&path) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                let Some(edit) = this.inspector.active.as_ref().filter(|edit| edit.key == id && edit.kind == "script") else { return };
                let text = match read {
                    Ok(text) => text,
                    Err(reason) => return toast::error(cx, reason),
                };
                edit.editor.update(cx, |state, cx| {
                    let end = state.text().offset_to_position(state.text().len());
                    state.focus(window, cx);
                    state.set_cursor_position(end, window, cx);
                    let gap = if state.value().trim().is_empty() { "" } else { "\n\n" };
                    state.insert(format!("{gap}{text}"), window, cx);
                });
            });
        })
        .detach();
    }

    fn add_words(&mut self, words: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.inspector.active else { return };
        edit.editor.update(cx, |state, cx| {
            state.focus(window, cx);
            let value = state.value();
            let before = value.get(..state.cursor()).unwrap_or_default();
            let joint = before.chars().next_back().is_some_and(|c| !c.is_whitespace() && !"，。、,.".contains(c));
            state.insert(format!("{}{words}", if joint { "，" } else { "" }), window, cx);
        });
    }

    fn wants_style(&self, draft: &Value) -> bool {
        let Some(model) = self.audio_model(draft) else { return false };
        model["style"] == true || (model["maxLyrics"].as_i64().is_some_and(|n| n > 0) && draft["audio"]["instrumental"] != true)
    }

    pub(in crate::canvas) fn maker_dialog(&self) -> Option<AnyElement> {
        self.inspector.maker.library.as_ref().map(|(library, _)| library.clone().into_any_element())
    }
}

/// 剧本文件为 1 MB 以内的 UTF-8 文本
fn read_story(path: &std::path::Path) -> Result<String, String> {
    let named = path.extension().and_then(|kind| kind.to_str()).is_some_and(|kind| matches!(kind.to_lowercase().as_str(), "txt" | "md"));
    let size = path.metadata().map_err(|_| t("errors.library.uploadUnreadable"))?.len();
    if !named {
        return Err(t("errors.agent.unsupportedFile"));
    }
    if size > 1 << 20 {
        return Err(t("canvasAgent.composer.textTotal"));
    }
    let text = std::fs::read_to_string(path).map_err(|_| t("errors.agent.textEncoding"))?;
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() { Err(t("errors.agent.fileEmpty")) } else { Ok(text.to_owned()) }
}

fn pill(id: SharedString, art: AnyElement, text: String, p: Palette) -> Stateful<Div> {
    div()
        .id(id)
        .relative()
        .h_flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .h(px(36.))
        .pl(px(8.))
        .pr(px(8.))
        .gap(px(6.))
        .rounded(px(16.))
        .bg(p.surface)
        .t_caption()
        .cursor_pointer()
        .wash_press(p.surface_hover, p.surface_pressed)
        .child(div().flex_none().w(px(30.)).h(px(24.)).child(art))
        .child(div().flex_1().min_w_0().truncate().child(text))
}
