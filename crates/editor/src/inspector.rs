//! 属性面板里的值与时间线数据之间的换算与限制：滑块的取值范围、写回片段时的取舍（取消设置、清空、取整）

use crate::keyframes::KeyframeProp;
use crate::model::{ColorAdjust, Crop, Item, MIN_LENGTH, TextStyle, Timeline, Transform};
use crate::text::style_of;

/// 速度滑块的范围与步长，快捷档位
pub const SPEED_RANGE: (f64, f64) = (0.25, 4.0);
pub const SPEED_STEP: f64 = 0.05;
pub const SPEED_PRESETS: [f64; 4] = [0.5, 1.0, 1.5, 2.0];

/// 画面参数的滑块范围（百分比或度）：缩放、位置、旋转、不透明度；音量
pub const SCALE_RANGE: (f64, f64) = (10.0, 400.0);
pub const POSITION_RANGE: (f64, f64) = (-100.0, 100.0);
pub const ROTATION_RANGE: (f64, f64) = (-180.0, 180.0);
pub const OPACITY_RANGE: (f64, f64) = (0.0, 100.0);
pub const VOLUME_RANGE: (f64, f64) = (0.0, 200.0);

/// 缓推缓拉的滑块范围（百分比）、单边裁切的上限（百分比）
pub const ZOOM_RANGE: (f64, f64) = (-30.0, 50.0);
pub const CROP_MAX: f64 = 45.0;

/// 淡入淡出的上限（秒）：不超过片段长度的一半且至多 5 秒；上限不足 0.1 秒时不提供
pub fn fade_limit(length: f64) -> f64 {
    (length / 2.0).clamp(0.0, 5.0)
}

/// 时长滑块的上限（秒）：至少 30 秒，更长的片段取整
pub fn duration_max(length: f64) -> f64 {
    30.0_f64.max(length.ceil())
}

/// 时长滑块的取值：取到 0.1 秒，不小于 `MIN_LENGTH`
pub fn clamp_duration(value: f64) -> f64 {
    ((value * 10.0).round() / 10.0).max(MIN_LENGTH)
}

/// 画面里「恢复默认」：清掉变换、适配方式与不透明度，关键帧只保留音量
pub fn reset_picture(item: &Item) -> Item {
    let volume = item
        .keyframes
        .as_ref()
        .and_then(|keyframes| keyframes.get("volume"))
        .map(|frames| [("volume".to_owned(), frames.clone())].into_iter().collect());

    Item { transform: None, fit: None, opacity: None, keyframes: volume, ..item.clone() }
}

/// 音频里「恢复默认」：清掉音量、淡入淡出与静音，音量关键帧一并去掉
pub fn reset_audio(item: &Item) -> Item {
    let mut keyframes = item.keyframes.clone();

    if let Some(keyframes) = keyframes.as_mut() {
        keyframes.remove(KeyframeProp::Volume.as_str());
    }

    Item {
        volume: None,
        fade_in: None,
        fade_out: None,
        muted: None,
        keyframes: keyframes.filter(|keyframes| !keyframes.is_empty()),
        ..item.clone()
    }
}

/// 速度：取到 0.01，1 倍速不写入（快捷档位的 1 倍同样清掉）
pub fn set_speed(item: &Item, value: f64) -> Item {
    let value = (value * 100.0).round() / 100.0;

    Item { speed: if value == 1.0 { None } else { Some(value) }, ..item.clone() }
}

/// 静音：关闭时清掉字段
pub fn set_muted(item: &Item, muted: bool) -> Item {
    Item { muted: muted.then_some(true), ..item.clone() }
}

/// 淡入、淡出：0 清掉字段
pub fn set_fade_in(item: &Item, value: f64) -> Item {
    Item { fade_in: (value != 0.0).then_some(value), ..item.clone() }
}

pub fn set_fade_out(item: &Item, value: f64) -> Item {
    Item { fade_out: (value != 0.0).then_some(value), ..item.clone() }
}

/// 图片缓推缓拉：`percent` 为 -30 到 50 的百分比，0 清掉字段，否则为 `1 + percent / 100`
pub fn set_zoom(item: &Item, percent: f64) -> Item {
    Item { zoom: (percent != 0.0).then_some(1.0 + percent / 100.0), ..item.clone() }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropSide {
    Left,
    Right,
    Top,
    Bottom,
}

/// 裁剪：`percent` 为 0 到 45 的百分比；四边都为 0 时清掉字段
pub fn set_crop(item: &Item, side: CropSide, percent: f64) -> Item {
    let mut crop = item.crop.unwrap_or(Crop { left: 0.0, top: 0.0, right: 0.0, bottom: 0.0 });
    let amount = percent / 100.0;

    match side {
        CropSide::Left => crop.left = amount,
        CropSide::Right => crop.right = amount,
        CropSide::Top => crop.top = amount,
        CropSide::Bottom => crop.bottom = amount,
    }

    Item {
        crop: if [crop.left, crop.top, crop.right, crop.bottom].iter().any(|value| *value > 0.0) { Some(crop) } else { None },
        ..item.clone()
    }
}

/// 翻转：水平、垂直各自开关
pub fn toggle_flip(item: &Item, horizontal: bool) -> Item {
    let mut transform = item.transform.unwrap_or(Transform::IDENTITY);

    if horizontal {
        transform.flip_x = Some(!transform.flip_x.unwrap_or(false));
    } else {
        transform.flip_y = Some(!transform.flip_y.unwrap_or(false));
    }

    Item { transform: Some(transform), ..item.clone() }
}

/// 调色的各项，滑块为 -100 到 100
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorField {
    Brightness,
    Contrast,
    Saturation,
    Temperature,
    Tint,
    Highlights,
    Shadows,
}

impl ColorField {
    /// 语言包里的键名
    pub fn name(self) -> &'static str {
        match self {
            Self::Brightness => "brightness",
            Self::Contrast => "contrast",
            Self::Saturation => "saturation",
            Self::Temperature => "temperature",
            Self::Tint => "tint",
            Self::Highlights => "highlights",
            Self::Shadows => "shadows",
        }
    }

    pub const ALL: [ColorField; 7] =
        [Self::Brightness, Self::Contrast, Self::Saturation, Self::Temperature, Self::Tint, Self::Highlights, Self::Shadows];

    fn slot(self, color: &mut ColorAdjust) -> &mut Option<f64> {
        match self {
            Self::Brightness => &mut color.brightness,
            Self::Contrast => &mut color.contrast,
            Self::Saturation => &mut color.saturation,
            Self::Temperature => &mut color.temperature,
            Self::Tint => &mut color.tint,
            Self::Highlights => &mut color.highlights,
            Self::Shadows => &mut color.shadows,
        }
    }
}

/// 调色的一项：`percent` 为 -100 到 100，0 清掉字段
pub fn set_color(item: &Item, field: ColorField, percent: f64) -> Item {
    let mut color = item.color.clone().unwrap_or_default();

    *field.slot(&mut color) = (percent != 0.0).then_some(percent / 100.0);

    Item { color: Some(color), ..item.clone() }
}

/// 滤镜预设：为空时清掉；强度沿用原来的
pub fn set_filter(item: &Item, preset: Option<&str>) -> Item {
    let mut color = item.color.clone().unwrap_or_default();

    color.filter = preset.map(str::to_owned);

    Item { color: Some(color), ..item.clone() }
}

/// 应用滤镜预设（预设面板）：强度沿用原来的，没有时为 1；清除滤镜时强度一并清掉
pub fn apply_filter(item: &Item, preset: Option<&str>) -> Item {
    let mut color = item.color.clone().unwrap_or_default();

    color.filter = preset.map(str::to_owned);
    color.strength = preset.map(|_| color.strength.unwrap_or(1.0));

    Item { color: Some(color), ..item.clone() }
}

/// 滤镜强度：`percent` 为 0 到 100
pub fn set_filter_strength(item: &Item, percent: f64) -> Item {
    let mut color = item.color.clone().unwrap_or_default();

    color.strength = Some(percent / 100.0);

    Item { color: Some(color), ..item.clone() }
}

/// 把字幕轨上所有字幕的样式与位置（位置、缩放，不含旋转）换成这一条的，即「应用到全部字幕」
pub fn apply_to_all_subtitles(timeline: &Timeline, source: &Item) -> Timeline {
    let style: TextStyle = style_of(source);
    let transform = source.transform.unwrap_or(Transform::IDENTITY);
    let mut next = timeline.clone();

    for track in next.tracks.iter_mut().filter(|track| track.subtitles == Some(true)) {
        for item in &mut track.items {
            let own = item.transform.unwrap_or(Transform::IDENTITY);

            item.style = Some(style.clone());
            item.transform = Some(Transform { x: transform.x, y: transform.y, scale: transform.scale, ..own });
        }
    }

    next
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keyframes::{KeyframeProp, set_keyframe};
    use crate::ops::empty_timeline;
    use crate::subtitles::{Cue, with_subtitles};

    #[test]
    fn value_rules() {
        let item = Item { key: "k".into(), ..Default::default() };

        assert_eq!(set_speed(&item, 1.004).speed, None);
        assert_eq!(set_speed(&item, 1.5049).speed, Some(1.5));
        assert_eq!(set_fade_in(&item, 0.0).fade_in, None);
        assert_eq!(set_zoom(&item, 20.0).zoom, Some(1.2));
        assert_eq!(set_zoom(&item, 0.0).zoom, None);
        assert_eq!((fade_limit(1.0), fade_limit(20.0), duration_max(45.2)), (0.5, 5.0, 46.0));

        let cropped = set_crop(&item, CropSide::Left, 10.0);

        assert_eq!(cropped.crop.unwrap().left, 0.1);
        assert!(set_crop(&cropped, CropSide::Left, 0.0).crop.is_none());

        let tinted = set_color(&item, ColorField::Tint, 50.0);

        assert_eq!(tinted.color.as_ref().unwrap().tint, Some(0.5));
        assert_eq!(set_color(&tinted, ColorField::Tint, 0.0).color.unwrap().tint, None);

        let filtered = apply_filter(&item, Some("warm"));

        assert_eq!(filtered.color.as_ref().unwrap().strength, Some(1.0));
        assert_eq!(apply_filter(&filtered, None).color.unwrap().strength, None);
        assert_eq!(toggle_flip(&item, true).transform.unwrap().flip_x, Some(true));
    }

    #[test]
    fn resets_keep_volume_keyframes() {
        let item = Item { key: "k".into(), fit: Some("cover".into()), opacity: Some(0.5), volume: Some(2.0), ..Default::default() };
        let item = set_keyframe(&set_keyframe(&item, KeyframeProp::Volume, 0.0, 0.5), KeyframeProp::X, 0.0, 0.1);
        let picture = reset_picture(&item);

        assert_eq!(
            (picture.fit.clone(), picture.opacity, picture.keyframes.as_ref().unwrap().len(), picture.volume),
            (None, None, 1, Some(2.0))
        );

        let audio = reset_audio(&item);

        assert_eq!((audio.volume, audio.keyframes.as_ref().unwrap().keys().map(String::as_str).collect::<Vec<_>>()), (None, vec!["x"]));
    }

    #[test]
    fn apply_subtitle_style_to_all() {
        let cues = vec![
            Cue { start: 0.0, end: 1.0, text: "a".into(), ..Default::default() },
            Cue { start: 1.0, end: 2.0, text: "b".into(), ..Default::default() },
        ];
        let timeline = with_subtitles(&empty_timeline(), &cues);
        let mut source = timeline.tracks[0].items[0].clone();

        source.style.as_mut().unwrap().size = 0.1;
        source.transform = Some(Transform { y: 0.2, rotation: 30.0, ..Transform::IDENTITY });

        let next = apply_to_all_subtitles(&timeline, &source);

        assert_eq!(
            (
                next.tracks[0].items[1].style.as_ref().unwrap().size,
                next.tracks[0].items[1].transform.unwrap().y,
                next.tracks[0].items[1].transform.unwrap().rotation
            ),
            (0.1, 0.2, 0.0)
        );
    }
}
