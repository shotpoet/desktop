//! 登录页：在系统浏览器里打开网站的登录确认页，登录并确认后经深链接回到客户端

use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::{t, translate_server};
use crate::theme::{ThemeExt, Typography};
use crate::ui::{TRAFFIC_LIGHTS, icon};

/// 登录页的状态，由根视图持有
pub enum LoginState {
    Idle,
    /// 已在浏览器里打开确认页；`retry` 为真时可以重新打开或取消
    Waiting {
        retry: bool,
    },
    Failed(String),
}

pub enum LoginAction {
    SignIn,
    Cancel,
}

/// 打开浏览器后过多久提供「重新打开浏览器」与「取消」
pub const RETRY_DELAY: Duration = Duration::from_secs(30);

pub fn view<V: 'static>(
    state: &LoginState,
    link: Entity<crate::pages::canvas_projects::link::LinkEntry>,
    on_action: impl Fn(&mut V, LoginAction, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> impl IntoElement {
    let p = cx.theme();
    let waiting = matches!(state, LoginState::Waiting { .. });
    let retry = matches!(state, LoginState::Waiting { retry: true });
    let error = match state {
        LoginState::Failed(message) if !message.is_empty() => Some(translate_server(message)),
        LoginState::Failed(_) => Some(t("desktop.login.failed")),
        _ => None,
    };

    let sign_in = {
        let on_action = on_action.clone();
        cx.listener(move |this, _: &ClickEvent, _, cx| on_action(this, LoginAction::SignIn, cx))
    };
    let cancel = cx.listener(move |this, _: &ClickEvent, _, cx| on_action(this, LoginAction::Cancel, cx));

    div()
        .v_flex()
        .size_full()
        .bg(p.background)
        .text_color(p.primary)
        .child(div().h(px(52.)).w_full().flex_none().pl(px(12. + TRAFFIC_LIGHTS)).window_control_area(WindowControlArea::Drag))
        .child(
            div()
                .v_flex()
                .flex_1()
                .items_center()
                .justify_center()
                .px(px(24.))
                .pb(px(80.))
                .text_center()
                .child(icon("logo", 48, p.primary).size(px(56.)))
                .child(div().mt(px(24.)).t_headline().child(t("desktop.login.title")))
                .child(div().mt(px(12.)).max_w(px(360.)).t_body().text_color(p.secondary).child(t(if waiting {
                    "desktop.login.waiting"
                } else {
                    "desktop.login.text"
                })))
                .when_some(error, |column, message| {
                    column.child(div().mt(px(16.)).max_w(px(360.)).t_caption().text_color(p.warning).child(message))
                })
                .child(
                    div()
                        .mt(px(32.))
                        .h_flex()
                        .gap(px(8.))
                        .items_center()
                        .when(waiting && !retry, |row| row.invisible())
                        .child(
                            div()
                                .id("login-browser")
                                .h(px(40.))
                                .px(px(24.))
                                .flex()
                                .items_center()
                                .rounded(px(12.))
                                .bg(p.primary)
                                .text_color(p.inverse)
                                .t_body_strong()
                                .cursor_pointer()
                                .hover(|style| style.opacity(0.88))
                                .active(|style| style.opacity(0.8))
                                .child(t(if waiting { "desktop.login.reopen" } else { "desktop.login.browser" }))
                                .on_click(sign_in),
                        )
                        .when(waiting, |row| {
                            row.child(
                                div()
                                    .id("login-cancel")
                                    .h(px(40.))
                                    .px(px(20.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(12.))
                                    .text_color(p.secondary)
                                    .t_body()
                                    .cursor_pointer()
                                    .hover(|style| style.bg(p.surface_hover).text_color(p.primary))
                                    .child(t("common.cancel"))
                                    .on_click(cancel),
                            )
                        }),
                )
                .when(!waiting, |body| body.child(div().mt(px(12.)).child(link))),
        )
}
