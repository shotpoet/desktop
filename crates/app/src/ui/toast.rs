//! 提示条：同一时间只显示一条，新提示替换旧提示；位于窗口底部、侧栏右侧内容区居中，
//! 至少显示 1.6 秒，较长的提示按每字 80ms 延长，最长 5 秒。服务端返回的英文提示经 `translate_server` 换成当前语言

use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::translate_server;
use crate::theme::{ThemeExt, Typography};
use crate::ui::icon;

pub struct Toasts {
    message: SharedString,
    success: bool,
    visible: bool,
    /// 每条提示加一，较早提示的计时到期时不隐藏新提示
    serial: u64,
    /// 提示条居中所在内容区距窗口左侧的宽度（侧栏宽度）
    inset: f32,
}

struct Host(Entity<Toasts>);

impl Global for Host {}

/// 提示条的宿主，由 `ui::overlays` 创建并显示
pub fn host(cx: &mut App) -> Entity<Toasts> {
    if let Some(host) = cx.try_global::<Host>() {
        return host.0.clone();
    }

    let entity = cx.new(|_| Toasts { message: SharedString::default(), success: true, visible: false, serial: 0, inset: 248. });
    cx.set_global(Host(entity.clone()));

    entity
}

/// 显示提示，`success` 为真时带勾选图标
pub fn show(cx: &mut App, text: impl AsRef<str>, success: bool) {
    let message = translate_server(text.as_ref());
    let host = host(cx);
    let duration = Duration::from_millis((message.chars().count() as u64 * 80).clamp(1600, 5000));
    let serial = host.update(cx, |toasts, cx| {
        toasts.serial += 1;
        toasts.message = message.into();
        toasts.success = success;
        toasts.visible = true;
        cx.notify();

        toasts.serial
    });

    cx.spawn(async move |cx| {
        cx.background_executor().timer(duration).await;
        let _ = host.update(cx, |toasts, cx| {
            if toasts.serial == serial {
                toasts.visible = false;
                cx.notify();
            }
        });
    })
    .detach();
}

pub fn error(cx: &mut App, text: impl AsRef<str>) {
    show(cx, text, false);
}

/// 侧栏展开或收起后，提示条随内容区居中
pub fn set_inset(cx: &mut App, inset: f32) {
    let host = host(cx);

    host.update(cx, |toasts, cx| {
        toasts.inset = inset;
        cx.notify();
    });
}

impl Render for Toasts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }

        let p = cx.theme();
        let size = window.viewport_size();
        let max = (f32::from(size.width) - self.inset - 32.).max(120.);
        let wrapped = self.message.chars().count() as f32 * 14. > max - 32.;

        div()
            .absolute()
            .left(px(self.inset))
            .bottom(px(16.))
            .w(size.width - px(self.inset))
            .flex()
            .justify_center()
            .child(
                div()
                    .max_w(px(max))
                    .min_h(px(40.))
                    .px(px(16.))
                    .py(px(10.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(if wrapped { 20. } else { 20. }))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .t_body()
                    .text_color(p.primary)
                    .when(self.success, |toast| toast.child(icon("check", 16, p.success)))
                    .child(self.message.clone())
                    .with_animation(
                        ("toast-fade", self.serial as usize),
                        Animation::new(std::time::Duration::from_millis(200)).with_easing(crate::ui::motion::ease_out),
                        |element, t| element.opacity(t),
                    ),
            )
            .into_any_element()
    }
}
