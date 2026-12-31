//! 引擎自带的效果包：给界面列出分类、参数与缩略图

use std::path::PathBuf;
use std::sync::OnceLock;

use concat_effects::{Catalogue, Kind, Package, ParamType};
use concat_host::cards;
use shotpoet_editor::Effect;

use crate::engine;

/// 不列出的包：前三个的参数要用色轮或曲线编辑，后三个与基础转场相同
const HIDDEN: [&str; 6] =
    ["concat.adjust", "concat.color-wheels", "concat.curves", "concat.dissolve", "concat.fade-black", "concat.fade-white"];
/// 滤镜共有的强度参数
const INTENSITY: &str = "intensity";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackKind {
    Effect,
    Filter,
    Transition,
    Audio,
}

/// 名称、分类与参数的文字是上游的英文原文，界面按它们查找译文
#[derive(Clone, Debug)]
pub struct Pack {
    pub id: String,
    pub name: String,
    pub kind: PackKind,
    pub category: String,
    pub params: Vec<Param>,
}

#[derive(Clone, Debug)]
pub struct Param {
    pub key: String,
    pub label: String,
    pub unit: String,
    pub default: f64,
    pub control: Control,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Control {
    /// 步长为 0 时连续取值
    Slider {
        min: f64,
        max: f64,
        step: f64,
    },
    Choice(Vec<(String, f64)>),
    Switch,
    /// 数值为 `RRGGBBAA`
    Color,
}

/// 界面可用的全部效果包，按目录的顺序；引擎不可用时为空
pub fn packs() -> &'static [Pack] {
    static PACKS: OnceLock<Vec<Pack>> = OnceLock::new();

    PACKS.get_or_init(|| {
        if engine().is_err() {
            return Vec::new();
        }

        Catalogue::builtin()
            .packages()
            .filter(|package| package.id().starts_with("concat.") && !HIDDEN.contains(&package.id()))
            .filter_map(pack_of)
            .collect()
    })
}

pub fn pack(id: &str) -> Option<&'static Pack> {
    packs().iter().find(|pack| pack.id == id)
}

/// 参数现在的取值，没有改过时为默认值
pub fn param_value(effect: &Effect, param: &Param) -> f64 {
    effect.params.get(&param.key).copied().unwrap_or(param.default)
}

fn pack_of(package: &Package) -> Option<Pack> {
    let kind = match package.kind() {
        Kind::Effect => PackKind::Effect,
        Kind::Filter => PackKind::Filter,
        Kind::Transition => PackKind::Transition,
        Kind::Audio => PackKind::Audio,
        Kind::Generator => return None,
    };
    let manifest = &package.manifest;
    let mut params = Vec::new();

    for param in &manifest.params {
        let control = match param.kind {
            ParamType::Float => Control::Slider { min: param.min, max: param.max, step: param.step },
            ParamType::Int => Control::Slider { min: param.min, max: param.max, step: param.step.max(1.0) },
            ParamType::Bool => Control::Switch,
            ParamType::Enum => Control::Choice(param.labels.iter().cloned().zip(param.values.iter().copied()).collect()),
            ParamType::Color => Control::Color,
            // 没有对应控件的参数保持默认值
            ParamType::Point | ParamType::Wheel | ParamType::Curve => continue,
        };

        params.push(Param {
            key: param.key.clone(),
            label: param.label.clone(),
            unit: param.unit.clone(),
            default: param.default,
            control,
        });
    }

    if kind == PackKind::Filter && manifest.effect.intensity.is_none() {
        params.insert(
            0,
            Param {
                key: INTENSITY.to_owned(),
                label: "Amount".to_owned(),
                unit: "%".to_owned(),
                default: 100.0,
                control: Control::Slider { min: 0.0, max: 100.0, step: 1.0 },
            },
        );
    }

    Some(Pack { id: package.id().to_owned(), name: manifest.effect.name.clone(), kind, category: package.category().to_owned(), params })
}

fn cards_dir() -> Option<PathBuf> {
    Some(engine().ok()?.root.join("cards"))
}

/// 已经画好的缩略图，键为包的标识
pub fn thumbnails() -> Vec<(String, PathBuf)> {
    let Some(dir) = cards_dir() else { return Vec::new() };

    cards::cards(Catalogue::builtin(), &dir).into_iter().filter(|card| card.is_drawn()).map(|card| (card.id, card.path)).collect()
}

/// 画出缺少的缩略图，每画好一批调用一次 `ready`；没有显卡时不画。耗时，放在后台线程
pub fn draw_thumbnails(mut ready: impl FnMut()) {
    let Some(dir) = cards_dir() else { return };
    let wanted = cards::cards(Catalogue::builtin(), &dir);

    cards::prune(&dir, &wanted);

    let missing: Vec<_> = wanted.into_iter().filter(|card| pack(&card.id).is_some() && !card.is_drawn()).collect();

    if !missing.is_empty() {
        cards::draw_all(&dir, &missing, None, |drawn, _| {
            if !drawn.is_empty() {
                ready();
            }
        });
    }
}
