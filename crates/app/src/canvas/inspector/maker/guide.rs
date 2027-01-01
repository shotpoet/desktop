//! 影视指导：风格、配色、构图、节奏、运镜与特效。选择后在提示词中写入一行说明，顶部胶囊从提示词中读出当前选择

use shotpoet_core::api::library::UploadFile;

use super::library::{Library, Picked};
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(in crate::canvas) enum Topic {
    Style,
    Palette,
    Composition,
    Pace,
    Camera,
    Effect,
    /// 官方角色，选中后作为参考图加入，不写入提示词
    Role,
}

/// 配色的键与五个色样
pub(super) const PALETTES: [(&str, [u32; 5]); 12] = [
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
const CAMERAS: [&str; 12] = [
    "establishing",
    "followBack",
    "trackSide",
    "aerial",
    "lowAngle",
    "highAngle",
    "orbitLeft",
    "orbitRight",
    "footsteps",
    "pushEyes",
    "overShoulder",
    "throughWindow",
];
/// 特效与所属分类
pub(super) const EFFECTS: [(&str, &str); 18] = [
    ("exposure", "material"),
    ("butterflies", "particle"),
    ("bubble", "dream"),
    ("splash", "particle"),
    ("trails", "light"),
    ("float", "dream"),
    ("shatter", "particle"),
    ("prism", "light"),
    ("popup", "dream"),
    ("wave", "dream"),
    ("freeze", "particle"),
    ("papercut", "material"),
    ("stars", "light"),
    ("painting", "material"),
    ("doorway", "light"),
    ("melt", "material"),
    ("rush", "light"),
    ("moonrise", "dream"),
];
/// 官方角色与性别、年龄段、文化区域
pub(super) const ROLES: [(&str, [&str; 3]); 12] = [
    ("recordist", ["female", "young", "eastAsia"]),
    ("keeper", ["male", "senior", "africa"]),
    ("magician", ["female", "young", "eastAsia"]),
    ("chef", ["male", "middle", "eastAsia"]),
    ("florist", ["female", "senior", "eastAsia"]),
    ("saxophonist", ["male", "middle", "middleEast"]),
    ("astronomer", ["female", "young", "africa"]),
    ("kitemaker", ["male", "middle", "eastAsia"]),
    ("mechanic", ["female", "young", "europe"]),
    ("diver", ["male", "senior", "europe"]),
    ("puppeteer", ["female", "young", "eastAsia"]),
    ("observer", ["male", "young", "eastAsia"]),
];
/// 最近使用保留的数量
const RECENT: usize = 24;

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
            Topic::Effect => "effect",
            Topic::Role => "role",
        }
    }

    pub(super) fn label(self) -> String {
        t(&format!("desktop.guide.{}.label", self.id()))
    }

    /// 素材库里的名称
    pub(super) fn shelf(self) -> String {
        if self == Topic::Camera { t("desktop.guide.camera.shelf") } else { self.label() }
    }

    /// 写入提示词的一行的开头，例如「画面配色：」
    fn lead(self) -> String {
        t(&format!("desktop.guide.{}.lead", self.id()))
    }

    pub(super) fn keys(self) -> Vec<&'static str> {
        match self {
            Topic::Style => vec![],
            Topic::Palette => PALETTES.iter().map(|(key, _)| *key).collect(),
            Topic::Composition => COMPOSITIONS.to_vec(),
            Topic::Pace => PACES.to_vec(),
            Topic::Camera => CAMERAS.to_vec(),
            Topic::Effect => EFFECTS.iter().map(|(key, _)| *key).collect(),
            Topic::Role => ROLES.iter().map(|(key, _)| *key).collect(),
        }
    }

    pub(super) fn name(self, key: &str) -> String {
        t(&format!("desktop.guide.{}.{key}", self.id()))
    }

    /// 名称后的说明：运镜与特效为写入提示词的描述，角色为职业
    pub(super) fn note(self, key: &str) -> Option<String> {
        matches!(self, Topic::Camera | Topic::Effect | Topic::Role).then(|| t(&format!("desktop.guide.{}.{key}Note", self.id())))
    }

    /// 可以同时选择多项
    pub(super) fn multiple(self) -> bool {
        matches!(self, Topic::Effect | Topic::Role)
    }

    /// 提示词里这一行的范围与其中的名称
    fn find(self, text: &str) -> Option<(std::ops::Range<usize>, Vec<String>)> {
        let lead = self.lead();
        let start = text.find(&lead)?;
        let rest = &text[start + lead.len()..];
        let end = rest.find(['。', '\n']).or_else(|| rest.find(". ")).unwrap_or(rest.trim_end_matches('.').len());
        let tail = rest[end..].chars().next().filter(|c| matches!(c, '。' | '.')).map_or(0, char::len_utf8);
        let (mut depth, mut names) = (0, vec![String::new()]);
        for c in rest[..end].chars() {
            match c {
                '（' | '(' => depth += 1,
                '）' | ')' => depth -= 1,
                '、' | '；' | ';' if depth == 0 => names.push(String::new()),
                _ if depth == 0 => names.last_mut().unwrap().push(c),
                _ => {}
            }
        }
        let names: Vec<_> = names.iter().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect();
        (!names.is_empty()).then_some((start..start + lead.len() + end + tail, names))
    }

    /// 写入提示词的一行，括号里为色值或画面说明
    pub(super) fn line(self, names: &[String]) -> String {
        let lead = self.lead();
        let wide = lead.ends_with('：');
        let items: Vec<_> = names
            .iter()
            .map(|name| {
                let key = self.keys().into_iter().find(|key| self.name(key) == *name);
                let note = match PALETTES.iter().find(|(other, _)| self == Topic::Palette && Some(*other) == key) {
                    Some((_, colors)) => Some(colors.iter().map(|color| format!("#{color:06X}")).collect::<Vec<_>>().join(" ")),
                    None => key.and_then(|key| self.note(key)),
                };
                match note {
                    Some(note) if wide => format!("{name}（{note}）"),
                    Some(note) => format!("{name} ({note})"),
                    None => name.clone(),
                }
            })
            .collect();
        format!("{lead}{}{}", items.join(if wide { "、" } else { "; " }), if wide { "。" } else { "." })
    }

    /// 提示词中当前选择的名称
    pub(super) fn chosen(self, prompt: &Value) -> Vec<String> {
        array(prompt).iter().filter_map(Value::as_str).find_map(|text| self.find(text)).map(|(_, names)| names).unwrap_or_default()
    }

    /// 应用资源里的图片路径
    pub(super) fn art(self, key: &str) -> Option<String> {
        match self {
            Topic::Palette | Topic::Composition => Some(format!("guide/{key}.webp")),
            Topic::Camera => Some(format!("guide/moves/{key}.webp")),
            Topic::Effect => Some(format!("guide/effects/{key}.webp")),
            Topic::Role => Some(format!("guide/roles/{key}.webp")),
            _ => None,
        }
    }

    /// 已选项的缩略图
    pub(super) fn picture(self, name: &str) -> Option<String> {
        self.keys().into_iter().find(|key| self.name(key) == name).and_then(|key| self.art(key))
    }
}

/// 替换提示词中的一行，`names` 为空时移除
fn written(topic: Topic, prompt: &Value, names: &[String]) -> Value {
    let mut parts = array(prompt).to_vec();
    let mut line = (!names.is_empty()).then(|| topic.line(names));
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

impl Canvas {
    fn write_guide(&mut self, topic: Topic, names: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_mut() else { return };
        edit.capture_text(cx);
        let Some(edit) =
            self.inspector.active.as_ref().filter(|edit| edit.save_error.is_none() && presets::available(&edit.value["draft"]))
        else {
            return;
        };
        let mut value = edit.value.clone();
        value["draft"]["prompt"] = written(topic, &value["draft"]["prompt"], &names);
        self.set_parameters(value, true, false, window, cx);
        self.remember(topic, names);
        cx.notify();
    }

    /// 记入最近使用，配色等按名称，运镜、特效与角色按键
    fn remember(&mut self, topic: Topic, names: Vec<String>) {
        if names.is_empty() {
            return;
        }
        let now = chrono::Utc::now().timestamp();
        let recent = self.tools.recent_guides.entry(topic.id().to_owned()).or_default();
        for name in names.into_iter().rev() {
            let id = topic.keys().into_iter().find(|key| topic.name(key) == name).map_or(name, str::to_owned);
            recent.retain(|(other, _)| *other != id);
            recent.insert(0, (id, now));
        }
        recent.truncate(RECENT);
        self.tools.save();
    }

    pub(super) fn clear_guide(&mut self, topic: Topic, window: &mut Window, cx: &mut Context<Self>) {
        self.write_guide(topic, vec![], window, cx);
    }

    pub(super) fn open_guide(&mut self, topic: Topic, at: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let editor = edit.editor.entity_id();
        let chosen = topic.chosen(&edit.value["draft"]["prompt"]);
        if topic == Topic::Pace {
            let entries = topic
                .keys()
                .into_iter()
                .map(|key| {
                    let name = topic.name(key);
                    let selected = chosen.contains(&name);
                    let target = cx.weak_entity();
                    menu::Entry::Item(
                        menu::Item::new(name.clone(), move |window, cx| {
                            let _ = target.update(cx, |this, cx| {
                                if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                                    let names = if selected { vec![] } else { vec![name.clone()] };
                                    this.write_guide(topic, names, window, cx);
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
        let library = cx.new(|cx| Library::new(store, topic, chosen, recent, window, cx));
        let picked = cx.subscribe_in(&library, window, move |this, _, event: &Picked, window, cx| {
            if this.inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == editor) {
                if topic == Topic::Role {
                    this.cast_roles(event.0.clone(), cx);
                } else {
                    this.write_guide(topic, event.0.clone(), window, cx);
                }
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

    /// 把官方角色的图片放到画布上，并作为当前草稿的参考图
    fn cast_roles(&mut self, names: Vec<String>, cx: &mut Context<Self>) {
        let files: Vec<_> = names
            .iter()
            .filter_map(|name| {
                let data = cx.asset_source().load(&Topic::Role.picture(name)?).ok()??;
                Some(UploadFile::bytes(format!("{name}.webp"), data.into_owned()))
            })
            .collect();
        self.cast_files(files, cx);
        self.remember(Topic::Role, names);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn guide_lines_are_replaced_and_removed() {
        let topic = Topic::Composition;
        let first = written(topic, &json!(["雨夜街角"]), &["甲".into()]);
        assert_eq!(topic.chosen(&first), ["甲"]);
        let second = written(topic, &first, &["乙".into(), "丙".into()]);
        assert_eq!(topic.chosen(&second), ["乙", "丙"]);
        assert_eq!(written(topic, &second, &[]), json!(["雨夜街角"]));
    }
}
