//! 画布的阶段：剧本、资产、故事板、剪辑，每个阶段是一个独立的视图；阶段卡片的外框与共用部件在本文件

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::images::{Images, Thumb};

pub mod assets;
pub mod editing;
pub mod script;
pub mod storyboard;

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

pub fn card(stage: Stage, title: String, body: impl IntoElement) -> impl IntoElement {
    div()
        .v_flex()
        .w_full()
        .max_w(px(stage.width()))
        .h_full()
        .rounded(px(14.))
        .border_1()
        .border_color(rgb(0xe4dfd3))
        .bg(rgb(0xffffff))
        .child(div().px_4().py_3().border_b_1().border_color(rgb(0xe4dfd3)).text_lg().child(title))
        .child(div().id(SharedString::from(format!("card-{}", stage.label_key()))).v_flex().flex_1().gap_4().p_4().overflow_y_scroll().child(body))
}

/// 预览图：读到前与读取失败时显示底色
pub fn thumb(images: &Images, path: Option<&str>, width: Pixels, height: Pixels) -> AnyElement {
    let frame = div().w(width).h(height).flex_none().rounded(px(8.)).overflow_hidden().bg(rgb(0xf1eee7));

    match path.and_then(|path| images.get(path)) {
        Some(Thumb::Ready(image)) => frame.child(img(ImageSource::Image(image)).w(width).h(height).object_fit(ObjectFit::Cover)).into_any_element(),
        _ => frame.into_any_element(),
    }
}

pub fn empty(text: &str) -> AnyElement {
    div().flex_1().flex().items_center().justify_center().opacity(0.5).child(text.to_owned()).into_any_element()
}

