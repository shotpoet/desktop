//! 影视指导：风格、配色、构图、节奏与镜头。选择后在提示词中写入一行说明，顶部胶囊从提示词中读出当前选择

use gpui_kit::component::input::{InputEvent, InputState};

use super::*;
use crate::pages::widgets::cover;
use crate::ui::motion::enter;
use crate::ui::paper::pulse;
use crate::ui::picker::{GAP, INSET, Sheet, Tile, sunken_search};

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::canvas) enum Topic {
    Style,
    Palette,
    Composition,
    Pace,
    Camera,
}

/// 配色的键与五个色样
const PALETTES: [(&str, [u32; 5]); 12] = [
    ("jade", [0x091107, 0x072E15, 0x0C4C2C, 0x328B51, 0x70CA93]),
    ("rain", [0x040F13, 0x092732, 0x094657, 0x056F8C, 0x10B1CC]),
    ("lake", [0x02091A, 0x031C48, 0x0B3068, 0x2B548B, 0x6F9AC9]),
    ("wheat", [0x2A281D, 0x754819, 0xAD7031, 0xE3A55D, 0xE4DBCE]),
    ("desert", [0x301108, 0x6E1B0A, 0xAB3810, 0xEA6D19, 0xFDB24A]),
    ("velvet", [0x140503, 0x300604, 0x6E0907, 0xAD0E10, 0xE32A27]),
    ("dusk", [0x1D1923, 0x392D48, 0x734F75, 0xB06A8F, 0xDE8B9E]),
    ("sand", [0x634B39, 0x9A8475, 0xCAAD95, 0xDBC6B4, 0xE8E4E6]),
    ("silver", [0x131313, 0x40403F, 0x70706F, 0xA19F9F, 0xD1D1D0]),
    ("amber", [0x17110B, 0x4E2D15, 0x8C552D, 0xD08D52, 0xF6CFA2]),
    ("alley", [0x1B2A22, 0x3C4331, 0x6E4E35, 0xA63328, 0xDF9E67]),
    ("neon", [0x091216, 0x0F4951, 0x28949E, 0xA76391, 0xCE71A8]),
];
const COMPOSITIONS: [&str; 12] =
    ["thirds", "symmetry", "diagonal", "horizon", "leading", "center", "triangle", "frame", "golden", "axis", "radial", "cross"];
const PACES: [&str; 6] = ["slow", "steady", "building", "fast", "pause", "slowMotion"];
const CAMERAS: [&str; 8] = ["static", "pushIn", "pullBack", "pan", "tracking", "orbit", "crane", "handheld"];
const COLUMNS: f32 = 3.;
/// 最近使用保留的数量
const RECENT: usize = 12;

impl Topic {
    pub(super) fn all(video: bool) -> &'static [Topic] {
        let all = &[Topic::Style, Topic::Palette, Topic::Composition, Topic::Pace, Topic::Camera];
        if video { all } else { &all[..3] }
    }

    pub(super) fn id(self) -> &'static str {
        match self {
            Topic::Style => "style",
            Topic::Palette => "palette",
            Topic::Composition => "composition",
            Topic::Pace => "pace",
            Topic::Camera => "camera",
        }
    }

    pub(super) fn label(self) -> String {
        t(&format!("desktop.guide.{}.label", self.id()))
    }

    /// 写入提示词的一行的开头，例如「画面配色：」
    fn lead(self) -> String {
        t(&format!("desktop.guide.{}.lead", self.id()))
    }

    fn keys(self) -> Vec<&'static str> {
        match self {
            Topic::Style => vec![],
            Topic::Palette => PALETTES.iter().map(|(key, _)| *key).collect(),
            Topic::Composition => COMPOSITIONS.to_vec(),
            Topic::Pace => PACES.to_vec(),
            Topic::Camera => CAMERAS.to_vec(),
        }
    }

    fn name(self, key: &str) -> String {
        t(&format!("desktop.guide.{}.{key}", self.id()))
    }

    /// 提示词里这一项的范围与名称
    fn find(self, text: &str) -> Option<(std::ops::Range<usize>, String)> {
        let lead = self.lead();
        let start = text.find(&lead)?;
        let rest = &text[start + lead.len()..];
        let end = rest.find(['。', '\n', '；']).unwrap_or(rest.len());
        let name = rest[..end].split(['（', '(']).next().unwrap_or_default().trim().to_owned();
        let stop = start + lead.len() + end + if rest[end..].starts_with('。') { '。'.len_utf8() } else { 0 };
        (!name.is_empty()).then_some((start..stop, name))
    }

    fn line(self, name: &str) -> String {
        let mut line = format!("{}{name}", self.lead());
        if let Some((_, colors)) = PALETTES.iter().find(|(key, _)| self == Topic::Palette && self.name(key) == name) {
            let colors: Vec<_> = colors.iter().map(|color| format!("#{color:06X}")).collect();
            line.push_str(&format!("（{}）", colors.join(" ")));
        }
        line.push('。');
        line
    }

    /// 提示词中当前选择的名称
    pub(super) fn chosen(self, prompt: &Value) -> Option<String> {
        array(prompt).iter().filter_map(Value::as_str).find_map(|text| self.find(text)).map(|(_, name)| name)
    }

    /// 已选项的缩略图在应用资源里的路径
    pub(super) fn picture(self, name: &str) -> Option<String> {
        if !matches!(self, Topic::Palette | Topic::Composition) {
            return None;
        }
        self.keys().into_iter().find(|key| self.name(key) == name).map(|key| format!("guide/{key}.webp"))
    }
}

/// 替换提示词中的一项，`name` 为空时移除
fn written(topic: Topic, prompt: &Value, name: Option<&str>) -> Value {
    let mut parts = array(prompt).to_vec();
    let mut line = name.map(|name| topic.line(name));
    for part in &mut parts {
        let Some(text) = part.as_str() else { continue };
        let Some((range, _)) = topic.find(text) else { continue };
        let mut next = text.to_owned();
        match line.take() {
            Some(line) => next.replace_range(range, &line),
            None => {
                // 连同前面的换行一起移除
                let start = text[..range.start].strip_suffix('\n').map_or(range.start, str::len);
                next.replace_range(start..range.end, "");
            }
        }
        *part = json!(next);
    }
    parts.retain(|part| part != "");
    if let Some(line) = line {
        match parts.last_mut() {
            Some(Value::String(last)) => {
                if !last.is_empty() && !last.ends_with('\n') {
                    last.push('\n');
                }
                last.push_str(&line);
            }
            Some(_) => parts.push(json!(format!("\n{line}"))),
            None => parts.push(json!(line)),
        }
    }
    Value::Array(parts)
}

/// 确认了一项，取消选择时为空
pub(super) struct Picked(Option<String>);

pub(super) struct Library {
    store: Entity<AppStore>,
    topic: Topic,
    picked: Option<String>,
    recent: Vec<String>,
    tab: usize,
    query: Entity<InputState>,
    focus: FocusHandle,
}

impl EventEmitter<Picked> for Library {}
impl EventEmitter<DismissEvent> for Library {}

impl Library {
    fn accept(&mut self, cx: &mut Context<Self>) {
        cx.emit(Picked(self.picked.clone()));
        cx.emit(DismissEvent);
    }
}

impl Render for Library {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let topic = self.topic;
        let styled = topic == Topic::Style;
        let (styles, failed, images) = {
            let store = self.store.read(cx);
            (store.start.styles.clone(), store.start.styles_failed, store.images.clone())
        };
        let keyword = self.query.read(cx).value().trim().to_lowercase();
        let entries: Vec<(String, Option<String>, Option<&'static [u32; 5]>)> = if styled {
            styles
                .iter()
                .flatten()
                .map(|style| (style.name.clone(), (!style.cover.is_empty()).then(|| style.cover.clone()), None))
                .collect()
        } else {
            topic
                .keys()
                .into_iter()
                .map(|key| {
                    let colors = PALETTES.iter().find(|(other, _)| topic == Topic::Palette && *other == key).map(|(_, colors)| colors);
                    (topic.name(key), Some(format!("guide/{key}.webp")), colors)
                })
                .collect()
        };
        let entries: Vec<_> = if self.tab == 1 {
            self.recent.iter().filter_map(|name| entries.iter().find(|(other, ..)| other == name).cloned()).collect()
        } else {
            entries
        };
        let blank = entries.is_empty();
        let shown: Vec<_> = entries.into_iter().filter(|(name, ..)| keyword.is_empty() || name.to_lowercase().contains(&keyword)).collect();
        let width = Sheet::width(window, 960.);
        let cell = ((width - INSET * 2. - GAP * (COLUMNS - 1.)) / COLUMNS * 50.).floor() / 50.;
        let size = (cell, (cell * 0.5625).round());
        let message = |text: String| div().pt(px(120.)).flex().justify_center().t_body().text_color(p.tertiary).child(text);
        let grid = || div().h_flex().flex_wrap().gap(px(GAP));
        let body =
            if styled && styles.is_none() && failed {
                div()
                    .v_flex()
                    .items_center()
                    .gap(px(16.))
                    .child(message(t("agent.styles.loadFailed")))
                    .child(
                        button::outline("guide-retry", t("common.retry"))
                            .wide()
                            .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |store, cx| store.load_styles(true, cx)))),
                    )
                    .into_any_element()
            } else if styled && styles.is_none() {
                grid()
                    .children((0..9usize).map(|index| {
                        pulse(("guide-skeleton", index), div().w(px(size.0)).h(px(size.1)).rounded(px(12.)).bg(p.surface_hover))
                    }))
                    .into_any_element()
            } else if shown.is_empty() {
                message(t(if blank && self.tab == 1 { "desktop.guide.noRecent" } else { "desktop.guide.none" })).into_any_element()
            } else {
                let tab = self.tab;
                let tiles = shown
                    .into_iter()
                    .enumerate()
                    .map(|(index, (name, image, colors))| {
                        let selected = self.picked.as_ref() == Some(&name);
                        let picture = match image {
                            Some(path) if !styled => img(path).size_full().rounded(px(12.)).object_fit(ObjectFit::Cover).into_any_element(),
                            other => cover(&images, other.as_deref()).into_any_element(),
                        };
                        let page = cx.weak_entity();
                        let tile = Tile::new(format!("guide-{}-{name}", topic.id()), size, picture)
                            .caption(name.clone())
                            .swatches(colors.copied())
                            .selected(selected)
                            .show(window, cx, move |clicks, _, cx| {
                                let _ = page.update(cx, |this, cx| {
                                    if clicks > 1 {
                                        this.picked = Some(name.clone());
                                        return this.accept(cx);
                                    }
                                    this.picked = (this.picked.as_ref() != Some(&name)).then(|| name.clone());
                                    cx.notify();
                                });
                            });
                        enter(("guide-tile", tab * 1000 + index), index / 3, tile)
                    })
                    .collect::<Vec<_>>();
                grid().children(tiles).into_any_element()
            };
        let (tab, close, accept) = (cx.weak_entity(), cx.weak_entity(), cx.weak_entity());
        let first = t_with("desktop.guide.recommended", &[("topic", topic.label())]);
        Sheet::new((width, 738.), self.focus.clone(), body, move |_, cx| {
            let _ = close.update(cx, |_, cx| cx.emit(DismissEvent));
        })
        .tabs(vec![first, t("desktop.guide.recent")], self.tab, move |index, _, cx| {
            let _ = tab.update(cx, |this, cx| {
                this.tab = index;
                cx.notify();
            });
        })
        .bar(vec![sunken_search("guide-search", &self.query, None, p).into_any_element()])
        .status(self.picked.clone().unwrap_or_default())
        .ok(t("common.confirm"), true, move |_, cx| {
            let _ = accept.update(cx, |this, cx| this.accept(cx));
        })
        .show(window, cx)
    }
}

impl Canvas {
    fn write_guide(&mut self, topic: Topic, name: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_mut() else { return };
        edit.capture_text(cx);
        let Some(edit) =
            self.inspector.active.as_ref().filter(|edit| edit.save_error.is_none() && presets::available(&edit.value["draft"]))
        else {
            return;
        };
        let mut value = edit.value.clone();
        value["draft"]["prompt"] = written(topic, &value["draft"]["prompt"], name.as_deref());
        self.set_parameters(value, true, false, window, cx);
        if let Some(name) = name {
            let recent = self.tools.recent_guides.entry(topic.id().to_owned()).or_default();
            recent.retain(|other| *other != name);
            recent.insert(0, name);
            recent.truncate(RECENT);
            self.tools.save();
        }
        cx.notify();
    }

    pub(super) fn clear_guide(&mut self, topic: Topic, window: &mut Window, cx: &mut Context<Self>) {
        self.write_guide(topic, None, window, cx);
    }

    pub(super) fn open_guide(&mut self, topic: Topic, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let editor = edit.editor.entity_id();
        let chosen = topic.chosen(&edit.value["draft"]["prompt"]);
        if matches!(topic, Topic::Pace | Topic::Camera) {
            let entries = topic
                .keys()
                .into_iter()
                .map(|key| {
                    let name = topic.name(key);
                    let selected = chosen.as_ref() == Some(&name);
                    let target = cx.weak_entity();
                    menu::Entry::Item(
                        menu::Item::new(name.clone(), move |window, cx| {
                            let _ = target.update(cx, |this, cx| {
                                if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                                    this.write_guide(topic, (!selected).then(|| name.clone()), window, cx);
                                }
                            });
                        })
                        .checked(selected),
                    )
                })
                .collect();
            let menu = cx.new(|_| MenuView::new(entries, 200.).max_height(340.));
            return self.show_inspector_menu(at, menu, window, cx);
        }
        let store = self.store.clone();
        let recent = self.tools.recent_guides.get(topic.id()).cloned().unwrap_or_default();
        let library = cx.new(|cx| {
            let hint = t_with("desktop.guide.search", &[("topic", topic.label())]);
            let query = cx.new(|cx| InputState::new(window, cx).placeholder(hint));
            cx.observe(&store, |_, _, cx| cx.notify()).detach();
            cx.subscribe(&query, |_, _, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            if topic == Topic::Style {
                store.update(cx, |store, cx| store.load_styles(false, cx));
            }
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            Library { store, topic, picked: chosen, recent, tab: 0, query, focus }
        });
        let picked = cx.subscribe_in(&library, window, move |this, _, event: &Picked, window, cx| {
            if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                this.write_guide(topic, event.0.clone(), window, cx);
            }
        });
        let closed = cx.subscribe_in(&library, window, |this, _, _: &DismissEvent, window, cx| {
            this.inspector.maker.library = None;
            this.focus_maker(window, cx);
            cx.notify();
        });
        self.inspector.maker.library = Some((library, [picked, closed]));
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn guide_lines_are_replaced_and_removed() {
        let topic = Topic::Composition;
        let first = written(topic, &json!(["雨夜街角"]), Some("甲"));
        assert_eq!(topic.chosen(&first).as_deref(), Some("甲"));
        let second = written(topic, &first, Some("乙"));
        assert_eq!(topic.chosen(&second).as_deref(), Some("乙"));
        assert_eq!(written(topic, &second, None), json!(["雨夜街角"]));
    }
}
