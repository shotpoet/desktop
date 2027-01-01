//! 画布的阶段：剧本、资产、故事板、剪辑，每个阶段是一个独立的视图；阶段卡片的外框与共用部件在本文件

use crate::ui::wash::Wash as _;
use chrono::{DateTime, Local};
use gpui_kit::*;

use crate::i18n::local_short_time;
use crate::images::{Images, Thumb};
use crate::store::AppStore;
use crate::theme::Palette;

pub mod assets;
pub mod editing;
pub mod script;
pub mod storyboard;

fn pick(store: Entity<AppStore>, key: String, selected: bool, p: Palette) -> impl IntoElement {
    use gpui_kit::prelude::FluentBuilder as _;

    div()
        .id(SharedString::from(format!("pick-{key}")))
        .flex_none()
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .cursor_pointer()
        .wash(p.alpha1)
        .tooltip(crate::ui::tooltip::text(crate::i18n::t("agentSelection.pick")))
        .child(
            div()
                .size(px(16.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| el.bg(p.accent).child(crate::ui::icon("check", 12, p.inverse)))
                .when(!selected, |el| el.bg(p.surface).border_1().border_color(p.border_strong)),
        )
        .on_click(move |event, _, cx| {
            cx.stop_propagation();
            store.update(cx, |store, cx| store.toggle_selection(&key, event.modifiers().shift, cx));
        })
}

fn selection_ring(p: Palette) -> Vec<BoxShadow> {
    vec![BoxShadow { color: p.accent.into(), offset: point(px(0.), px(0.)), blur_radius: px(0.), spread_radius: px(2.), inset: true }]
}

/// 剧本与资产版本的本地时间
fn version_time(iso: &str) -> Option<String> {
    let local = DateTime::parse_from_rfc3339(iso).ok()?.with_timezone(&Local);
    Some(local_short_time(local))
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
    /// 定位剧本场次对应的故事板段落
    LocateShot(String),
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
