//! 片段的扩展效果：效果包、转场包、混合模式、蒙版、变速曲线、抠像与防抖，只由桌面客户端渲染，网页端原样保存

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::layout::speed_of;
use crate::model::{Item, TransitionKind};

/// 一个效果包：`id` 为包的标识，`params` 只记录改过的参数，`off` 为暂时停用
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Effect {
    pub id: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub params: BTreeMap<String, f64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
}

/// 蒙版：`x`、`y` 为中心偏离画面中心的比例，`width`、`height` 以画面短边为 1，`round` 为矩形圆角，`feather` 为羽化（都是 0 到 1）
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Mask {
    pub shape: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub rotation: f64,
    #[serde(default)]
    pub round: f64,
    #[serde(default)]
    pub feather: f64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub invert: bool,
}

/// 蒙版的形状
pub const MASK_SHAPES: [&str; 6] = ["rectangle", "circle", "linear", "mirror", "heart", "star"];

impl Mask {
    pub fn new(shape: &str) -> Mask {
        Mask { shape: shape.to_owned(), x: 0.0, y: 0.0, width: 0.6, height: 0.6, rotation: 0.0, round: 0.0, feather: 0.0, invert: false }
    }
}

/// 抠像：`subject` 为保留的主体（`auto`、`person`、`object`），`feather` 为边缘羽化占画面宽度的比例
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cutout {
    pub subject: String,
    #[serde(default)]
    pub feather: f64,
}

pub const CUTOUT_SUBJECTS: [&str; 3] = ["auto", "person", "object"];

/// 防抖：`strength` 为平滑程度（0 到 1），`zoom` 为遮住画面边缘允许的最大放大倍数
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stabilize {
    pub strength: f64,
    pub zoom: f64,
}

impl Default for Stabilize {
    fn default() -> Self {
        Stabilize { strength: 0.5, zoom: 1.2 }
    }
}

/// 叠加画面的混合模式，没有设置时为正常
pub const BLENDS: [&str; 5] = ["multiply", "screen", "add", "lighten", "darken"];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Fx {
    /// 按添加的顺序依次作用
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// 主轨上与下一个片段之间的转场包，时长取片段的 `transition`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask: Option<Mask>,
    /// 变速曲线，见 [`Curve`]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curve: Option<Curve>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutout: Option<Cutout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stabilize: Option<Stabilize>,
    #[serde(flatten)]
    pub rest: Map<String, Value>,
}

/// 转场包对应的基础转场：网页端按它显示，改成别的转场后转场包不再生效
pub const PACK_BASE: TransitionKind = TransitionKind::Fade;

/// 设置主轨接缝上的转场包，`None` 时换回基础转场
pub fn set_transition_pack(item: &Item, pack: Option<Effect>) -> Item {
    edit_fx(item, |fx| fx.transition = pack)
}

/// 修改扩展效果，改完没有内容时去掉整个字段
pub fn edit_fx(item: &Item, change: impl FnOnce(&mut Fx)) -> Item {
    let mut fx = item.fx.clone().unwrap_or_default();

    change(&mut fx);

    Item { fx: (fx != Fx::default()).then_some(fx), ..item.clone() }
}

/// 主轨接缝上生效的转场包
pub fn transition_pack(item: &Item) -> Option<&Effect> {
    let pack = item.fx.as_ref()?.transition.as_ref()?;

    item.transition.is_some_and(|base| base.kind == PACK_BASE).then_some(pack)
}

/// 变速曲线：（时间线上 0 到 1 的位置，相对片段速度的倍数），相邻两点直线相连，全程平均为 1，
/// 片段的长度只由 `speed` 决定
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<(f64, f64)>")]
pub struct Curve(Vec<(f64, f64)>);

impl From<Vec<(f64, f64)>> for Curve {
    fn from(points: Vec<(f64, f64)>) -> Curve {
        Curve::new(points)
    }
}

/// 变速预设：名称与各点，倍数在使用时换算成平均为 1
pub const CURVE_PRESETS: [(&str, &[(f64, f64)]); 6] = [
    ("montage", &[(0.0, 2.6), (0.3, 2.6), (0.45, 0.6), (0.6, 0.6), (0.72, 2.6), (1.0, 2.6)]),
    ("hero", &[(0.0, 2.2), (0.35, 2.2), (0.48, 0.45), (0.68, 0.45), (0.8, 2.2), (1.0, 2.2)]),
    ("bullet", &[(0.0, 3.2), (0.4, 3.2), (0.46, 0.35), (0.62, 0.35), (0.68, 3.2), (1.0, 3.2)]),
    ("jumpCut", &[(0.0, 0.8), (0.42, 0.8), (0.47, 4.0), (0.55, 4.0), (0.6, 0.8), (1.0, 0.8)]),
    ("flashIn", &[(0.0, 4.0), (0.25, 3.2), (0.45, 1.0), (1.0, 0.8)]),
    ("flashOut", &[(0.0, 0.8), (0.55, 1.0), (0.75, 3.2), (1.0, 4.0)]),
];

impl Curve {
    /// 整理各点：位置限制在 0 到 1 并排好顺序，补上两端，倍数换算成平均为 1
    pub fn new(mut points: Vec<(f64, f64)>) -> Curve {
        points.retain(|(at, times)| at.is_finite() && times.is_finite());

        for (at, times) in &mut points {
            *at = at.clamp(0.0, 1.0);
            *times = times.clamp(0.01, 100.0);
        }

        points.sort_by(|a, b| a.0.total_cmp(&b.0));

        let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) else {
            return Curve(vec![(0.0, 1.0), (1.0, 1.0)]);
        };

        if first.0 > 0.0 {
            points.insert(0, (0.0, first.1));
        }

        if last.0 < 1.0 {
            points.push((1.0, last.1));
        }

        let mean = area(&points, 1.0);

        if (mean - 1.0).abs() > 1e-9 {
            for (_, times) in &mut points {
                *times /= mean;
            }
        }

        Curve(points)
    }

    pub fn preset(name: &str) -> Option<Curve> {
        CURVE_PRESETS.iter().find(|(found, _)| *found == name).map(|(_, points)| Curve::new(points.to_vec()))
    }

    /// 与预设一致时为预设的名称
    pub fn preset_name(&self) -> Option<&'static str> {
        CURVE_PRESETS.iter().map(|(name, _)| *name).find(|name| {
            Curve::preset(name).is_some_and(|preset| {
                preset.0.len() == self.0.len()
                    && preset.0.iter().zip(&self.0).all(|(a, b)| (a.0 - b.0).abs() < 1e-3 && (a.1 - b.1).abs() < 1e-3)
            })
        })
    }

    pub fn points(&self) -> &[(f64, f64)] {
        &self.0
    }

    /// 从起点到 `at` 用掉的素材占全部素材的比例
    pub fn consumed(&self, at: f64) -> f64 {
        area(&self.0, at.clamp(0.0, 1.0))
    }

    /// 在 `at` 处分成两段，每段为（自己的曲线，平均倍数）
    fn split(&self, at: f64) -> [(Curve, f64); 2] {
        let middle = value(&self.0, at);
        let part = |from: f64, to: f64| {
            let mut points = vec![(0.0, if from == 0.0 { self.0[0].1 } else { middle })];

            points.extend(self.0.iter().filter(|(x, _)| *x > from && *x < to).map(|(x, times)| ((x - from) / (to - from), *times)));
            points.push((1.0, if to == 1.0 { self.0[self.0.len() - 1].1 } else { middle }));

            let mean = area(&points, 1.0);

            (Curve::new(points), mean)
        };

        [part(0.0, at), part(at, 1.0)]
    }
}

fn value(points: &[(f64, f64)], at: f64) -> f64 {
    let next = points.iter().position(|(x, _)| *x > at).unwrap_or(points.len() - 1).max(1);
    let ((x0, a), (x1, b)) = (points[next - 1], points[next]);

    if x1 > x0 { a + (b - a) * ((at - x0) / (x1 - x0)).clamp(0.0, 1.0) } else { b }
}

/// 曲线从 0 到 `at` 下方的面积
fn area(points: &[(f64, f64)], at: f64) -> f64 {
    points
        .windows(2)
        .take_while(|pair| pair[0].0 < at)
        .map(|pair| {
            let ((x0, a), (x1, _)) = (pair[0], pair[1]);
            let end = x1.min(at);

            (end - x0) * (a + if end < x1 { value(points, end) } else { pair[1].1 }) / 2.0
        })
        .sum()
}

/// 片段的变速曲线
pub fn curve_of(item: &Item) -> Option<&Curve> {
    item.fx.as_ref()?.curve.as_ref()
}

/// 片段从起点播放 `local` 秒用掉的素材时长（秒），`length` 为片段在时间线上的长度
pub fn source_elapsed(item: &Item, local: f64, length: f64) -> f64 {
    match curve_of(item).filter(|_| length > 0.0) {
        Some(curve) => curve.consumed(local / length) * length * speed_of(item),
        None => local * speed_of(item),
    }
}

/// 在 `local` 处分割变速片段：两段各自的扩展效果与速度，没有曲线时为 `None`
pub(crate) fn split_speed(item: &Item, local: f64, length: f64) -> Option<[(Option<Fx>, f64); 2]> {
    let curve = curve_of(item)?;

    Some(curve.split((local / length).clamp(1e-6, 1.0 - 1e-6)).map(|(part, mean)| {
        let fx = item.fx.clone().map(|fx| Fx { curve: Some(part), ..fx });

        (fx, (speed_of(item) * mean).clamp(0.1, 10.0))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{SourceInfo, SourceKind, item_length, layout_timeline};
    use crate::model::{Timeline, Track, TrackKind};
    use crate::ops::split_item;

    #[test]
    fn curves_keep_the_length_and_split_at_the_same_picture() {
        let source = SourceInfo { kind: SourceKind::Video, src: String::new(), duration: 20.0, width: 0, height: 0 };
        let clip = Item {
            key: "a".into(),
            upload: Some("a.mp4".into()),
            source_in: Some(2.0),
            source_out: Some(12.0),
            speed: Some(2.0),
            fx: Some(Fx { curve: Curve::preset("hero"), ..Default::default() }),
            ..Default::default()
        };

        assert!((item_length(&clip, Some(&source)) - 5.0).abs() < 1e-9);
        assert!((source_elapsed(&clip, 5.0, 5.0) - 10.0).abs() < 1e-9);

        let mut track = Track::new("main", TrackKind::Video);
        track.main = Some(true);
        track.items.push(clip.clone());
        let timeline = Timeline { ratio: None, tracks: vec![track] };
        let cut = split_item(&timeline, "a", 1.5, |_| Some(&source)).unwrap().timeline;
        let layout = layout_timeline(&cut, |_| Some(&source));
        let parts = &cut.tracks[0].items;
        let whole = |local: f64| 2.0 + source_elapsed(&clip, local, 5.0);

        assert!((layout.duration - 5.0).abs() < 2e-3);

        for local in [0.5, 1.4, 1.6, 3.0, 4.9] {
            let part = &parts[usize::from(local > 1.5)];
            let place = layout.placements[&part.key];
            let found = part.source_in.unwrap() + source_elapsed(part, local - place.start, place.length);

            assert!((found - whole(local)).abs() < 5e-3, "{local}: {found} {}", whole(local));
        }
    }

    #[test]
    fn unknown_fields_survive_a_round_trip() {
        let text = r#"{"key":"a","later":{"x":1},"fx":{"effects":[{"id":"concat.glow","params":{"amount":0.5}}],"curve":[[0.0,1.0],[1.0,1.0]],"newer":true}}"#;
        let item: Item = serde_json::from_str(text).unwrap();

        assert_eq!(serde_json::to_value(&item).unwrap(), serde_json::from_str::<Value>(text).unwrap());
    }
}
