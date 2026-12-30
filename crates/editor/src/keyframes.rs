//! 关键帧的增删改与参数取值：有关键帧的参数改的是播放头处的关键帧，没有时改基准值

use crate::layout::key_value;
use crate::model::{Ease, Item, Keyframe, Transform};
use crate::ops::round3;

/// 同一时间（1/48 秒以内）视为同一帧
pub const SAME_FRAME: f64 = 1.0 / 48.0;

/// 可设关键帧的参数
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyframeProp {
    X,
    Y,
    Scale,
    Rotation,
    Opacity,
    Volume,
}

impl KeyframeProp {
    pub const ALL: [KeyframeProp; 6] = [Self::X, Self::Y, Self::Scale, Self::Rotation, Self::Opacity, Self::Volume];

    /// 保存时 `keyframes` 里的键
    pub fn as_str(self) -> &'static str {
        match self {
            Self::X => "x",
            Self::Y => "y",
            Self::Scale => "scale",
            Self::Rotation => "rotation",
            Self::Opacity => "opacity",
            Self::Volume => "volume",
        }
    }
}

pub(crate) fn same_time(a: f64, b: f64) -> bool {
    (a - b).abs() < SAME_FRAME
}

/// 参数的基准值（没有关键帧时的值）
pub fn base_value(item: &Item, prop: KeyframeProp) -> f64 {
    let transform = item.transform.unwrap_or(Transform::IDENTITY);

    match prop {
        KeyframeProp::Opacity => item.opacity.unwrap_or(1.0),
        KeyframeProp::Volume => item.volume.unwrap_or(1.0),
        KeyframeProp::X => transform.x,
        KeyframeProp::Y => transform.y,
        KeyframeProp::Scale => transform.scale,
        KeyframeProp::Rotation => transform.rotation,
    }
}

fn frames(item: &Item, prop: KeyframeProp) -> Option<&[Keyframe]> {
    item.keyframes.as_ref()?.get(prop.as_str()).map(Vec::as_slice)
}

/// 参数在片段 `local` 时刻的值：有关键帧时取插值，否则为基准值
pub fn value_at(item: &Item, prop: KeyframeProp, local: f64) -> f64 {
    key_value(frames(item, prop), local, base_value(item, prop))
}

pub fn has_keyframes(item: &Item, prop: KeyframeProp) -> bool {
    frames(item, prop).is_some_and(|frames| !frames.is_empty())
}

/// `local` 时刻（1/48 秒以内）的关键帧
pub fn keyframe_at(item: &Item, prop: KeyframeProp, local: f64) -> Option<Keyframe> {
    frames(item, prop)?.iter().find(|frame| same_time(frame.t, local)).copied()
}

fn with_frames(item: &Item, prop: KeyframeProp, frames: Vec<Keyframe>) -> Item {
    let mut next = item.clone();
    let mut keyframes = item.keyframes.clone().unwrap_or_default();

    if frames.is_empty() {
        keyframes.remove(prop.as_str());
    } else {
        keyframes.insert(prop.as_str().to_owned(), frames);
    }

    next.keyframes = if keyframes.is_empty() { None } else { Some(keyframes) };

    next
}

/// 在 `local` 时刻加上或更新一个关键帧，按时间排列；缓动沿用这一帧原来的设置，新帧为缓入缓出
pub fn set_keyframe(item: &Item, prop: KeyframeProp, local: f64, value: f64) -> Item {
    let existing = keyframe_at(item, prop, local);
    let mut list: Vec<Keyframe> =
        frames(item, prop).unwrap_or_default().iter().filter(|frame| !same_time(frame.t, local)).copied().collect();

    list.push(Keyframe { t: round3(local), v: value, ease: Some(existing.and_then(|frame| frame.ease).unwrap_or(Ease::InOut)) });
    list.sort_by(|a, b| a.t.total_cmp(&b.t));

    with_frames(item, prop, list)
}

pub fn remove_keyframe(item: &Item, prop: KeyframeProp, local: f64) -> Item {
    let list = frames(item, prop).unwrap_or_default().iter().filter(|frame| !same_time(frame.t, local)).copied().collect();

    with_frames(item, prop, list)
}

/// 播放头处的关键帧开关：有关键帧时删掉，没有时以当前值加一帧（对应属性面板的菱形按钮）
pub fn toggle_keyframe(item: &Item, prop: KeyframeProp, local: f64) -> Item {
    if keyframe_at(item, prop, local).is_some() {
        remove_keyframe(item, prop, local)
    } else {
        set_keyframe(item, prop, local, value_at(item, prop, local))
    }
}

/// 改一项参数：有关键帧时在 `local` 时刻加上或更新关键帧，否则改基准值
pub fn set_value(item: &Item, prop: KeyframeProp, local: f64, value: f64) -> Item {
    if has_keyframes(item, prop) {
        return set_keyframe(item, prop, local, value);
    }

    let mut next = item.clone();

    match prop {
        KeyframeProp::Opacity => next.opacity = Some(value),
        KeyframeProp::Volume => next.volume = Some(value),
        _ => {
            let mut transform = item.transform.unwrap_or(Transform::IDENTITY);

            match prop {
                KeyframeProp::X => transform.x = value,
                KeyframeProp::Y => transform.y = value,
                KeyframeProp::Scale => transform.scale = value,
                _ => transform.rotation = value,
            }

            next.transform = Some(transform);
        }
    }

    next
}

/// 片段全部关键帧的时间（去重、排序），用于在时间轴上标出
pub fn keyframe_times(item: &Item) -> Vec<f64> {
    let mut times: Vec<f64> = Vec::new();

    for list in item.keyframes.iter().flat_map(|keyframes| keyframes.values()) {
        for frame in list {
            if !times.iter().any(|time| same_time(*time, frame.t)) {
                times.push(frame.t);
            }
        }
    }

    times.sort_by(f64::total_cmp);

    times
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keyframe_edit_rules() {
        let item = Item { key: "k".into(), ..Default::default() };

        // 无关键帧时改基准值
        let item = set_value(&item, KeyframeProp::Scale, 1.0, 2.0);

        assert_eq!(item.transform.unwrap().scale, 2.0);
        assert!(item.keyframes.is_none());

        // 播放头处加一帧，之后改值写入关键帧
        let item = toggle_keyframe(&item, KeyframeProp::Scale, 1.0);
        let item = set_value(&item, KeyframeProp::Scale, 3.0, 1.0);
        let list = &item.keyframes.as_ref().unwrap()["scale"];

        assert_eq!((list.len(), list[0].v, list[0].ease, list[1].t), (2, 2.0, Some(Ease::InOut), 3.0));
        assert_eq!(value_at(&item, KeyframeProp::Scale, 2.0), 1.5);
        assert_eq!(keyframe_times(&item), [1.0, 3.0]);

        // 1/48 秒以内视为同一帧，更新而不新增，缓动沿用
        let mut linear = item.clone();

        linear.keyframes.as_mut().unwrap().get_mut("scale").unwrap()[0].ease = Some(Ease::Linear);

        let updated = set_keyframe(&linear, KeyframeProp::Scale, 1.01, 5.0);
        let list = &updated.keyframes.as_ref().unwrap()["scale"];

        assert_eq!((list.len(), list[0].v, list[0].ease), (2, 5.0, Some(Ease::Linear)));

        // 删光后 keyframes 清空
        let cleared = remove_keyframe(&remove_keyframe(&item, KeyframeProp::Scale, 1.0), KeyframeProp::Scale, 3.0);

        assert!(cleared.keyframes.is_none());
    }
}
