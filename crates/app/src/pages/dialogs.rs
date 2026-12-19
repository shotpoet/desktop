//! 确认框、项目设置与偏好对话框；对话框是独立的视图，关闭时发出 `DismissEvent`

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;

use super::widgets::{dialog, outline_button, solid_button};
use crate::i18n::t;
use crate::theme::{ThemeExt, Typography};

/// 确认框的结果：`true` 为确认
pub struct Confirmed(pub bool);

pub struct ConfirmDialog {
    title: String,
    text: String,
    ok: String,
    danger: bool,
    focus: FocusHandle,
}

impl EventEmitter<Confirmed> for ConfirmDialog {}

impl ConfirmDialog {
    pub fn new(title: String, text: String, ok: String, danger: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);

        Self { title, text, ok, danger, focus }
    }
}

impl Render for ConfirmDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let entity = cx.entity();

        let content = div()
            .id("confirm")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(Confirmed(false));
                }
            }))
            .v_flex()
            .child(div().t_title().child(self.title.clone()))
            .child(div().mt(px(12.)).t_body().text_color(p.secondary).child(self.text.clone()))
            .child(
                div()
                    .mt(px(32.))
                    .h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(outline_button("confirm-cancel", p, false, t("common.cancel")).on_click(cx.listener(|_, _, _, cx| cx.emit(Confirmed(false)))))
                    .child(solid_button("confirm-ok", p, if self.danger { p.warning } else { p.primary }, self.ok.clone()).on_click(cx.listener(|_, _, _, cx| cx.emit(Confirmed(true))))),
            );

        dialog(window, p, 420., 20., 32., move |_, cx| entity.update(cx, |_, cx| cx.emit(Confirmed(false))), content)
    }
}
