//! 文字片段：字体、样式预设、入场与出场动画的效果；字号、行距与文字框宽度都按画面尺寸换算，与分辨率无关

use crate::model::{Item, TextAnimation, TextStyle, Transform, Transition, TransitionKind};
use crate::ops::new_key;

/// 字体：系统字体，按无衬线、衬线、圆体与等宽四类给出字体栈
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontKey {
    Sans,
    Serif,
    Rounded,
    Mono,
}

impl FontKey {
    pub const ALL: [FontKey; 4] = [Self::Sans, Self::Serif, Self::Rounded, Self::Mono];

    /// 保存时 `style.font` 的值
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sans => "sans",
            Self::Serif => "serif",
            Self::Rounded => "rounded",
            Self::Mono => "mono",
        }
    }

    /// 未识别的字体按无衬线处理
    pub fn parse(value: &str) -> FontKey {
        Self::ALL.into_iter().find(|font| font.as_str() == value).unwrap_or(Self::Sans)
    }

    pub fn stack(self) -> &'static str {
        match self {
            Self::Sans => "\"SF Pro Text\", \"PingFang SC\", \"Hiragino Sans\", \"Noto Sans CJK SC\", \"Microsoft YaHei\", sans-serif",
            Self::Serif => "\"Times New Roman\", \"Songti SC\", \"Noto Serif CJK SC\", \"SimSun\", serif",
            Self::Rounded => "ui-rounded, \"SF Pro Rounded\", \"Hiragino Maru Gothic ProN\", \"Yuanti SC\", sans-serif",
            Self::Mono => "ui-monospace, \"SF Mono\", Menlo, \"Noto Sans Mono CJK SC\", monospace",
        }
    }
}

/// 入场动画可选的效果
pub const TEXT_MOTIONS: [&str; 6] = ["none", "fade", "rise", "zoom", "pop", "typewriter"];

/// 出场动画可选的效果：没有打字机
pub const TEXT_OUT_MOTIONS: [&str; 5] = ["none", "fade", "rise", "zoom", "pop"];

/// 文字属性面板的取值范围：字号占画面高度的百分比、描边占字号的百分比、行距、文字框宽度占画面宽度的百分比、动画时长（秒）
pub const SIZE_RANGE: (f64, f64) = (1.5, 15.0);
pub const STROKE_RANGE: (f64, f64) = (0.0, 30.0);
pub const LINE_HEIGHT_RANGE: (f64, f64) = (0.8, 2.4);
pub const BOX_WIDTH_RANGE: (f64, f64) = (10.0, 100.0);
pub const ANIMATION_RANGE: (f64, f64) = (0.1, 2.0);
pub const TEXT_MAX_CHARS: usize = 500;

/// 文字颜色、描边颜色与背景条的色板
pub const TEXT_COLORS: [&str; 7] = ["#ffffff", "#000000", "#ffd60a", "#ff453a", "#30d158", "#0a84ff", "#bf5af2"];

pub fn default_text_style() -> TextStyle {
    TextStyle {
        font: "sans".into(),
        size: 0.045,
        weight: 700,
        italic: None,
        color: "#ffffff".into(),
        stroke: Some(0.1),
        stroke_color: Some("#000000".into()),
        shadow: Some(true),
        background: None,
        align: "center".into(),
        line_height: 1.25,
        width: 0.86,
    }
}

/// 字幕的样式：白字黑边
pub fn subtitle_style() -> TextStyle {
    TextStyle { size: 0.042, stroke: Some(0.14), shadow: Some(false), ..default_text_style() }
}

/// 字幕的位置：画面下方居中
pub fn subtitle_transform() -> Transform {
    Transform { y: 0.34, ..Transform::IDENTITY }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextPresetKey {
    Title,
    Subtitle,
    Body,
    Caption,
    Label,
}

impl TextPresetKey {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Subtitle => "subtitle",
            Self::Body => "body",
            Self::Caption => "caption",
            Self::Label => "label",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextPreset {
    pub key: TextPresetKey,
    pub style: TextStyle,
    pub transform: Transform,
    pub animation: Option<TextAnimation>,
}

fn animation(enter: &str, out: &str, duration: f64) -> Option<TextAnimation> {
    Some(TextAnimation { enter: enter.into(), out: out.into(), duration })
}

/// 文字样式预设：标题、副标题、正文、字幕与标签
pub fn text_presets() -> Vec<TextPreset> {
    let base = default_text_style();
    let at = |y: f64| Transform { y, ..Transform::IDENTITY };

    vec![
        TextPreset {
            key: TextPresetKey::Title,
            style: TextStyle { size: 0.075, stroke: Some(0.06), ..base.clone() },
            transform: at(-0.26),
            animation: animation("rise", "fade", 0.5),
        },
        TextPreset {
            key: TextPresetKey::Subtitle,
            style: TextStyle { size: 0.05, weight: 400, stroke: Some(0.06), ..base.clone() },
            transform: at(-0.16),
            animation: animation("fade", "fade", 0.4),
        },
        TextPreset {
            key: TextPresetKey::Body,
            style: TextStyle { size: 0.038, weight: 400, stroke: Some(0.0), align: "left".into(), width: 0.8, ..base.clone() },
            transform: at(0.0),
            animation: None,
        },
        TextPreset { key: TextPresetKey::Caption, style: subtitle_style(), transform: subtitle_transform(), animation: None },
        TextPreset {
            key: TextPresetKey::Label,
            style: TextStyle {
                size: 0.036,
                color: "#111111".into(),
                stroke: Some(0.0),
                shadow: Some(false),
                background: Some("#ffffff".into()),
                width: 0.7,
                ..base
            },
            transform: at(0.22),
            animation: animation("pop", "fade", 0.35),
        },
    ]
}

pub fn text_preset(key: TextPresetKey) -> TextPreset {
    text_presets().into_iter().find(|preset| preset.key == key).expect("预设齐全")
}

/// 由预设建一个空文字片段，时长 3 秒；字幕预设带 `subtitle` 标记，放进字幕轨
pub fn text_item(preset: TextPresetKey, start: f64) -> Item {
    let found = text_preset(preset);

    Item {
        key: new_key(),
        text: Some(String::new()),
        style: Some(found.style),
        transform: Some(found.transform),
        animation: found.animation,
        duration: Some(3.0),
        start: Some(start),
        subtitle: (preset == TextPresetKey::Caption).then_some(true),
        ..Default::default()
    }
}

/// 片头模板里的一段文字
#[derive(Clone, Debug, PartialEq)]
pub struct OpeningText {
    pub role: TextPresetKey,
    pub start: f64,
    pub duration: f64,
    pub style: TextStyle,
    pub transform: Transform,
    pub animation: TextAnimation,
}

/// 片头模板：一组错开入场、一起退场的文字，与主轨的片头转场
#[derive(Clone, Debug, PartialEq)]
pub struct Opening {
    pub key: &'static str,
    pub intro: Transition,
    pub texts: [OpeningText; 2],
}

pub fn openings() -> [Opening; 4] {
    let base = TextStyle { stroke: Some(0.0), ..default_text_style() };
    let styled = |font: &str, size: f64, weight: u16| TextStyle { font: font.into(), size, weight, ..base.clone() };
    let label = |style: TextStyle, background: &str| TextStyle {
        color: "#111111".into(),
        shadow: Some(false),
        background: Some(background.into()),
        ..style
    };
    let left = |style: TextStyle| TextStyle { align: "left".into(), ..style };
    let text = |role, (start, duration): (f64, f64), style, y: f64, (enter, out, seconds): (&str, &str, f64)| OpeningText {
        role,
        start,
        duration,
        style,
        transform: Transform { y, ..Transform::IDENTITY },
        animation: TextAnimation { enter: enter.into(), out: out.into(), duration: seconds },
    };
    let intro = |kind, duration| Transition { kind, duration };
    use TextPresetKey::{Subtitle, Title};

    [
        Opening {
            key: "cinema",
            intro: intro(TransitionKind::Black, 1.5),
            texts: [
                text(Title, (0.6, 3.4), styled("serif", 0.085, 700), -0.04, ("fade", "fade", 1.0)),
                text(Subtitle, (1.4, 2.6), styled("serif", 0.032, 400), 0.06, ("fade", "fade", 0.8)),
            ],
        },
        Opening {
            key: "impact",
            intro: intro(TransitionKind::White, 0.4),
            texts: [
                text(Title, (0.2, 2.3), TextStyle { line_height: 1.1, ..styled("sans", 0.1, 700) }, -0.02, ("pop", "zoom", 0.35)),
                text(Subtitle, (0.6, 1.9), label(styled("sans", 0.036, 700), "#ffffff"), 0.1, ("rise", "fade", 0.35)),
            ],
        },
        Opening {
            key: "typewriter",
            intro: intro(TransitionKind::Black, 0.6),
            texts: [
                text(Title, (0.4, 3.6), left(styled("mono", 0.05, 700)), 0.24, ("typewriter", "fade", 1.2)),
                text(Subtitle, (1.7, 2.3), left(styled("mono", 0.03, 400)), 0.32, ("typewriter", "fade", 0.9)),
            ],
        },
        Opening {
            key: "chapter",
            intro: intro(TransitionKind::Black, 0.8),
            texts: [
                text(Subtitle, (0.3, 3.2), label(styled("rounded", 0.032, 700), "#ffd84d"), -0.1, ("pop", "fade", 0.4)),
                text(Title, (0.6, 2.9), styled("rounded", 0.075, 700), 0.0, ("rise", "fade", 0.5)),
            ],
        },
    ]
}

/// 片段的文字样式
pub fn style_of(item: &Item) -> TextStyle {
    item.style.clone().unwrap_or_else(default_text_style)
}

/// 入场与出场动画在某一刻的效果：不透明度、纵向位移（画面高度的比例）、缩放与已显示的字数比例
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextMotion {
    pub opacity: f64,
    pub dy: f64,
    pub scale: f64,
    pub reveal: f64,
}

impl TextMotion {
    /// 没有动画或动画已经播放完
    pub const DONE: TextMotion = TextMotion { opacity: 1.0, dy: 0.0, scale: 1.0, reveal: 1.0 };
}

pub fn text_motion(item: &Item, local: f64, length: f64) -> TextMotion {
    let mut result = TextMotion::DONE;
    let Some(animation) = &item.animation else { return result };

    let duration = (if animation.duration != 0.0 { animation.duration } else { 0.4 }).min(length / 2.0).max(0.05);
    let ease = |value: f64| 1.0 - (1.0 - value).powi(3);
    let mut apply = |motion: &str, progress: f64, entering: bool| {
        let p = progress.clamp(0.0, 1.0);

        if motion == "none" || p >= 1.0 {
            return;
        }

        match motion {
            "fade" => result.opacity *= p,
            "rise" => {
                result.opacity *= p;
                result.dy += if entering { 1.0 } else { -1.0 } * (1.0 - ease(p)) * 0.04;
            }
            "zoom" => {
                result.opacity *= p;
                result.scale *= 0.6 + 0.4 * ease(p);
            }
            "pop" => {
                result.opacity *= (p * 3.0).min(1.0);
                result.scale *= if p < 0.7 { 0.5 + 0.62 * p / 0.7 } else { 1.12 - 0.12 * (p - 0.7) / 0.3 };
            }
            "typewriter" => {
                if entering {
                    result.reveal = p;
                } else {
                    result.opacity *= p;
                }
            }
            _ => {}
        }
    };

    apply(&animation.enter, local / duration, true);
    apply(&animation.out, (length - local) / duration, false);

    result
}

/// 画面里的文字层参数：动画的位移与缩放叠加到片段的画面参数上；`base` 为变换与不透明度
pub fn text_transform(item: &Item, base: (Transform, f64), local: f64, length: f64) -> (Transform, f64) {
    let motion = text_motion(item, local, length);

    (Transform { y: base.0.y + motion.dy, scale: base.0.scale * motion.scale, ..base.0 }, base.1 * motion.opacity)
}

/// 预览里文字片段的显示：`still` 为选中后暂停编辑，不播放入场与出场动画，文字完整显示；内容为空时显示半透明的占位文字
pub fn preview_text(item: &Item, placeholder: &str, still: bool) -> Item {
    let mut shown = item.clone();

    if still && item.animation.is_some() {
        shown.animation = None;
    }

    if item.text.as_deref().unwrap_or("").trim().is_empty() {
        shown.text = Some(placeholder.to_owned());
        shown.opacity = Some(item.opacity.unwrap_or(1.0) * 0.5);
    }

    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_and_fonts() {
        let presets = text_presets();

        assert_eq!(presets.iter().map(|preset| preset.key.as_str()).collect::<Vec<_>>(), ["title", "subtitle", "body", "caption", "label"]);
        assert_eq!(presets[2].style.align, "left");
        assert_eq!(presets[4].style.background.as_deref(), Some("#ffffff"));
        assert_eq!(FontKey::parse("serif"), FontKey::Serif);
        assert_eq!(FontKey::parse("x"), FontKey::Sans);

        let caption = text_item(TextPresetKey::Caption, 2.0);

        assert_eq!((caption.subtitle, caption.start, caption.duration), (Some(true), Some(2.0), Some(3.0)));
        assert_eq!(caption.transform.unwrap().y, 0.34);
    }

    #[test]
    fn motion_at_edges() {
        let item =
            Item { animation: Some(TextAnimation { enter: "fade".into(), out: "typewriter".into(), duration: 1.0 }), ..Default::default() };

        // 入场进行到一半，出场的 typewriter 按渐隐处理
        assert_eq!(text_motion(&item, 0.5, 10.0).opacity, 0.5);
        assert_eq!(text_motion(&item, 5.0, 10.0).opacity, 1.0);
        assert_eq!(text_motion(&item, 9.5, 10.0).opacity, 0.5);

        let typed =
            Item { animation: Some(TextAnimation { enter: "typewriter".into(), out: "none".into(), duration: 1.0 }), ..Default::default() };

        assert_eq!(text_motion(&typed, 0.25, 10.0).reveal, 0.25);
        assert_eq!(text_motion(&Item::default(), 1.0, 5.0), TextMotion { opacity: 1.0, dy: 0.0, scale: 1.0, reveal: 1.0 });
    }
}
