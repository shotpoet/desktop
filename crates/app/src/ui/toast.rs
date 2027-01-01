//! 提示条：同一时间只显示一条，新提示替换旧提示；在内容区底部居中，避开画布控件与剪辑台，
//! 至少显示 1.6 秒，较长的提示按每字 80ms 延长，最长 5 秒。服务端返回的英文提示经 `translate_server` 换成当前语言

use std::time::Duration;

use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::i18n::translate_server;
use crate::theme::{ThemeExt, Typography};
use crate::ui::{
    icon,
    motion::{ease_out, element_tween},
};

/// 出现与消失的时长
const FADE_MS: u64 = 220;

pub struct Toasts {
    message: SharedString,
    success: bool,
    visible: bool,
    leaving: bool,
    /// 每条提示加一，较早提示的计时到期时不隐藏新提示
    serial: u64,
    /// 提示条可用区域距窗口各边的距离
    insets: Edges<f32>,
}

struct Host(Entity<Toasts>);

impl Global for Host {}

/// 提示条的宿主，由 `ui::overlays` 创建并显示
pub fn host(cx: &mut App) -> Entity<Toasts> {
    if let Some(host) = cx.try_global::<Host>() {
        return host.0.clone();
    }

    let entity = cx.new(|_| Toasts {
        message: SharedString::default(),
        success: true,
        visible: false,
        leaving: false,
        serial: 0,
        insets: margins(crate::workspace::layout::SIDEBAR_GAP + crate::workspace::layout::SIDEBAR_RAIL),
    });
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
        toasts.leaving = false;
        cx.notify();

        toasts.serial
    });

    cx.spawn(async move |cx| {
        cx.background_executor().timer(duration).await;
        host.update(cx, |toasts, cx| {
            if toasts.serial == serial {
                toasts.leaving = true;
                cx.notify();
            }
        });
        cx.background_executor().timer(Duration::from_millis(FADE_MS)).await;
        host.update(cx, |toasts, cx| {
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

fn margins(sidebar: f32) -> Edges<f32> {
    Edges { left: sidebar + 16., right: 16., top: 16., bottom: 16. }
}

/// 侧栏展开或收起后，提示条随内容区居中
pub fn set_inset(cx: &mut App, inset: f32) {
    set_margins(cx, margins(inset));
}

pub fn set_margins(cx: &mut App, insets: Edges<f32>) {
    let host = host(cx);
    if host.read(cx).insets == insets {
        return;
    }
    host.update(cx, |toasts, cx| {
        toasts.insets = insets;
        if toasts.visible {
            cx.notify();
        }
    });
}

impl Render for Toasts {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.visible {
            return div().into_any_element();
        }

        let p = cx.theme();
        let size = window.viewport_size();
        let width = f32::from(size.width);
        let mut max = (width - self.insets.left - self.insets.right).max(120.);
        let mut center = self.insets.left + max / 2.;
        let bottom = size.height - px(self.insets.bottom);
        // 剪辑台或缩略图上方高度不足时，长提示可以借用两侧面板的宽度
        if self.insets.bottom > 16. {
            let wrap = px(max - if self.success { 56. } else { 32. });
            let run = window.text_style().to_run(self.message.len());
            if let Ok(lines) = window.text_system().shape_text(self.message.clone(), px(14.), &[run], Some(wrap), None)
                && lines.iter().map(|line| f32::from(line.size(px(20.)).height)).sum::<f32>() + 20. > f32::from(bottom) - self.insets.top
            {
                max = width - 32.;
                center = width / 2.;
            }
        }
        let shown = element_tween(window, cx, "toast-shown", if self.leaving { 0. } else { 1. }, FADE_MS, ease_out);
        let toast = anchored().anchor(Anchor::BottomCenter).position(point(px(center), bottom)).snap_to_window_with_margin(px(16.)).child(
            div()
                .max_w(px(max))
                .min_h(px(40.))
                .px(px(16.))
                .py(px(10.))
                .h_flex()
                .items_center()
                .gap(px(8.))
                .rounded(px(12.))
                .bg(p.surface)
                .shadow(p.popover())
                .t_body()
                .text_color(p.primary)
                .when(self.success, |toast| toast.child(icon("check", 16, p.success)))
                .child(div().min_w_0().child(self.message.clone()))
                .with_animation(
                    ("toast-fade", self.serial as usize),
                    Animation::new(std::time::Duration::from_millis(FADE_MS)).with_easing(crate::ui::motion::cubic_out),
                    move |element, t| element.opacity(t * shown).top(px(8. * (1. - t))),
                ),
        );

        // 显示在弹窗与菜单之上
        deferred(toast).with_priority(30).into_any_element()
    }
}
