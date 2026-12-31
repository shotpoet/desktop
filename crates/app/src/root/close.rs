//! 主窗口关闭和应用退出时，先检查主 Agent，再等待当前画布保存

use std::rc::{Rc, Weak};

use super::*;
use crate::ui::dialog::{self, Confirm};

#[derive(Clone, Copy)]
enum Target {
    Window(AnyWindowHandle),
    #[cfg(target_os = "macos")]
    Quit,
}

struct Active(WeakEntity<Root>);
impl Global for Active {}

type Prompt = Weak<dyn Fn(&mut Window, &mut App)>;

pub(super) struct Guard {
    prompt: Option<Prompt>,
    _keys: Subscription,
}

impl Guard {
    pub(super) fn new(window: &Window, cx: &mut Context<Root>) -> Self {
        let root = cx.weak_entity();
        cx.set_global(Active(root.clone()));
        let handle = window.window_handle();
        #[cfg(target_os = "macos")]
        crate::platform::terminate::attach(handle, cx);
        window.on_window_should_close(cx, move |_, cx| {
            root.update(cx, |root, cx| root.request_exit(Target::Window(handle), cx)).unwrap_or(true)
        });

        let root = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, cx| {
            if window.window_handle() == handle && root.upgrade().is_some_and(|root| root.read(cx).close_guard.confirming(cx)) {
                if event.keystroke.key == "escape" {
                    dialog::cancel(cx);
                }
                cx.stop_propagation();
            }
        });
        Self { prompt: None, _keys: keys }
    }

    fn confirming(&self, cx: &App) -> bool {
        self.prompt.as_ref().is_some_and(|prompt| dialog::current(cx).is_some_and(|active| prompt.ptr_eq(&Rc::downgrade(&active))))
    }
}

#[derive(Clone)]
pub(crate) struct NativeExit {
    target: Target,
    /// 保存队列和确认框都可能异步结束，整个过程暂停主工作区的自动发送
    agent: Option<(WeakEntity<AppStore>, Rc<()>)>,
}

impl Root {
    /// 客户端绘制的关闭按钮也要先保存工程、处理画布与待发送消息
    pub(crate) fn close_window(window: &mut Window, cx: &mut App) {
        let root = cx.try_global::<Active>().and_then(|active| active.0.upgrade());
        if root.is_some_and(|root| root.update(cx, |root, cx| root.request_exit(Target::Window(window.window_handle()), cx))) {
            window.remove_window();
        }
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn quit(cx: &mut App) {
        let root = cx.try_global::<Active>().and_then(|active| active.0.upgrade());
        if root.is_none_or(|root| root.update(cx, |root, cx| root.request_exit(Target::Quit, cx))) {
            crate::platform::terminate::quit(cx);
        }
    }

    /// 立即退出会丢失内容或中断保存，此时由 `request_exit` 等待保存或请用户确认
    #[cfg(target_os = "macos")]
    pub(crate) fn unsaved(&self, cx: &App) -> bool {
        if crate::studio::active(cx).is_some() {
            return true;
        }
        let (store, canvas) = self.close_targets(cx);
        let agent = store.is_some_and(|store| {
            let state = store.read(cx);
            state.client.has_session() && !state.client.workspace_gone() && (state.agent_sending() || state.unsent_agent(cx))
        });
        agent || canvas.is_some_and(|canvas| canvas.read(cx).unsaved(cx))
    }

    /// 主工作区与当前显示的画布，访客画布优先
    fn close_targets(&self, cx: &App) -> (Option<Entity<AppStore>>, Option<Entity<crate::canvas::Canvas>>) {
        let (store, canvas) = self.shell.as_ref().map_or((None, None), |shell| {
            let (store, canvas) = shell.read(cx).close_targets();
            (Some(store), canvas)
        });
        (store, self.guest.clone().or(canvas))
    }

    /// 只有可以直接关闭时才允许系统执行默认操作
    fn request_exit(&mut self, target: Target, cx: &mut Context<Self>) -> bool {
        if dialog::current(cx).is_some() || !crate::studio::leave(cx) {
            return false;
        }
        let (store, canvas) = self.close_targets(cx);
        if store.as_ref().is_some_and(|store| store.read(cx).acct.removing_devices) {
            return false;
        }
        let agent = store.and_then(|store| {
            let state = store.read(cx);
            (state.client.has_session() && !state.client.workspace_gone()).then(|| (store.downgrade(), state.agent_exit.clone()))
        });
        let exit = NativeExit { target, agent };
        if !exit.ready(cx) {
            return false;
        }
        if let Some(canvas) = canvas {
            canvas.update(cx, |canvas, cx| canvas.native_close(exit, cx));
            return false;
        }
        if !exit.unsent(cx) {
            return true;
        }

        let (title, ok) = exit.buttons();
        let on_ok: crate::ui::WindowCallback = Rc::new(move |_, cx| {
            if exit.ready(cx) {
                exit.clone().finish(cx);
            }
        });
        self.close_guard.prompt = Some(Rc::downgrade(&on_ok));
        dialog::confirm(cx, Confirm { title: title.into(), text: t("agentExit.warning").into(), ok: ok.into(), danger: true, on_ok });
        false
    }
}

impl NativeExit {
    pub(crate) fn ready(&self, cx: &mut App) -> bool {
        let Some((source, _)) = &self.agent else { return true };
        let Some(store) = source.upgrade() else { return false };
        let store = store.read(cx);
        if store.agent_sending() {
            toast::error(cx, t("agentExit.sending"));
            return false;
        }
        !store.acct.removing_devices && !store.client.workspace_gone() && store.client.has_session()
    }

    pub(crate) fn unsent(&self, cx: &App) -> bool {
        self.agent.as_ref().and_then(|(source, _)| source.upgrade()).is_some_and(|store| store.read(cx).unsent_agent(cx))
    }

    pub(crate) fn buttons(&self) -> (String, String) {
        match self.target {
            Target::Window(_) => (t("agentExit.closeTitle"), t("agentExit.close")),
            #[cfg(target_os = "macos")]
            Target::Quit => (t("agentExit.quitTitle"), t("agentExit.quit")),
        }
    }

    pub(crate) fn finish(self, cx: &mut App) {
        match self.target {
            Target::Window(handle) => {
                // 原生关窗回调结束后再移除窗口
                cx.spawn(async move |cx| {
                    let _ = handle.update(cx, |_, window, cx| {
                        if self.ready(cx) {
                            window.remove_window();
                        }
                    });
                })
                .detach();
            }
            #[cfg(target_os = "macos")]
            Target::Quit => crate::platform::terminate::quit(cx),
        }
    }
}
