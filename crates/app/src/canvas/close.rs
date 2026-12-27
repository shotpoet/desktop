//! 画布返回、原生关窗和退出共用保存队列与草稿确认

use super::*;

#[derive(Clone)]
pub(super) enum Destination {
    Back(Option<String>),
    SignIn,
    Window(AnyWindowHandle),
    #[cfg(target_os = "macos")]
    Quit,
}

type Prompt = std::rc::Weak<dyn Fn(&mut Window, &mut App)>;

pub(super) struct Guard {
    pending: Option<Destination>,
    prompt: Option<Prompt>,
    _keys: Subscription,
}

#[cfg(target_os = "macos")]
struct Active(WeakEntity<Canvas>);

#[cfg(target_os = "macos")]
impl Global for Active {}

impl Guard {
    pub(super) fn new(window: &Window, cx: &mut Context<Canvas>) -> Self {
        let canvas = cx.weak_entity();
        #[cfg(target_os = "macos")]
        cx.set_global(Active(canvas.clone()));
        let handle = window.window_handle();
        window.on_window_should_close(cx, move |_, cx| {
            canvas.update(cx, |this, cx| this.native_close(Destination::Window(handle), cx)).is_err()
        });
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

    fn confirming(&self, cx: &App) -> bool {
        self.prompt.as_ref().is_some_and(|prompt| ui::dialog::current(cx).is_some_and(|active| prompt.ptr_eq(&Rc::downgrade(&active))))
    }
}

impl Canvas {
    #[cfg(target_os = "macos")]
    pub(crate) fn quit(cx: &mut App) {
        if let Some(canvas) = cx.try_global::<Active>().and_then(|active| active.0.upgrade()) {
            canvas.update(cx, |this, cx| this.native_close(Destination::Quit, cx));
        } else {
            cx.quit();
        }
    }

    fn native_close(&mut self, destination: Destination, cx: &mut Context<Self>) {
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
        self.save_viewport(cx);
        if self.wait_for_cut(&destination, cx) {
            return;
        }
        if self.busy || self.fetching || self.comment_saving() || self.assistant_saving() || self.library.saving() || self.transfer_saving()
        {
            self.after_save(destination);
            return;
        }
        if let Some(warning) = self.leave_warning(cx)
            && discard != Some(warning.as_str())
        {
            self.confirm_close(
                t("canvas.composer.discard"),
                warning.clone(),
                t("canvas.composer.discard"),
                move |this, cx| this.request_close(destination.clone(), Some(&warning), cx),
                cx,
            );
            return;
        }
        match destination {
            Destination::Back(agent) => cx.emit(CloseCanvas(agent)),
            Destination::SignIn => {
                if self.guest && self.sign_in && !self.denied {
                    cx.emit(SignInForCanvas);
                }
            }
            Destination::Window(handle) => {
                // 原生关窗回调结束后再移除窗口
                cx.spawn(async move |canvas, cx| {
                    if canvas.upgrade().is_some() {
                        let _ = handle.update(cx, |_, window, _| window.remove_window());
                    }
                })
                .detach();
            }
            #[cfg(target_os = "macos")]
            Destination::Quit => cx.quit(),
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
