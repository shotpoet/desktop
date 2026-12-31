//! 时间线的数据模型：轨道顺序即层级（靠前的轨道盖住靠后的），主轨上的片段首尾相接、没有空隙，其余轨道的片段按 `start` 自由放置；
//! 位置与尺寸一律用画面的相对值：中心为原点，`x`、`y` 以画面宽高为 1，与导出分辨率无关；关键帧的时间相对片段在时间线上的起点

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// 片段至少 0.5 秒
pub const MIN_LENGTH: f64 = 0.5;

/// 转场至多 2 秒
pub const MAX_TRANSITION: f64 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TrackKind {
    Video,
    Audio,
    Text,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
    pub rotation: f64,
    #[serde(default, rename = "flipX", skip_serializing_if = "Option::is_none")]
    pub flip_x: Option<bool>,
    #[serde(default, rename = "flipY", skip_serializing_if = "Option::is_none")]
    pub flip_y: Option<bool>,
}

impl Transform {
    pub const IDENTITY: Transform = Transform { x: 0.0, y: 0.0, scale: 1.0, rotation: 0.0, flip_x: None, flip_y: None };
}

/// 裁去的比例：四边各自占素材宽高的比例
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TransitionKind {
    Fade,
    Black,
    White,
    SlideLeft,
    SlideRight,
    SlideUp,
    SlideDown,
    WipeLeft,
    WipeRight,
    Circle,
    Zoom,
}

impl TransitionKind {
    /// 只改变明暗或不透明度、不改变形状的转场，片段开头与结尾按渐变处理
    pub fn dissolves(self) -> bool {
        matches!(self, TransitionKind::Fade | TransitionKind::Black | TransitionKind::White)
    }

    /// 片段开头的缩放与结尾的圆形反向播放：画面由放大收回，圆形向中心收拢
    pub fn reversed(self, entering: bool) -> bool {
        self == if entering { TransitionKind::Zoom } else { TransitionKind::Circle }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration: f64,
}

/// 调色：各项为 -1 到 1，0 为不调整；`filter` 为滤镜预设，`strength` 为滤镜强度（0 到 1）
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ColorAdjust {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brightness: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contrast: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saturation: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tint: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub highlights: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strength: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Ease {
    Linear,
    InOut,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Keyframe {
    pub t: f64,
    pub v: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ease: Option<Ease>,
}

/// 关键帧的参数：`x`、`y`、`scale`、`rotation`、`opacity`、`volume`；键保持字符串，未识别的参数原样保留
pub type Keyframes = BTreeMap<String, Vec<Keyframe>>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextStyle {
    pub font: String,
    /// 字号：画面高度的比例
    pub size: f64,
    pub weight: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    pub color: String,
    /// 描边宽度：字号的比例，0 为没有描边
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<f64>,
    #[serde(default, rename = "strokeColor", skip_serializing_if = "Option::is_none")]
    pub stroke_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<bool>,
    /// 背景条的颜色，为空时没有背景条
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    pub align: String,
    #[serde(rename = "lineHeight")]
    pub line_height: f64,
    /// 文字框宽度：画面宽度的比例，超出时换行
    pub width: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TextAnimation {
    #[serde(rename = "in")]
    pub enter: String,
    pub out: String,
    pub duration: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub key: String,
    /// 素材：`media` 为段落媒体，`upload` 为资源库文件的文件名，`shot` 为所属段落；文字片段没有素材
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<String>,
    /// 画布素材对应的节点、生成版本与输出序号
    #[serde(default, rename = "boardNode", skip_serializing_if = "Option::is_none")]
    pub board_node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<usize>,
    #[serde(default, rename = "outputIndex", skip_serializing_if = "Option::is_none")]
    pub output_index: Option<usize>,
    /// 非主轨片段在时间线上的起点
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<f64>,
    /// 视频与音频的入点与出点（秒，出点为 0 表示到文件末尾）
    #[serde(default, rename = "in", skip_serializing_if = "Option::is_none")]
    pub source_in: Option<f64>,
    #[serde(default, rename = "out", skip_serializing_if = "Option::is_none")]
    pub source_out: Option<f64>,
    /// 图片与文字的时长
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, rename = "fadeIn", skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<f64>,
    #[serde(default, rename = "fadeOut", skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<f64>,
    /// `contain` 完整显示，`cover` 铺满裁切
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transform: Option<Transform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop: Option<Crop>,
    /// 主轨上与下一个片段之间的转场
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    /// 叠加画面的入场与出场转场
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enter: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<ColorAdjust>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keyframes: Option<Keyframes>,
    /// 图片片段缓推缓拉的起止缩放倍数
    #[serde(default, rename = "zoomFrom", skip_serializing_if = "Option::is_none")]
    pub zoom_from: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<TextStyle>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub animation: Option<TextAnimation>,
    /// 字幕：属于字幕轨，可批量改样式
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<bool>,
    #[serde(default, rename = "aiGenerated", skip_serializing_if = "Option::is_none")]
    pub ai_generated: Option<bool>,
    /// 扩展效果
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fx: Option<crate::fx::Fx>,
    /// 未识别的字段原样保留
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

impl Item {
    pub fn zoom_range(&self) -> (f64, f64) {
        let factor = |zoom: Option<f64>| zoom.filter(|scale| *scale > 0.0).unwrap_or(1.0);
        (factor(self.zoom_from), factor(self.zoom))
    }

    /// 片段有素材（不是文字片段）
    pub fn has_source(&self) -> bool {
        self.media.is_some() || self.upload.is_some()
    }
}

/// 主轨另有片头转场 `intro` 与片尾转场 `outro`，跟随主轨的第一段与最后一段
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub key: String,
    pub kind: TrackKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muted: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hidden: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitles: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro: Option<Transition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outro: Option<Transition>,
    #[serde(default, deserialize_with = "nullable_items")]
    pub items: Vec<Item>,
}

fn nullable_items<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Vec<Item>, D::Error> {
    Ok(Option::<Vec<Item>>::deserialize(deserializer)?.unwrap_or_default())
}

impl Track {
    pub fn new(key: impl Into<String>, kind: TrackKind) -> Track {
        Track {
            key: key.into(),
            kind,
            main: None,
            muted: None,
            hidden: None,
            locked: None,
            subtitles: None,
            intro: None,
            outro: None,
            items: Vec::new(),
        }
    }

    pub fn is_main(&self) -> bool {
        self.main == Some(true)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timeline {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ratio: Option<String>,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

impl Timeline {
    pub fn main_track(&self) -> Option<&Track> {
        self.tracks.iter().find(|track| track.is_main())
    }

    /// 缺少主轨时补上一条空主轨，与保存的旧数据兼容
    pub fn normalized(mut self) -> Self {
        if self.main_track().is_none() {
            self.tracks.push(Track { main: Some(true), ..Track::new("main", TrackKind::Video) });
        }

        self
    }
}

/// 一个剪辑方案：`episode` 为所属集，合集方案为空；`revision` 是方案的版本，每次保存时间线或改名加一
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Edit {
    pub key: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub name: String,
    /// 方案首次保存的时间（Unix 毫秒）
    #[serde(default, rename = "createdAt", skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    #[serde(default)]
    pub timeline: Timeline,
    #[serde(default)]
    pub revision: Option<i64>,
}

/// 一次导出：`status` 为 `pending`、`running`、`done`、`failed`
#[derive(Clone, Debug, Deserialize)]
pub struct Export {
    pub key: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub edit: Option<String>,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub fps: Option<f64>,
    /// 成片在资源库里的文件名
    #[serde(default)]
    pub upload: Option<String>,
    /// 成片的下载文件名
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}
