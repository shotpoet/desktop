//! 对话框：`modal` 是居中的弹窗外壳（遮罩淡入，内容上移淡入，点击遮罩关闭，`leave` 播放消失动画），`confirm` 是确认框（宽 420）

use gpui_kit::base::StyledExt as _;
use gpui_kit::*;
use std::{cell::RefCell, rc::Rc, time::Duration};

use crate::i18n::t;
use crate::theme::{ThemeExt, Typography};
use crate::ui::motion::{self, cubic_out, ease_out, element_tween};
use crate::ui::{WindowCallback, button};

/// 在窗口中居中显示 `panel`，窗口较小时四周各留 16；点击遮罩时调用 `on_dismiss`
pub fn modal(
    _: &Window,
    p: crate::theme::Palette,
    panel: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    layer("modal", p.overlay_image, panel, on_dismiss)
}

/// 叠在另一个弹窗上的弹窗，遮罩为一半浓度
pub fn nested(
    _: &Window,
    p: crate::theme::Palette,
    panel: impl IntoElement,
    on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    layer("nested", p.overlay_image.opacity(0.5), panel, on_dismiss)
}

fn layer(id: &'static str, shade: Rgba, panel: impl IntoElement, on_dismiss: impl Fn(&mut Window, &mut App) + 'static) -> AnyElement {
    Layer { id, shade, panel: panel.into_any_element(), on_dismiss: Rc::new(on_dismiss) }.into_any_element()
}

/// 弹窗消失的时长
const LEAVE_MS: u64 = 180;

thread_local! {
    /// 正在显示的弹窗，按打开的先后排列，值为真时正在消失
    static OPEN: RefCell<Vec<WeakEntity<bool>>> = const { RefCell::new(Vec::new()) };
}

/// 最上面的弹窗淡出后执行 `then`，没有弹窗时直接执行；用于一定会关闭弹窗的操作
pub fn leave(window: &mut Window, cx: &mut App, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    match OPEN.with_borrow(|open| open.iter().rev().find_map(WeakEntity::upgrade)) {
        Some(leaving) => motion::leave(&leaving, LEAVE_MS, window, cx, then),
        None => window.defer(cx, then),
    }
}

/// 同 `leave`，淡出后在当前视图上执行 `then`
pub fn leave_in<V: 'static>(window: &mut Window, cx: &mut Context<V>, then: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static) {
    let view = cx.weak_entity();

    leave(window, cx, move |window, cx| {
        let _ = view.update(cx, |this, cx| then(this, window, cx));
    });
}

#[derive(IntoElement)]
struct Layer {
    id: &'static str,
    shade: Rgba,
    panel: AnyElement,
    on_dismiss: crate::ui::WindowCallback,
}

impl RenderOnce for Layer {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = window.viewport_size();
        let leaving = window.use_keyed_state((self.id, 0_usize), cx, |_, _| false);
        let gone = *leaving.read(cx);
        let shown = element_tween(window, cx, (self.id, 1_usize), if gone { 0. } else { 1. }, LEAVE_MS, ease_out);
        let on_dismiss = self.on_dismiss;

        OPEN.with_borrow_mut(|open| motion::enlist(open, &leaving));

        deferred(
            anchored().position(point(px(0.), px(0.))).anchor(Anchor::TopLeft).child(
                div()
                    .id("modal-backdrop")
                    .w(size.width)
                    .h(size.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(self.shade)
                    .occlude()
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| on_dismiss(window, cx))
                    .child(div().id("modal-panel").relative().occlude().child(self.panel).with_animation(
                        "modal-rise",
                        Animation::new(Duration::from_millis(320)).with_easing(cubic_out),
                        move |element, t| element.top(px(12. * (1. - t) + 6. * (1. - shown))),
                    ))
                    // 消失期间不再响应点击
                    .children(gone.then(|| div().absolute().top_0().left_0().size_full().occlude()))
                    .with_animation("modal-fade", Animation::new(Duration::from_millis(220)).with_easing(ease_out), move |element, t| {
                        element.opacity(t * shown)
                    }),
            ),
        )
        .with_priority(10)
    }
}

pub struct Confirm {
    pub title: SharedString,
    pub text: SharedString,
    pub ok: SharedString,
    pub danger: bool,
    pub on_ok: WindowCallback,
}

pub struct Confirms {
    current: Option<Confirm>,
    /// 显示确认框的窗口，只响应这个窗口的按键
    window: Option<AnyWindowHandle>,
    _keys: Subscription,
}

struct Host(Entity<Confirms>);

impl Global for Host {}

pub fn host(cx: &mut App) -> Entity<Confirms> {
    if let Some(host) = cx.try_global::<Host>() {
        return host.0.clone();
    }

    let keys = cx.intercept_keystrokes(|event, window, cx| {
        if event.keystroke.key != "escape" {
            return;
        }
        let Some(active) = current(cx) else { return };
        let host = host(cx);
        if host.read(cx).window != Some(window.window_handle()) {
            return;
        }
        cx.stop_propagation();
        leave(window, cx, move |_, cx| {
            if current(cx).is_some_and(|now| Rc::ptr_eq(&now, &active)) {
                cancel(cx);
            }
        });
    });
    let entity = cx.new(|_| Confirms { current: None, window: None, _keys: keys });
    cx.set_global(Host(entity.clone()));

    entity
}

pub fn current(cx: &App) -> Option<WindowCallback> {
    let host = cx.try_global::<Host>()?;
    Some(host.0.read(cx).current.as_ref()?.on_ok.clone())
}

pub fn cancel(cx: &mut App) {
    host(cx).update(cx, |confirms, cx| {
        confirms.current = None;
        cx.notify();
    });
}

/// 打开确认框：确认按钮在 `danger` 时为危险色，确认后调用 `on_ok` 并关闭
pub fn confirm(cx: &mut App, request: Confirm) {
    let host = host(cx);

    host.update(cx, |confirms, cx| {
        confirms.current = Some(request);
        cx.notify();
    });
}

impl Render for Confirms {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.window = Some(window.window_handle());
        let Some(request) = &self.current else { return div().into_any_element() };
        let p = cx.theme();
        let width = f32::from(window.viewport_size().width);
        let view = cx.weak_entity();
        let expected = request.on_ok.clone();
        let dismiss = move |cx: &mut App| {
            view.update(cx, |this, cx| {
                if !this.current.as_ref().is_some_and(|active| Rc::ptr_eq(&expected, &active.on_ok)) {
                    return None;
                }
                cx.notify();
                this.current.take()
            })
            .ok()
            .flatten()
        };
        let cancel = dismiss.clone();
        let accept = dismiss.clone();
        let ok_button = if request.danger {
            button::danger("confirm-ok", request.ok.clone()).wide()
        } else {
            button::dark("confirm-ok", request.ok.clone()).wide()
        };
        let panel = div()
            .w(px(420f32.min(width - 32.)))
            .p(px(24.))
            .rounded(px(24.))
            .bg(p.surface)
            .shadow(p.dialog())
            .text_color(p.primary)
            .child(div().t_heading().child(request.title.clone()))
            .child(div().mt(px(12.)).t_body().text_color(p.secondary).child(request.text.clone()))
            .child(
                div()
                    .mt(px(24.))
                    .h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button::outline("confirm-cancel", t("common.cancel")).wide().on_click(move |_, window, cx| {
                        let cancel = cancel.clone();
                        leave(window, cx, move |_, cx| {
                            cancel(cx);
                        });
                    }))
                    .child(ok_button.on_click(move |_, window, cx| {
                        let accept = accept.clone();
                        // 先结束确认框的实体更新，回调可以关闭或打开另一个确认框
                        leave(window, cx, move |window, cx| {
                            if let Some(request) = accept(cx) {
                                (request.on_ok)(window, cx);
                            }
                        });
                    })),
            );

        modal(window, p, panel, move |window, cx| {
            let dismiss = dismiss.clone();
            leave(window, cx, move |_, cx| {
                dismiss(cx);
            });
        })
        .into_any_element()
    }
}

/// 触发按钮下方的确认弹层内容：宽 288，标题、说明与取消、确认两个按钮；确认按钮为危险色，进行中时淡化
pub fn popover_confirm(
    p: crate::theme::Palette,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    ok: impl Into<SharedString>,
    pending: bool,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .w(px(288.))
        .p(px(16.))
        .rounded(px(20.))
        .bg(p.surface)
        .shadow(p.popover())
        .text_color(p.primary)
        .child(div().t_body_strong().child(title.into()))
        .child(div().mt(px(4.)).t_caption().text_color(p.secondary).child(text.into()))
        .child(
            div()
                .mt(px(16.))
                .h_flex()
                .justify_end()
                .gap(px(8.))
                .child(button::outline("popover-cancel", t("common.cancel")).on_click(move |_, window, cx| on_cancel(window, cx)))
                .child(button::danger("popover-ok", ok).busy(pending).on_click(move |_, window, cx| on_ok(window, cx))),
        )
}
