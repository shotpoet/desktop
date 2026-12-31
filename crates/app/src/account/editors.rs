//! 剪辑工具选择

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use super::parts::{panel, section_title};
use crate::{
    editors::{Settings, Tool},
    i18n::t,
    theme::{ThemeExt, Typography},
    ui::{button, segmented::segmented},
};

pub(super) struct EditorsPanel;

impl EditorsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Settings>(|_, cx| cx.notify()).detach();
        Self
    }
}

impl Render for EditorsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let tool = cx.global::<Settings>().tool;
        let body = panel("editing-tools")
            .child(section_title(t("account.tabs.editors"), true, p))
            .child(div().mt(px(20.)).t_body_strong().child(t("editors.default")))
            .child(div().mt(px(8.)).t_caption().text_color(p.secondary).child(t("editors.scope")))
            .child(div().mt(px(16.)).child(segmented("editing-tool", Tool::options(), &tool, cx, |tool, _, cx| {
                Settings { tool }.apply(cx);
            })));
        match tool {
            Tool::ShotPoet => body.child(div().mt(px(20.)).t_body().text_color(p.secondary).child(t("editors.builtinHint"))),
            Tool::Jianying => body.child(div().mt(px(20.)).t_body().text_color(p.secondary).child(t("editors.jianyingHint"))).child(
                div().mt(px(24.)).h_flex().child(
                    button::outline("editor-setup", t("editors.setup"))
                        .on_click(|_, _, cx| cx.open_url("https://www.jianying.com/pc/features/open-platform/")),
                ),
            ),
        }
    }
}
