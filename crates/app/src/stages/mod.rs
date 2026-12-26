//! 画布的阶段：剧本、资产、故事板、剪辑，每个阶段是一个独立的视图；阶段卡片的外框与共用部件在本文件

use chrono::{DateTime, Datelike, Local};
use gpui_kit::*;

use crate::i18n::{Language, language};
use crate::images::{Images, Thumb};

pub mod assets;
pub mod editing;
pub mod script;
pub mod storyboard;

/// 剧本与资产版本的本地时间，月日与时分按界面语言排列
fn version_time(iso: &str) -> Option<String> {
    let local = DateTime::parse_from_rfc3339(iso).ok()?.with_timezone(&Local);

    Some(match language() {
        Language::ZhCn | Language::ZhTw | Language::Ja => local.format("%-m月%-d日 %H:%M").to_string(),
        Language::En => local.format("%b %-d, %I:%M %p").to_string(),
        Language::Es => {
            const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];

            format!("{} {}, {}", local.day(), MONTHS[local.month0() as usize], local.format("%H:%M"))
        }
    })
}

/// 画布的阶段
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Script,
    Assets,
    Storyboard,
    Editing,
}

impl Stage {
    pub const ALL: [Stage; 4] = [Stage::Script, Stage::Assets, Stage::Storyboard, Stage::Editing];

    /// 语言包里的阶段名称键
    pub fn label_key(self) -> &'static str {
        match self {
            Stage::Script => "agent.workspace.script",
            Stage::Assets => "agent.workspace.assets",
            Stage::Storyboard => "agent.workspace.storyboard",
            Stage::Editing => "agent.workspace.editing",
        }
    }

    /// 阶段图标
    pub fn icon(self) -> &'static str {
        match self {
            Stage::Script => "agent-script",
            Stage::Assets => "agent-assets",
            Stage::Storyboard => "agent-storyboard",
            Stage::Editing => "agent-editing",
        }
    }

    /// 阶段卡片的宽度：剧本 640，其余 1080
    pub fn width(self) -> f32 {
        match self {
            Stage::Script => 640.,
            _ => 1080.,
        }
    }
}

/// 阶段视图向工作台发出的事件：各阶段视图实现 `EventEmitter<StageEvent>`，工作台订阅并处理
#[derive(Clone, Debug, PartialEq)]
pub enum StageEvent {
    /// 打开导出中心
    OpenExportCenter,
    /// 打开资产详情窗：资产标识、先显示的版本、是否直接展开 AI Edit
    OpenAsset { key: String, version: Option<i64>, edit: bool },
}

impl EventEmitter<StageEvent> for script::ScriptStage {}
impl EventEmitter<StageEvent> for assets::AssetsStage {}
impl EventEmitter<StageEvent> for storyboard::StoryboardStage {}
impl EventEmitter<StageEvent> for editing::EditingStage {}

/// 预览图：读到前与读取失败时显示底色
pub fn thumb(images: &Images, path: Option<&str>, width: Pixels, height: Pixels) -> AnyElement {
    let frame = div().w(width).h(height).flex_none().rounded(px(8.)).overflow_hidden().bg(rgb(0xf1eee7));

    match path.and_then(|path| images.get(path)) {
        Some(Thumb::Ready(image)) => {
            frame.child(img(ImageSource::Image(image)).w(width).h(height).object_fit(ObjectFit::Cover)).into_any_element()
        }
        _ => frame.into_any_element(),
    }
}
