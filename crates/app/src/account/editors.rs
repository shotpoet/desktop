//! 剪辑工具选择、程序位置和连接检查

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::parts::{panel, section_title};
use crate::{
    editors::{Settings, Tool, concat_binary},
    i18n::t,
    theme::{ThemeExt, Typography},
    ui::{button, segmented::segmented, toast},
};

pub(super) struct EditorsPanel {
    checking: bool,
    status: Option<Result<String, String>>,
    revision: usize,
}

impl EditorsPanel {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Settings>(|this, cx| {
            this.revision += 1;
            this.checking = false;
            this.status = None;
            cx.notify();
        })
        .detach();
        Self { checking: false, status: None, revision: 0 }
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        let settings = cx.global::<Settings>().clone();
        let revision = self.revision;
        self.checking = true;
        self.status = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { settings.check().await }).await;
            let _ = this.update(cx, |this, cx| {
                if revision == this.revision {
                    this.checking = false;
                    this.status = Some(match result {
                        Ok(Ok(message)) => Ok(message),
                        Ok(Err(error)) => Err(error.to_string()),
                        Err(_) => Err(t("editors.startFailed")),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn select_program(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |_, cx| {
                if concat_binary(&path).is_none() {
                    toast::error(cx, t("editors.noConcat"));
                    return;
                }
                let settings = Settings { concat: Some(path), ..cx.global::<Settings>().clone() };
                settings.apply(cx);
            });
        })
        .detach();
    }
}

impl Render for EditorsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let settings = cx.global::<Settings>().clone();
        let tool = settings.tool;
        let mut body = panel("editing-tools")
            .child(section_title(t("account.tabs.editors"), true, p))
            .child(div().mt(px(20.)).t_body_strong().child(t("editors.default")))
            .child(div().mt(px(8.)).t_caption().text_color(p.secondary).child(t("editors.scope")))
            .child(div().mt(px(16.)).child(segmented("editing-tool", Tool::options(), &tool, cx, |tool, _, cx| {
                Settings { tool, ..cx.global::<Settings>().clone() }.apply(cx);
            })))
            .child(div().mt(px(20.)).t_body().text_color(p.secondary).child(t(match tool {
                Tool::ShotPoet => "editors.builtinHint",
                Tool::Jianying => "editors.jianyingHint",
                Tool::Concat => "editors.concatHint",
            })));
        if tool == Tool::ShotPoet {
            return body;
        }
        if tool == Tool::Concat {
            let path = settings.concat.clone().or_else(|| settings.concat_program());
            body = body.child(div().mt(px(20.)).t_body_strong().child(t("editors.program"))).child(
                div()
                    .mt(px(8.))
                    .h_flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .t_caption()
                            .text_color(p.secondary)
                            .child(path.map_or_else(|| t("editors.auto"), |p| p.display().to_string())),
                    )
                    .when(settings.concat.is_some(), |row| {
                        row.child(button::outline("concat-auto", t("editors.auto")).small().on_click(|_, _, cx| {
                            Settings { concat: None, ..cx.global::<Settings>().clone() }.apply(cx);
                        }))
                    })
                    .child(
                        button::outline("concat-select", t("editors.choose"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.select_program(cx))),
                    ),
            );
        }
        let url = if tool == Tool::Concat {
            "https://github.com/jub0t/Concat/releases/latest"
        } else {
            "https://www.jianying.com/pc/features/open-platform/"
        };
        body.child(
            div()
                .mt(px(24.))
                .h_flex()
                .items_center()
                .gap_2()
                .child(
                    button::dark("editor-check", t(if self.checking { "editors.checking" } else { "editors.check" }))
                        .busy(self.checking)
                        .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                )
                .child(button::outline("editor-setup", t("editors.setup")).on_click(move |_, _, cx| cx.open_url(url))),
        )
        .children(self.status.as_ref().map(|status| {
            let (message, color) = match status {
                Ok(message) => (message, p.success),
                Err(message) => (message, p.warning),
            };
            div().mt(px(12.)).t_caption().text_color(color).child(message.clone())
        }))
    }
}
