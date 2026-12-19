use std::sync::Arc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::button::*;
use gpui_kit::*;

use crate::workbench::Workbench;
use shotpoet_core::{
    api::{self, Account, Client},
    auth::Pending,
};

/// 登录与会话状态
enum Status {
    /// 正在读取本机保存的会话
    Loading,
    SignedOut,
    /// 已在系统浏览器里打开登录确认页，等待深链接带回交接码
    Waiting(Pending),
    SignedIn(Account),
    Failed(String),
}

pub struct Root {
    client: Arc<Client>,
    status: Status,
    workbench: Option<Entity<Workbench>>,
}

impl Root {
    pub fn new(_: &mut Window, cx: &mut Context<Self>) -> Self {
        let client = Arc::new(Client::new());
        let mut this = Self { client, status: Status::SignedOut, workbench: None };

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
                    Ok(Err(api::Error::Unauthorized)) | Err(_) => Status::SignedOut,
                    Ok(Err(error)) => Status::Failed(error.to_string()),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn sign_in(&mut self, cx: &mut Context<Self>) {
        let (pending, url) = Pending::begin();
        cx.open_url(url.as_str());
        self.status = Status::Waiting(pending);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.status = Status::SignedOut;
        cx.notify();
    }

    pub fn sign_out(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.status = Status::SignedOut;
        self.workbench = None;
        cx.notify();

        drop(shotpoet_core::spawn(async move { client.sign_out().await }));
    }

    /// 处理深链接：只接受属于进行中交接的 `shotpoet://auth`，其他链接忽略
    pub fn handle_link(&mut self, link: &str, cx: &mut Context<Self>) {
        let Status::Waiting(pending) = &self.status else { return };
        let Some(handoff) = pending.accept(link) else { return };

        let client = self.client.clone();
        let pending = pending.clone();

        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { client.exchange(&handoff).await }).await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(account)) => this.status = Status::SignedIn(account),
                    // 交接码无效或已过期：交接仍在进行，用户可重新确认
                    Ok(Err(api::Error::Expired)) => this.status = Status::Waiting(pending),
                    Ok(Err(error)) => this.status = Status::Failed(error.to_string()),
                    Err(error) => this.status = Status::Failed(error.to_string()),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Status::SignedIn(account) = &self.status {
            let workbench = match &self.workbench {
                Some(workbench) => workbench.clone(),
                None => {
                    let root = cx.entity().downgrade();
                    let sign_out = move |cx: &mut App| {
                        let _ = root.update(cx, |root, cx| root.sign_out(cx));
                    };
                    let created = cx.new(|cx| Workbench::new(self.client.clone(), account.clone(), sign_out, window, cx));
                    self.workbench = Some(created.clone());
                    created
                }
            };

            return div().size_full().child(workbench).into_any_element();
        }

        let body = match &self.status {
            Status::Loading => div().child("正在读取登录状态…").into_any_element(),
            Status::SignedOut => div()
                .v_flex()
                .gap_3()
                .items_center()
                .child(div().text_xl().child("ShotPoet"))
                .child(
                    Button::new("sign-in")
                        .primary()
                        .label("登录")
                        .on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))),
                )
                .into_any_element(),
            Status::Waiting(_) => div()
                .v_flex()
                .gap_3()
                .items_center()
                .child("请在浏览器中完成登录并确认")
                .child(Button::new("cancel").label("取消").on_click(cx.listener(|this, _, _, cx| this.cancel(cx))))
                .into_any_element(),
            Status::SignedIn(_) => unreachable!(),
            Status::Failed(message) => div()
                .v_flex()
                .gap_3()
                .items_center()
                .child(if message.is_empty() { "登录失败".to_string() } else { message.clone() })
                .child(Button::new("retry").primary().label("重新登录").on_click(cx.listener(|this, _, _, cx| this.sign_in(cx))))
                .into_any_element(),
        };

        div().size_full().flex().items_center().justify_center().child(body).into_any_element()
    }
}
