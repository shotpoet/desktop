//! 自带效果包：调色、叠加画面的不透明度与划像、圆形进出、主轨转场，取值与网站合成器一致

use std::path::Path;

use concat_core::animate::Ease;
use concat_effects::{AppliedFilter, Catalogue, ParamKey, catalogue::Sources};
use concat_export::TransitionSpec;
use shotpoet_editor::{ColorAdjust, Effect, FILTER_PRESETS, Grade, TransitionKind};

use crate::error::{Error, Result};

const GRADE: &str = "shotpoet.grade";
const REVEAL: &str = "shotpoet.reveal";
const OPACITY: &str = "shotpoet.opacity";
const TRANSITION: &str = "shotpoet.transition";

const PACKAGES: [(&str, &str, &str); 4] = [
    (GRADE, include_str!("../effects/shotpoet.grade/effect.toml"), include_str!("../effects/shotpoet.grade/effect.wgsl")),
    (REVEAL, include_str!("../effects/shotpoet.reveal/effect.toml"), include_str!("../effects/shotpoet.reveal/effect.wgsl")),
    (OPACITY, include_str!("../effects/shotpoet.opacity/effect.toml"), include_str!("../effects/shotpoet.opacity/effect.wgsl")),
    (TRANSITION, include_str!("../effects/shotpoet.transition/effect.toml"), include_str!("../effects/shotpoet.transition/effect.wgsl")),
];

/// 把自带效果包写到 `root` 并加入引擎的效果目录
pub(crate) fn write_packages(root: &Path) -> Result<()> {
    let own = root.join("effects");

    for (id, manifest, shader) in PACKAGES {
        let folder = own.join(id);

        std::fs::create_dir_all(&folder)?;

        for (name, text) in [("effect.toml", manifest), ("effect.wgsl", shader)] {
            crate::write(&folder.join(name), text.as_bytes())?;
        }
    }

    Ok(())
}

pub(crate) fn install(root: &Path) -> Result<()> {
    write_packages(root)?;
    let own = root.join("effects");
    let refused = Catalogue::install(&Sources { own: &own, library: &root.join("library"), carried: None, recalled: &[] });

    match refused.imported.first() {
        Some(error) => Err(Error::Effects(error.to_string())),
        None => Ok(()),
    }
}

fn applied(id: &str, params: &[(&str, f64)]) -> AppliedFilter {
    let mut link = AppliedFilter::new(id);

    link.params = params.iter().map(|(key, value)| ((*key).to_owned(), *value)).collect();

    link
}

/// 各项都不改变画面时为 `None`
pub(crate) fn grade(color: &ColorAdjust) -> Option<AppliedFilter> {
    Grade::of(color)?;

    let look = color.filter.as_deref().and_then(|name| FILTER_PRESETS.iter().position(|preset| *preset == name)).map_or(0, |at| at + 1);
    let value = |option: Option<f64>| option.unwrap_or(0.0);

    Some(applied(
        GRADE,
        &[
            ("brightness", value(color.brightness)),
            ("contrast", value(color.contrast)),
            ("saturation", value(color.saturation)),
            ("temperature", value(color.temperature)),
            ("tint", value(color.tint)),
            ("highlights", value(color.highlights)),
            ("shadows", value(color.shadows)),
            ("look", look as f64),
            ("strength", color.strength.unwrap_or(1.0)),
        ],
    ))
}

/// 叠加画面按形状露出：`second` 为露出转场的后一幅，`ratio` 为画布宽除以高，
/// `tracks` 为 `progress` 与画面在画布上的位置、尺寸、角度随时间的取值
pub(crate) fn reveal(kind: TransitionKind, second: bool, ratio: f64, tracks: Vec<(&str, Vec<(f64, f64)>)>) -> AppliedFilter {
    let shape = match kind {
        TransitionKind::WipeLeft => 0.0,
        TransitionKind::WipeRight => 1.0,
        TransitionKind::White => 3.0,
        _ => 2.0,
    };
    let mut link = applied(REVEAL, &[("shape", shape), ("second", f64::from(u8::from(second))), ("ratio", ratio)]);

    drive(&mut link, tracks);

    link
}

/// 叠加画面的不透明度随时间的取值
pub(crate) fn opacity(points: Vec<(f64, f64)>) -> AppliedFilter {
    let mut link = AppliedFilter::new(OPACITY);

    drive(&mut link, vec![("opacity", points)]);

    link
}

fn drive(link: &mut AppliedFilter, tracks: Vec<(&str, Vec<(f64, f64)>)>) {
    for (key, points) in tracks {
        if let [(_, only)] = points.as_slice() {
            link.params.insert(key.to_owned(), *only);
        } else {
            link.keys.insert(key.to_owned(), points.into_iter().map(|(at, value)| ParamKey { at, value, ease: Ease::LINEAR }).collect());
        }
    }
}

fn shape_of(kind: TransitionKind) -> f64 {
    match kind {
        TransitionKind::Fade => 0.0,
        TransitionKind::Black => 1.0,
        TransitionKind::White => 2.0,
        TransitionKind::SlideLeft => 3.0,
        TransitionKind::SlideRight => 4.0,
        TransitionKind::SlideUp => 5.0,
        TransitionKind::SlideDown => 6.0,
        TransitionKind::WipeLeft => 7.0,
        TransitionKind::WipeRight => 8.0,
        TransitionKind::Circle => 9.0,
        TransitionKind::Zoom => 10.0,
    }
}

fn spec(duration: f64, params: &[(&str, f64)]) -> TransitionSpec {
    TransitionSpec {
        kind: TRANSITION.to_owned(),
        duration,
        params: params.iter().map(|(key, value)| ((*key).to_owned(), *value)).collect(),
    }
}

/// 主轨两段之间的转场
pub(crate) fn join(kind: TransitionKind, duration: f64) -> TransitionSpec {
    spec(duration, &[("shape", shape_of(kind))])
}

/// 引擎自带的转场包，引擎里没有这个包时为 `None`
pub(crate) fn pack_join(pack: &Effect, duration: f64) -> Option<TransitionSpec> {
    Catalogue::builtin().get(&pack.id).filter(|package| package.transition().is_some())?;

    Some(TransitionSpec { kind: pack.id.clone(), duration, params: pack.params.clone() })
}

/// 片段上的效果包，画面与声音的都在里面，引擎里没有的包会跳过
pub(crate) fn packs(effects: &[Effect]) -> Vec<AppliedFilter> {
    effects
        .iter()
        .filter(|effect| !effect.off)
        .map(|effect| {
            let mut link = AppliedFilter::new(&effect.id);

            link.params = effect.params.clone();
            Catalogue::builtin().upgrade(&mut link);

            link
        })
        .collect()
}

/// 效果包里的声音部分
pub(crate) fn sound_chain(effects: &[Effect]) -> String {
    Catalogue::builtin().audio_chain(&packs(effects))
}

/// 片头（`entering`）或片尾，从黑场或白场进出
pub(crate) fn edge(kind: TransitionKind, duration: f64, entering: bool) -> TransitionSpec {
    let blank = if kind == TransitionKind::White { 1.0 } else { 0.0 };
    let reversed = kind.reversed(entering);
    let shape = if kind.dissolves() { 0.0 } else { shape_of(kind) };
    let side = if entering != reversed { "from_blank" } else { "to_blank" };

    spec(duration, &[("shape", shape), (side, blank), ("reversed", f64::from(u8::from(reversed)))])
}
