//! `shotpoet.com` 的 AI 标识，文案固定为中文；是否显示由使用处按 `Client::is_com` 判断

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use crate::theme::{Palette, Typography};

fn label(text: &'static str, p: Palette) -> Div {
    div()
        .flex_none()
        .rounded(px(8.))
        .px(px(6.))
        .py(px(2.))
        .bg(gpui_kit::rgba(0x000000cc))
        .t_caption_strong()
        .whitespace_nowrap()
        .text_color(p.on_image)
        .child(text)
}

/// 生成的素材
pub fn generated(p: Palette) -> Div {
    label("AI 生成", p)
}

/// 含有生成素材的成片
pub fn mixed(p: Palette) -> Div {
    label("含 AI 生成内容", p)
}

/// 输入框下方居中的助手标识
pub fn assistant(p: Palette) -> Div {
    div().h_flex().justify_center().flex_none().child(label("助手回复由 AI 生成", p))
}

/// 含有生成节点的画布
pub fn canvas(p: Palette) -> Div {
    label("生成节点由 AI 生成", p)
}
