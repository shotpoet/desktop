//! 画布返回、原生关窗和退出共用保存队列与草稿确认

use super::*;
use crate::root::NativeExit;

#[derive(Clone)]
pub(super) enum Destination {
    Back(Option<String>),
    SignIn,
    Native(NativeExit),
    RemoveDevices { sign_out: Rc<dyn Fn(&mut App)>, hold: Rc<()> },
}

type Prompt = std::rc::Weak<dyn Fn(&mut Window, &mut App)>;

pub(super) struct Guard {
    pending: Option<Destination>,
    prompt: Option<Prompt>,
    _keys: Subscription,
}

impl Guard {
    pub(super) fn new(window: &Window, cx: &mut Context<Canvas>) -> Self {
        let handle = window.window_handle();
        cx.on_release(|this, cx| {
            if this.close_guard.confirming(cx) {
                ui::dialog::cancel(cx);
            }
        })
        .detach();

        let canvas = cx.weak_entity();
        let keys = cx.intercept_keystrokes(move |event, window, app| {
            if window.window_handle() != handle {
                return;
            }
            let key = event.keystroke.key.as_str();
            let Some(canvas) = canvas.upgrade() else { return };
            let state = canvas.read(app);
            if state.close_guard.confirming(app) {
                if key == "escape" {
                    ui::dialog::cancel(app);
                    canvas.update(app, |this, _| this.cancel_close());
                }
                app.stop_propagation();
            } else if state.closing && key == "escape" {
                canvas.update(app, |this, _| this.cancel_close());
                app.stop_propagation();
            }
        });
        Self { pending: None, prompt: None, _keys: keys }
    }

    pub(super) fn confirming(&self, cx: &App) -> bool {
        self.prompt.as_ref().is_some_and(|prompt| ui::dialog::current(cx).is_some_and(|active| prompt.ptr_eq(&Rc::downgrade(&active))))
    }
}

impl Canvas {
    pub(crate) fn native_close(&mut self, exit: NativeExit, cx: &mut Context<Self>) {
        self.begin_exit(Destination::Native(exit), cx);
    }

    pub(crate) fn remove_devices(&mut self, sign_out: Rc<dyn Fn(&mut App)>, cx: &mut Context<Self>) {
        let store = self.store.read(cx);
        if self.guest || store.acct.removing_devices || store.client.workspace_gone() || !store.client.has_session() {
            return;
        }
        if store.agent_sending() {
            toast::error(cx, t("agentExit.sending"));
            return;
        }
        let hold = store.agent_exit.clone();
        self.begin_exit(Destination::RemoveDevices { sign_out, hold }, cx);
    }

    fn begin_exit(&mut self, destination: Destination, cx: &mut Context<Self>) {
        if self.closing || ui::dialog::current(cx).is_some() {
            return;
        }
        self.title.open_agent = None;
        self.request_close(destination, None, cx);
    }

    pub(super) fn cancel_close(&mut self) {
        self.closing = false;
        self.cut.closing = false;
        self.close_guard.pending = None;
        self.close_guard.prompt = None;
    }

    pub(super) fn after_save(&mut self, destination: Destination) {
        self.closing = true;
        self.close_guard.pending = Some(destination);
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        let agent = self.title.open_agent.take();
        if self.close_guard.confirming(cx) || (self.closing && self.cut.closing) {
            return;
        }
        if ui::dialog::current(cx).is_some() {
            self.cancel_close();
            return;
        }
        let destination = self.close_guard.pending.take().filter(|_| self.closing).unwrap_or(Destination::Back(agent));
        self.request_close(destination, None, cx);
    }

    pub(super) fn request_close(&mut self, destination: Destination, discard: Option<&str>, cx: &mut Context<Self>) {
        self.playback.clear(cx);
        self.cancel_close();
        if self.studio.active() {
            self.close_photo(false, cx);
            return;
        }
        if let Some(input) = self.rename_input().cloned() {
            self.after_save(destination);
            input.update(cx, |_, cx| cx.emit(InputEvent::Blur));
            let canvas = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = canvas.update(cx, |this, cx| {
                    if this.closing && this.rename_input().is_none() {
                        this.close(cx);
                    } else {
                        this.cancel_close();
                    }
                });
            });
            return;
        }
        self.flush_inspector(cx);
        if discard.is_none() {
            self.flush_director(cx);
        }
        self.save_viewport(cx);
        if self.wait_for_cut(&destination, cx) {
            return;
        }
        if self.busy
            || !self.writes.is_empty()
            || self.fetching
            || self.comment_saving()
            || self.assistant_saving()
            || self.library.saving()
            || self.transfer_saving()
        {
            self.after_save(destination);
            return;
        }
        let mut warning = self.leave_warning(cx);
        let (title, ok) = match &destination {
            Destination::Native(exit) => {
                if !exit.ready(cx) {
                    return;
                }
                if exit.unsent(cx) {
                    let message = t("agentExit.warning");
                    warning = Some(warning.map_or_else(|| message.clone(), |other| format!("{other}\n{message}")));
                }
                exit.buttons()
            }
            Destination::RemoveDevices { .. } => {
                let store = self.store.read(cx);
                if store.acct.removing_devices || store.client.workspace_gone() || !store.client.has_session() {
                    return;
                }
                if store.agent_sending() {
                    toast::error(cx, t("agentExit.sending"));
                    return;
                }
                (t("account.profile.removeAll"), t("agentExit.remove"))
            }
            _ => (t("canvas.composer.discard"), t("canvas.composer.discard")),
        };
        if let Some(warning) = warning
            && discard != Some(warning.as_str())
        {
            self.confirm_close(title, warning.clone(), ok, move |this, cx| this.request_close(destination.clone(), Some(&warning), cx), cx);
            return;
        }
        match destination {
            Destination::Back(agent) => cx.emit(CloseCanvas(agent)),
            Destination::SignIn => {
                if self.guest && self.sign_in && !self.denied {
                    cx.emit(SignInForCanvas);
                }
            }
            Destination::Native(exit) => exit.finish(cx),
            Destination::RemoveDevices { sign_out, hold } => {
                self.store.update(cx, |store, cx| store.remove_all_devices(move |cx| sign_out(cx), cx));
                drop(hold);
            }
        }
    }

    pub(super) fn confirm_close(
        &mut self,
        title: String,
        text: String,
        ok: String,
        accept: impl Fn(&mut Self, &mut Context<Self>) + Clone + 'static,
        cx: &mut Context<Self>,
    ) {
        let canvas = cx.weak_entity();
        let on_ok: ui::WindowCallback = Rc::new(move |_, cx| {
            let (canvas, accept) = (canvas.clone(), accept.clone());
            // 放开当前确认框的借用后，剪辑队列和画布草稿可以依次确认
            cx.defer(move |cx| {
                let _ = canvas.update(cx, |this, cx| {
                    if this.close_guard.prompt.take().is_some() {
                        accept(this, cx);
                    }
                });
            });
        });
        self.close_guard.prompt = Some(Rc::downgrade(&on_ok));
        ui::dialog::confirm(cx, ui::dialog::Confirm { title: title.into(), text: text.into(), ok: ok.into(), danger: true, on_ok });
    }
}
