//! 根视图：登录页与登录后的框架，深浅色跟随系统

use std::sync::Arc;

use gpui_kit::*;
use shotpoet_core::{
    api::{self, Account, Client},
    auth::Pending,
};

use crate::login::{self, LoginAction, LoginState};
use crate::shell::Shell;
use crate::store::{AppStore, SessionExpired};
use crate::theme::{Theme, ThemeExt};

enum Status {
    /// 正在读取本机保存的会话
    Loading,
    SignedOut(LoginState),
    SignedIn(Account),
}

pub struct Root {
    client: Arc<Client>,
    status: Status,
    /// 进行中的交接：状态值用于核对深链接来自这一次登录
    pending: Option<Pending>,
    shell: Option<Entity<Shell>>,
}

impl Root {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = Arc::new(Client::new());
        let mut this = Self { client, status: Status::SignedOut(LoginState::Idle), pending: None, shell: None };

        cx.observe_window_appearance(window, |_, window, cx| {
            cx.set_global(Theme::of(window.appearance()));
            crate::theme::sync_components(cx);
            cx.notify();
        })
        .detach();

        // 记下窗口位置与大小，下次启动时恢复
        cx.observe_window_bounds(window, |_, window, cx| {
            let bounds = window.bounds();
            crate::workspace::layout::Layout::set_window(
                crate::workspace::layout::WindowRect {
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

    /// 用本机保存的会话读取账户，失效时回到未登录
    fn restore(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.account().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.status = match result {
                    Ok(Ok(account)) => Status::SignedIn(account),
                    Ok(Err(api::Error::Unauthorized)) | Err(_) => Status::SignedOut(LoginState::Idle),
                    Ok(Err(error)) => Status::SignedOut(LoginState::Failed(error.to_string())),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let (pending, url) = Pending::begin();
        cx.open_url(url.as_str());
        self.pending = Some(pending);
        self.status = Status::SignedOut(LoginState::Waiting { retry: false });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(login::RETRY_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if let Status::SignedOut(LoginState::Waiting { retry }) = &mut this.status {
                    *retry = true;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.pending = None;
        self.status = Status::SignedOut(LoginState::Idle);
        cx.notify();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.status = Status::SignedOut(LoginState::Idle);
        self.shell = None;
        cx.notify();

        drop(shotpoet_core::spawn(async move { client.sign_out().await }));
    }

    /// 处理深链接：只接受属于进行中交接的 `shotpoet://auth`，其他链接忽略
    pub fn handle_link(&mut self, link: &str, cx: &mut Context<Self>) {
        let Some(pending) = self.pending.clone() else { return };
        let Some(handoff) = pending.accept(link) else { return };
        let client = self.client.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.exchange(&handoff).await }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(account)) => {
                        this.pending = None;
                        this.status = Status::SignedIn(account);
                    }
                    // 交接码无效或已过期：交接仍在进行，用户可重新确认
                    Ok(Err(api::Error::Expired)) => {}
                    Ok(Err(error)) => {
                        this.pending = None;
                        this.status = Status::SignedOut(LoginState::Failed(error.to_string()));
                    }
                    Err(error) => this.status = Status::SignedOut(LoginState::Failed(error.to_string())),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 品牌色板跟随组件主题的深浅（系统外观变化与驱动命令 `appearance` 都会改组件主题）
        if gpui_kit::component::Theme::global(cx).is_dark() != cx.theme().dark {
            let appearance = if cx.theme().dark { WindowAppearance::Light } else { WindowAppearance::Dark };
            cx.set_global(Theme::of(appearance));
            crate::theme::sync_components(cx);
        }

        if let Status::SignedIn(account) = &self.status {
            let shell = match &self.shell {
                Some(shell) => shell.clone(),
                None => {
                    let root = cx.entity().downgrade();
                    let sign_out = move |cx: &mut App| {
                        let _ = root.update(cx, |root, cx| root.sign_out(cx));
                    };
                    let client = self.client.clone();
                    let account = account.clone();
                    let store = cx.new(|cx| AppStore::new(client, account, cx));
                    // 会话失效：回到登录页
                    cx.subscribe(&store, |this: &mut Root, _, _: &SessionExpired, cx| this.sign_out(cx)).detach();
                    let created = cx.new(|cx| Shell::new(store, sign_out, window, cx));
                    self.shell = Some(created.clone());
                    created
                }
            };

            return div().size_full().child(shell).into_any_element();
        }

        let p = cx.theme();

        match &self.status {
            Status::Loading => div().size_full().bg(p.background).into_any_element(),
            Status::SignedOut(state) => login::view(
                state,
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
