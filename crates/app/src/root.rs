//! 根视图：登录页与登录后的框架，深浅色跟随系统

mod canvas_link;
mod close;

use canvas_link::PendingLink;
pub(crate) use close::NativeExit;
use std::sync::Arc;

use gpui_kit::*;
use shotpoet_core::{
    api::{self, Account, Client},
    auth::Pending,
};

use crate::account::SwitchWorkspace;
use crate::i18n::t;
use crate::login::{self, LoginAction, LoginState};
use crate::pages::canvas_projects::link::{CanvasLink, LinkEntry};
use crate::shell::Shell;
use crate::store::{AppStore, SessionExpired};
use crate::theme::{Theme, ThemeExt, Typography};
use crate::ui::{button, toast};

enum Status {
    /// 正在读取本机保存的会话
    Loading,
    Switching {
        member: String,
        team: Option<String>,
        retry: bool,
    },
    SignedOut(LoginState),
    SignedIn(Account),
}

pub struct Root {
    client: Arc<Client>,
    status: Status,
    /// 进行中的交接：状态值用于核对深链接来自这一次登录
    pending: Option<Arc<Pending>>,
    shell: Option<Entity<Shell>>,
    link_entry: Entity<LinkEntry>,
    pending_link: Option<PendingLink>,
    guest: Option<Entity<crate::canvas::Canvas>>,
    unsaved_text: Option<UnsavedText>,
    close_guard: close::Guard,
}

/// 工作区失效时尚未保存的画布文字，切换完成后只向原账户展示，关闭弹窗即清空
struct UnsavedText {
    member: String,
    entries: Vec<crate::canvas::UnsavedEntry>,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<crate::studio::Workspace>(|_, cx| cx.notify()).detach();
        let client = Arc::new(Client::new());
        let link_entry = cx.new(|_| LinkEntry::new(client.site()));
        cx.subscribe_in(&link_entry, window, |this, _, link: &CanvasLink, window, cx| {
            this.enter_link(None, link.clone(), window, cx);
        })
        .detach();
        let mut this = Self {
            client,
            status: Status::SignedOut(LoginState::Idle),
            pending: None,
            shell: None,
            link_entry,
            pending_link: None,
            guest: None,
            unsaved_text: None,
            close_guard: close::Guard::new(window, cx),
        };

        cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(Theme::of(window.appearance()));
            crate::theme::sync_components(cx);
            cx.notify();
        })
        .detach();

        crate::platform::motion::follow(cx);
        cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                crate::platform::motion::follow(cx);
            }
        })
        .detach();

        // 记下窗口位置与大小，下次启动时恢复
        cx.observe_window_bounds(window, |_, window, cx| {
            let bounds = window.bounds();
            crate::workspace::layout::Layout::set_window(
                crate::workspace::layout::WindowRect {
                    display: window.display(cx).and_then(|display| display.uuid().ok()).map(|id| id.to_string()),
                    x: f32::from(bounds.origin.x),
                    y: f32::from(bounds.origin.y),
                    width: f32::from(bounds.size.width),
                    height: f32::from(bounds.size.height),
                },
                cx,
            );
        })
        .detach();

        if this.client.has_session() {
            this.status = Status::Loading;
            this.restore(cx);
        }

        this
    }

    /// 以当前会话重新读取账户，切换工作区失败时也按服务端的实际工作区重建界面
    fn restore(&mut self, cx: &mut Context<Self>) {
        let (team, forced, retry) = match &mut self.status {
            Status::Loading => (None, false, false),
            Status::Switching { team, retry, .. } => (team.clone(), team.is_none(), std::mem::take(retry)),
            _ => return,
        };
        let mut client = self.client.clone();
        let source = Arc::downgrade(&client);

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                // 切换请求可能已经生效，重试只读取当前会话
                let switched = match team.as_deref() {
                    Some(key) if !retry => client.switch_workspace(key).await,
                    _ => Ok(()),
                };
                let gone = matches!(switched, Err(api::Error::WorkspaceGone));
                if gone {
                    client = Arc::new(client.transfer_session());
                }
                let account = client.account().await?;
                let actual = account.workspace.as_ref().map_or("", |workspace| workspace.key.as_str());
                let mismatch = team.as_deref().is_some_and(|key| key != actual);

                Ok((client, account, mismatch, gone))
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                if !source.ptr_eq(&Arc::downgrade(&this.client)) || !matches!(this.status, Status::Loading | Status::Switching { .. }) {
                    return;
                }
                if let Status::Switching { retry, .. } = &mut this.status
                    && matches!(this.pending_link, Some(PendingLink::Open(CanvasLink::Project { team: Some(_), .. })))
                    && this.client.has_session()
                    && !this.client.workspace_gone()
                    && matches!(
                        result,
                        Ok(Err(api::Error::Network(_)
                            | api::Error::Decode(_)
                            | api::Error::RateLimited { .. }
                            | api::Error::Status { status: 408 | 500.., .. }))
                    )
                {
                    *retry = true;
                    cx.notify();
                    return;
                }
                this.status = match result {
                    Ok(Ok((client, account, _, _)))
                        if !client.has_session()
                            || client.workspace_gone()
                            || matches!(&this.status, Status::Switching { member, .. } if member != &account.email) =>
                    {
                        Status::SignedOut(LoginState::Idle)
                    }
                    Ok(Ok((client, account, mismatch, gone))) => {
                        this.client = client;
                        if forced || gone {
                            this.pending_link = None;
                            let workspace = account.workspace.as_ref().map_or_else(|| t("team.personal"), |team| team.name.clone());
                            toast::error(cx, crate::i18n::t_with("team.changed", &[("workspace", workspace)]));
                        } else if mismatch && !retry {
                            this.link_switch_failed(cx);
                        }
                        Status::SignedIn(account)
                    }
                    Ok(Err(api::Error::Unauthorized)) | Err(_) => Status::SignedOut(LoginState::Idle),
                    Ok(Err(error)) => Status::SignedOut(LoginState::Failed(error.to_string())),
                };
                if !matches!(this.status, Status::SignedIn(_)) {
                    this.pending_link = None;
                    this.client = Arc::new(this.client.disconnect());
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn switch_workspace(&mut self, source: Entity<AppStore>, team: &str, discard: bool, cx: &mut Context<Self>) {
        let store = source.read(cx);
        if !matches!(self.status, Status::SignedIn(_)) || !Arc::ptr_eq(&store.client, &self.client) {
            return;
        }

        if store.account.workspace.as_ref().map_or("", |workspace| workspace.key.as_str()) == team || self.client.workspace_gone() {
            return;
        }
        if crate::studio::active(cx).is_some()
            || self.guest.is_some()
            || store.workspace_busy()
            || self.shell.as_ref().is_some_and(|shell| shell.read(cx).canvas_busy(cx))
        {
            toast::error(cx, t("team.busy"));
            return;
        }

        if !discard && store.unsent_agent(cx) {
            if crate::ui::dialog::current(cx).is_some() {
                return;
            }
            let root = cx.weak_entity();
            let from = source.downgrade();
            let team = team.to_owned();
            let navigation = store.start.navigation;
            crate::account::confirm_agent_exit(
                &source,
                crate::ui::dialog::Confirm {
                    title: t("agentExit.switchTitle").into(),
                    text: "".into(),
                    ok: t("agentExit.switch").into(),
                    danger: true,
                    on_ok: std::rc::Rc::new(move |_, cx| {
                        let Some(store) = from.upgrade() else { return };
                        let _ = root.update(cx, |this, cx| {
                            if this.link_active(&store, navigation, cx) {
                                this.switch_workspace(store, &team, true, cx);
                            }
                        });
                    }),
                },
                cx,
            );
            return;
        }
        self.reload_workspace(source, Some(team.to_owned()), cx);
    }

    fn reload_workspace(&mut self, source: Entity<AppStore>, team: Option<String>, cx: &mut Context<Self>) {
        crate::studio::disconnect(cx);
        let store = source.read(cx);
        store.client.suspend_workspace();
        if let Some(local) = &store.local {
            local.saver.stop();
            local.tasks.stop();
        }
        self.pending_link = None;
        let member = store.account.email.clone();
        if team.is_none() {
            self.keep_unsaved_text(&member, cx);
        }
        self.status = Status::Switching { member, team, retry: false };
        self.shell = None;
        // 分享链接的权限独立于工作区。保留当前访客编辑，正常离开后再移交会话
        if self.guest.is_some() {
            cx.notify();
            return;
        }
        crate::ui::dialog::cancel(cx);
        self.resume_switch(cx);
    }

    fn keep_unsaved_text(&mut self, member: &str, cx: &mut Context<Self>) {
        let Some(canvas) = self.shell.as_ref().and_then(|shell| shell.read(cx).close_targets().1) else { return };
        let entries = canvas.update(cx, |canvas, cx| canvas.take_unsaved_text(cx));
        if !entries.is_empty() {
            self.unsaved_text.get_or_insert_with(|| UnsavedText { member: member.to_owned(), entries: Vec::new() }).entries.extend(entries);
        }
    }

    fn unsaved_text_dialog(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let text = self.unsaved_text.as_ref()?;
        let root = cx.weak_entity();
        let panel = crate::canvas::text_panel(
            text.entries.iter().map(|(label, text)| (*label, text.as_str())),
            t("canvasGuest.workspace"),
            |_, _, _| true,
            move |_, cx| {
                let _ = root.update(cx, |this, cx| {
                    this.unsaved_text = None;
                    cx.notify();
                });
            },
            window,
            cx.theme(),
        );
        // 点击遮罩不关闭，避免误触清空文字
        Some(crate::ui::dialog::modal(window, cx.theme(), panel, |_, _| {}))
    }

    fn resume_switch(&mut self, cx: &mut Context<Self>) {
        self.client = Arc::new(self.client.transfer_session());
        self.restore(cx);
        cx.notify();
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let (pending, url) = Pending::begin();
        let pending = Arc::new(pending);
        self.client = Arc::new(self.client.disconnect());
        self.shell = None;
        cx.open_url(url.as_str());
        self.pending = Some(pending.clone());
        self.status = Status::SignedOut(LoginState::Waiting { retry: false });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(login::RETRY_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.pending.as_ref().is_some_and(|active| Arc::ptr_eq(active, &pending))
                    && let Status::SignedOut(LoginState::Waiting { retry }) = &mut this.status
                {
                    *retry = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending_link = None;
        self.pending = None;
        self.status = Status::SignedOut(LoginState::Idle);
        cx.notify();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        crate::studio::disconnect(cx);
        crate::ui::dialog::cancel(cx);
        drop(shotpoet_core::spawn(self.client.sign_out()));
        self.client = Arc::new(self.client.disconnect());
        self.guest = None;
        self.unsaved_text = None;
        self.pending = None;
        self.pending_link = None;
        self.status = Status::SignedOut(LoginState::Idle);
        self.shell = None;
        cx.notify();
    }

    /// 处理深链接：只接受属于进行中交接的 `shotpoet://auth`，其他链接忽略
    pub fn handle_link(&mut self, link: &str, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.clone() else { return };
        let Some(handoff) = pending.accept(link) else { return };
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.exchange(&handoff).await }).await;
            let _ = this.update(cx, |this, cx| {
                if !this.pending.as_ref().is_some_and(|active| Arc::ptr_eq(active, &pending)) {
                    return;
                }
                match result.map(|result| result.and_then(|login| this.client.activate(login))) {
                    Ok(Ok((client, account))) => {
                        this.pending = None;
                        this.client = Arc::new(client);
                        this.status = Status::SignedIn(account);
                    }
                    // 交接码无效或已过期：交接仍在进行，用户可重新确认
                    Ok(Err(api::Error::Expired)) => {}
                    Ok(Err(error)) => {
                        this.pending = None;
                        this.status = Status::SignedOut(LoginState::Failed(error.to_string()));
                    }
                    Err(error) => {
                        this.pending = None;
                        this.status = Status::SignedOut(LoginState::Failed(error.to_string()));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 组件外观变化时以当前用户的主题选择为准，剪辑台浮层打开期间组件用剪辑台色板
        let dark = gpui_kit::component::Theme::global(cx).is_dark();
        if dark != cx.theme().dark && !crate::theme::studio() {
            let appearance = if dark { WindowAppearance::Dark } else { WindowAppearance::Light };
            cx.set_global(Theme::of(appearance));
            crate::theme::sync_components(cx);
        }

        let editor = crate::studio::active(cx);
        if editor.is_some() {
            crate::workspace::chrome::place_lights(crate::workspace::chrome::STUDIO_LIGHTS, window);
        } else if let Some(canvas) = &self.guest {
            let lights = canvas.update(cx, |canvas, _| canvas.lights(window));
            crate::workspace::chrome::place_lights(lights, window);
        } else if !matches!(self.status, Status::SignedIn(_)) {
            crate::workspace::chrome::place_lights(crate::workspace::chrome::lights_at(1.), window);
        }
        if let Some(editor) = editor {
            return div()
                .relative()
                .size_full()
                .font_family(crate::theme::FONT)
                .child(crate::theme::scoped(crate::theme::Palette::STUDIO, editor))
                .child(crate::ui::overlays(cx))
                .into_any_element();
        }

        if let Some(view) = &self.guest {
            return div()
                .relative()
                .size_full()
                .font_family(crate::theme::FONT)
                .child(view.clone())
                .child(crate::ui::overlays(cx))
                .into_any_element();
        }

        if let Status::SignedIn(account) = &self.status {
            self.unsaved_text.take_if(|text| text.member != account.email);
            let shell = match &self.shell {
                Some(shell) => shell.clone(),
                None => {
                    let root = cx.entity().downgrade();
                    let source = Arc::downgrade(&self.client);
                    let sign_out = move |cx: &mut App| {
                        let _ = root.update(cx, |root, cx| {
                            if source.ptr_eq(&Arc::downgrade(&root.client)) {
                                root.sign_out(cx);
                            }
                        });
                    };
                    let client = self.client.clone();
                    let account = account.clone();
                    let store = cx.new(|cx| AppStore::new(client, account, cx));
                    // 会话失效：回到登录页
                    cx.subscribe(&store, |this, source, _: &SessionExpired, cx| {
                        if Arc::ptr_eq(&source.read(cx).client, &this.client) {
                            this.sign_out(cx);
                        }
                    })
                    .detach();
                    cx.subscribe(&store, |this, source, event: &SwitchWorkspace, cx| this.switch_workspace(source, &event.0, false, cx))
                        .detach();
                    cx.subscribe(&store, |this, source, _: &crate::store::WorkspaceGone, cx| {
                        let store = source.read(cx);
                        if matches!(this.status, Status::SignedIn(_)) && Arc::ptr_eq(&store.client, &this.client) {
                            this.reload_workspace(source, None, cx);
                        }
                    })
                    .detach();
                    cx.subscribe_in(&store, window, |this, source, entry: &CanvasLink, window, cx| {
                        this.enter_link(Some(source.clone()), entry.clone(), window, cx);
                    })
                    .detach();
                    if let Some(link) = self.pending_link.take() {
                        self.resume_link(&store, link, cx);
                    }
                    let created = cx.new(|cx| Shell::new(store, sign_out, window, cx));
                    self.shell = Some(created.clone());
                    created
                }
            };

            return div()
                .size_full()
                .font_family(crate::theme::FONT)
                .child(shell)
                .children(self.unsaved_text_dialog(window, cx))
                .into_any_element();
        }

        let p = cx.theme();

        match &self.status {
            Status::Loading => div().size_full().bg(p.background).into_any_element(),
            Status::Switching { retry, .. } => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(16.))
                .bg(p.background)
                .t_body()
                .text_color(p.secondary)
                .child(t(if *retry { "account.loadFailed" } else { "team.switching" }))
                .children(retry.then(|| {
                    button::dark("retry-workspace-session", t("common.retry")).on_click(cx.listener(|this, _, _, cx| {
                        if matches!(this.status, Status::Switching { retry: true, .. }) {
                            this.restore(cx);
                            cx.notify();
                        }
                    }))
                }))
                .into_any_element(),
            Status::SignedOut(state) => login::view(
                state,
                self.link_entry.clone(),
                |this: &mut Root, action, cx| match action {
                    LoginAction::SignIn => this.sign_in(cx),
                    LoginAction::Cancel => this.cancel(cx),
                },
                cx,
            )
            .into_any_element(),
            Status::SignedIn(_) => unreachable!(),
        }
    }
}
