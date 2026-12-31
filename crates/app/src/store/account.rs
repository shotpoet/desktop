//! 存储的「account」部分：账户资料、积分用量、账单、邀请、MCP、本地文件夹、自带渠道与更新提示的状态与云端动作，写成 `impl AppStore` 的方法

use std::{collections::BTreeMap, future::Future, path::PathBuf};

use shotpoet_core::{
    agent::CreditSummary,
    api::{
        account::{Device, Profile, ProfileChange},
        billing::{CreditLots, LogFilter, LogPage, OrderPage},
        channels::{Channel, ChannelInput, OwnModel, OwnModelInput, Provider},
        mcp::{AuthorizedApp, CreatedToken, Grant, Limits},
        models::{Availability, Model},
        referral::Referral,
        site::SupportLinks,
        teams::Member,
    },
    credentials::{Entry, Params},
    update::{Outcome, Release, Updater},
};
use shotpoet_runner::runner::{ChannelParams, Runner};

use super::*;
use crate::i18n::{t, t_with, translate_server};
use crate::ui::toast;

/// 一块数据的读取状态
#[derive(Clone, Default)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed,
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(value) => Some(value),
            _ => None,
        }
    }

    pub fn failed(&self) -> bool {
        matches!(self, Load::Failed)
    }
}

/// 账户区域的状态
#[derive(Default)]
pub struct AccountState {
    pub changing_team: bool,
    pub removing_devices: bool,
    pub profile: Option<Profile>,
    agent_released: Option<bool>,
    checking_release: bool,
    agent_check: Option<std::time::Instant>,
    pub avatar: Option<std::sync::Arc<Image>>,
    avatar_path: String,
    pub support: Option<SupportLinks>,
    pub update: Option<Release>,
    pub models: Vec<Model>,
    pub(crate) models_loaded_at: i64,
    pub(crate) models_loading: bool,
    pub(super) choices: super::choices::Choices,
    availability: Option<Availability>,
    pub lots: Load<CreditLots>,
    pub logs: Load<LogPage>,
    pub orders: Load<OrderPage>,
    billing_epoch: u64,
    logs_request: u64,
    pub referral: Load<Referral>,
    pub devices: Load<Vec<Device>>,
    mcp_request: u64,
    pub tokens: Load<Vec<Grant>>,
    pub apps: Load<Vec<AuthorizedApp>>,
    pub channels: Load<Vec<Channel>>,
    pub providers: Load<Vec<Provider>>,
    pub own_models: Load<Vec<OwnModel>>,
    /// 本机已保存凭证的渠道
    pub saved: BTreeMap<String, Entry>,
    /// 系统钥匙串是否可用
    pub secure: bool,
    pub recent_roots: Vec<PathBuf>,
    pub project_credits: Load<CreditSummary>,
    /// 更换本地文件夹被拒绝：有本地任务在执行
    pub folder_busy: bool,
    pub choosing: bool,
    pub folder_error: Option<String>,
    profile_request: u64,
    workspace_revision: u64,
}

/// 服务端的错误原因，换成当前语言
pub fn message(error: &Error) -> String {
    translate_server(&error.to_string())
}

type Reply<T> = Result<T, String>;

impl AppStore {
    /// 在运行时里执行 `future`，完成后回到界面线程调用 `done`
    fn task<T, F>(
        &mut self,
        cx: &mut Context<Self>,
        future: F,
        done: impl FnOnce(&mut Self, Result<T, Error>, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T, Error>> + Send + 'static,
    {
        cx.spawn(async move |this, cx| {
            if let Ok(result) = shotpoet_core::spawn(future).await {
                let _ = this.update(cx, |this, cx| done(this, result, cx));
            }
        })
        .detach();
    }

    /// 启动时读取账户资料、帮助链接、模型目录与新版本
    pub fn start_account(&mut self, cx: &mut Context<Self>) {
        self.load_agent_release(cx);
        self.load_profile(cx);
        self.load_models(cx);
        self.check_update(cx);
        self.watch_availability(cx);

        let client = self.client.clone();
        self.task(cx, async move { client.support_links().await }, |this, result, cx| {
            if let Ok(links) = result {
                this.acct.support = Some(links);
                cx.notify();
            }
        });
    }

    /// 团队工作区也使用登录成员的授权。公开项尚未返回时，已有授权立即生效
    pub(crate) fn agent_access(&self) -> Option<bool> {
        if self.client.is_canvas_guest() || !self.client.has_session() || self.client.workspace_gone() {
            return Some(false);
        }
        if self.account.features.iter().any(|key| key == "agent") {
            return Some(true);
        }
        self.acct.agent_released
    }

    pub(crate) fn agent_available(&self) -> bool {
        self.agent_access() == Some(true)
    }

    /// 项目和会话不存在时也返回 404，短时间内只复核一次授权
    pub(crate) fn recheck_agent_access(&mut self, cx: &mut Context<Self>) {
        if !self.agent_available() || self.acct.agent_check.is_some_and(|time| time.elapsed() < Duration::from_secs(30)) {
            return;
        }
        self.acct.agent_check = Some(std::time::Instant::now());
        self.load_agent_release(cx);
        self.load_profile(cx);
    }

    fn load_agent_release(&mut self, cx: &mut Context<Self>) {
        if self.acct.checking_release || self.client.is_canvas_guest() {
            return;
        }
        self.acct.checking_release = true;
        let client = self.client.clone();
        self.task(cx, async move { client.released_features().await }, |this, result, cx| {
            let enabled = this.agent_available();
            this.acct.checking_release = false;
            this.acct.agent_released = Some(result.is_ok_and(|features| features.iter().any(|key| key == "agent")));
            this.agent_access_changed(enabled, cx);
            cx.notify();
        });
    }

    fn agent_access_changed(&mut self, was_enabled: bool, cx: &mut Context<Self>) {
        if self.agent_available() == was_enabled {
            return;
        }
        if was_enabled {
            self.start.loading = None;
            self.start.loaded = false;
            self.start.failed = false;
            self.projects.clear();
            self.chat.pause_queues();
        } else {
            self.acct.agent_check = None;
            self.load_projects(cx);
            self.load_start(cx);
            self.load_skills(cx);
        }
    }

    pub fn load_models(&mut self, cx: &mut Context<Self>) {
        if self.acct.models_loading {
            return;
        }
        self.acct.models_loading = true;
        let started = chrono::Utc::now().timestamp_millis();
        let client = self.client.clone();
        let request = client.clone();
        let user = self.account.email.clone();
        let workspace = self.account.workspace.as_ref().map(|w| w.key.clone());
        self.task(cx, async move { request.models().await }, move |this, result, cx| {
            this.acct.models_loading = false;
            cx.notify();
            if !Arc::ptr_eq(&client, &this.client)
                || client.workspace_gone()
                || (!client.is_canvas_guest() && !client.has_session())
                || this.account.email != user
                || this.account.workspace.as_ref().map(|w| &w.key) != workspace.as_ref()
            {
                return;
            }
            if let Ok(models) = result {
                this.acct.models = models;
                this.acct.models_loaded_at = started;
                this.fetch_model_icons(cx);
            }
        });
        cx.notify();
    }

    /// 读取模型的厂商图标，只取站内地址的
    fn fetch_model_icons(&mut self, cx: &mut Context<Self>) {
        let urls: Vec<String> = self
            .acct
            .models
            .iter()
            .filter_map(|model| model.icon.as_ref().map(|icon| icon.url.clone()))
            .filter(|url| url.starts_with('/'))
            .collect();

        for url in urls {
            if !self.images.claim(&url) {
                continue;
            }

            let client = self.client.clone();
            let key = url.clone();

            self.task(cx, async move { client.bytes(&key).await }, move |this, result, cx| {
                this.images.finish(&url, result.ok().and_then(|(bytes, content_type)| images::decode(bytes, content_type.as_deref())));
                cx.notify();
            });
        }
    }

    pub fn model(&self, id: &str) -> Option<&Model> {
        self.acct.models.iter().find(|model| model.id == id)
    }

    /// 检查新版本，之后每小时再检查一次
    pub fn check_update(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let outcome = shotpoet_core::spawn(async { Updater::new().check_current().await }).await;
                let alive = this.update(cx, |this, cx| {
                    if let Ok(Ok(outcome)) = outcome {
                        this.acct.update = match outcome {
                            Outcome::Available(release) => Some(release),
                            Outcome::UpToDate { .. } => None,
                        };
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }

                cx.background_executor().timer(Duration::from_secs(3600)).await;
            }
        })
        .detach();
    }

    /// 每 30 秒读取一次生成的开放状态，读取失败时保留上次的状态
    fn watch_availability(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(client) = this.read_with(cx, |this, _| this.client.clone()) {
                let result = shotpoet_core::spawn(async move { client.generation_availability().await }).await;
                if let Ok(Ok(state)) = result {
                    let _ = this.update(cx, |this, cx| {
                        if this.acct.availability.as_ref() != Some(&state) {
                            this.acct.availability = Some(state);
                            cx.notify();
                        }
                    });
                }
                cx.background_executor().timer(Duration::from_secs(30)).await;
            }
        })
        .detach();
    }

    /// 不能生成时的说明。暂停时依次取当前语言与英文的维护说明，都没有填写时用默认说明
    pub(crate) fn generation_notice(&self) -> Option<String> {
        let state = self.acct.availability.as_ref().filter(|state| !state.available)?;
        if !state.paused {
            return Some(t("system.generation.unavailable"));
        }
        let message =
            [crate::i18n::language().code(), "en"].into_iter().filter_map(|code| state.messages.get(code)).find(|m| !m.is_empty());
        Some(message.cloned().unwrap_or_else(|| t("system.generation.paused")))
    }

    pub fn generation_balance(&self) -> i64 {
        self.account.workspace.as_ref().map_or(self.account.credits, |team| team.credits)
    }

    pub(crate) fn spendable_credits(&self) -> i64 {
        let balance = self.generation_balance();
        let Some(team) = &self.account.workspace else { return balance };
        team.cap.map_or(balance, |cap| balance.min(cap.saturating_sub(team.used).max(0)))
    }

    pub(crate) fn can_manage_billing(&self) -> bool {
        self.account.workspace.as_ref().is_none_or(|team| matches!(team.role.as_str(), "owner" | "admin"))
    }

    fn clear_billing(&mut self) {
        self.acct.billing_epoch += 1;
        self.acct.logs_request += 1;
        self.acct.lots = Load::Idle;
        self.acct.logs = Load::Idle;
        self.acct.orders = Load::Idle;
    }

    /// 新资料或额度已到达时丢弃旧读数，工作区变更由主监听处理
    pub(super) fn refresh_workspace(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let previous = self.account.workspace.clone();
        let request = self.acct.profile_request;
        self.task(cx, async move { client.check_workspace().await }, move |this, result, cx| match result {
            Ok(Some(team)) if request == this.acct.profile_request && this.account.workspace == previous => {
                this.acct.workspace_revision += 1;
                if previous.as_ref() == Some(&team) {
                    return;
                }
                if previous.as_ref().is_some_and(|old| old.role != team.role) {
                    this.chat.pause_queues();
                }
                this.account.credits = team.credits;
                this.account.workspace = Some(team);
                if let Some(profile) = &mut this.acct.profile {
                    profile.credits = this.account.credits;
                    profile.workspace.clone_from(&this.account.workspace);
                }
                if !this.can_manage_billing() {
                    this.clear_billing();
                }
                cx.notify();
            }
            Err(Error::Unauthorized) => cx.emit(SessionExpired),
            _ => {}
        });
    }

    /// 读取账户资料并同步侧栏的名称与积分，头像变化时重新读取头像
    pub fn load_profile(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.acct.profile_request += 1;
        let request = self.acct.profile_request;
        let workspace = self.acct.workspace_revision;
        self.task(cx, async move { client.profile().await }, move |this, result, cx| {
            if request != this.acct.profile_request {
                return;
            }
            if let Ok(mut profile) = result {
                if workspace != this.acct.workspace_revision {
                    profile.workspace.clone_from(&this.account.workspace);
                    profile.credits = this.generation_balance();
                }
                if profile.workspace.as_ref().map(|w| &w.key) != this.account.workspace.as_ref().map(|w| &w.key) {
                    cx.emit(WorkspaceGone);
                    return;
                }
                let enabled = this.agent_available();
                if profile.workspace.as_ref().map(|team| &team.role) != this.account.workspace.as_ref().map(|team| &team.role) {
                    this.chat.pause_queues();
                }
                this.account.workspace.clone_from(&profile.workspace);
                this.account.features.clone_from(&profile.features);
                this.agent_access_changed(enabled, cx);
                if !this.can_manage_billing() {
                    this.clear_billing();
                }
                this.apply_profile(profile, cx);
            }
        });
    }

    pub fn change_team(
        &mut self,
        team: String,
        change: shotpoet_core::api::teams::Change,
        done: impl FnOnce(Result<Option<String>, Error>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let leaving =
            matches!(change, shotpoet_core::api::teams::Change::Leave) && self.account.workspace.as_ref().is_some_and(|w| w.key == team);
        if self.acct.changing_team || (leaving && self.workspace_busy()) {
            toast::error(cx, t("team.busy"));
            return;
        }
        self.acct.changing_team = true;
        cx.notify();
        let client = self.client.clone();
        self.task(cx, async move { client.change_team(&team, &change).await }, move |this, result, cx| {
            this.acct.changing_team = false;
            if leaving && result.is_ok() {
                cx.emit(WorkspaceGone);
            } else if matches!(result, Err(Error::Unauthorized)) {
                cx.emit(SessionExpired);
            } else {
                cx.emit(TeamsChanged);
                this.load_profile(cx);
            }
            cx.notify();
            cx.defer(move |cx| done(result, cx));
        });
    }

    fn apply_profile(&mut self, profile: Profile, cx: &mut Context<Self>) {
        self.account.name = profile.name.clone();
        self.account.credits = profile.credits;

        let path = profile.avatar_path().unwrap_or_default();
        let changed = path != self.acct.avatar_path;
        self.acct.profile = Some(profile);
        cx.notify();

        if !changed {
            return;
        }

        self.acct.avatar_path = path.clone();
        self.acct.avatar = None;
        if path.is_empty() {
            return;
        }

        let client = self.client.clone();
        let key = path.clone();
        self.task(cx, async move { client.bytes(&key).await }, move |this, result, cx| {
            if this.acct.avatar_path == path
                && let Ok((bytes, content_type)) = result
            {
                this.acct.avatar = images::decode(bytes, content_type.as_deref());
                cx.notify();
            }
        });
    }

    /// 修改用户名，失败时提示原因
    pub fn set_name(&mut self, name: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let change = ProfileChange { name: Some(name), ..Default::default() };

        self.task(cx, async move { client.update_profile(&change).await }, |this, result, cx| match result {
            Ok(profile) => this.apply_profile(profile, cx),
            Err(error) => toast::error(cx, message(&error)),
        });
    }

    /// 界面语言切换后记到账户上，之后的通知邮件用这种语言
    pub fn save_language(&mut self, code: &str, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let change = ProfileChange { language: Some(code.to_owned()), ..Default::default() };

        self.task(cx, async move { client.update_profile(&change).await }, |_, _, _| {});
        let _ = cx;
    }

    pub fn set_newsletter(&mut self, subscribed: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(cx, async move { client.set_newsletter(subscribed).await }, |this, result, cx| match result {
            Ok(profile) => this.apply_profile(profile, cx),
            Err(error) => toast::error(cx, message(&error)),
        });
    }

    /// 选择图片上传为头像
    pub fn change_avatar(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: None });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let extension = path.extension().and_then(|value| value.to_str()).unwrap_or_default().to_lowercase();

            let _ = this.update(cx, |this, cx| {
                if !["png", "jpg", "jpeg", "webp"].contains(&extension.as_str()) {
                    return;
                }
                if std::fs::metadata(&path).is_ok_and(|meta| meta.len() > 10 << 20) {
                    toast::error(cx, t("errors.account.avatarTooLarge"));
                    return;
                }

                let client = this.client.clone();
                let file = shotpoet_core::api::library::UploadFile::path(&path);

                this.task(cx, async move { client.upload_avatar(&file).await }, |this, result, cx| match result {
                    Ok(profile) => this.apply_profile(profile, cx),
                    Err(error) => toast::error(cx, message(&error)),
                });
            });
        })
        .detach();
    }

    /// 解除第三方账户的关联
    pub fn unlink(&mut self, method: &'static str, label: &'static str, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(cx, async move { client.unlink_connection(method).await }, move |this, result, cx| match result {
            Ok(profile) => {
                this.apply_profile(profile, cx);
                toast::show(cx, t_with("account.profile.disconnected", &[("provider", label.to_owned())]), true);
            }
            Err(error) => toast::error(cx, message(&error)),
        });
    }

    pub fn load_devices(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(cx, async move { client.devices().await }, |this, result, cx| {
            this.acct.devices = match result {
                Ok(devices) => Load::Ready(devices),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });
    }

    /// 踢出一台设备，成功后从列表移除
    pub fn remove_device(&mut self, device: Device, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let key = device.key.clone();

        self.task(cx, async move { client.remove_device(&device).await }, move |this, result, cx| match result {
            Ok(()) => {
                if let Load::Ready(devices) = &mut this.acct.devices {
                    devices.retain(|item| item.key != key);
                }
                cx.notify();
            }
            Err(_) => toast::error(cx, t("account.profile.removeFailed")),
        });
    }

    /// 踢出全部设备，成功后调用 `signed_out` 回到登录页
    pub fn remove_all_devices(&mut self, signed_out: impl FnOnce(&mut App) + 'static, cx: &mut Context<Self>) {
        if self.acct.removing_devices {
            return;
        }
        self.acct.removing_devices = true;
        cx.notify();
        let client = self.client.clone();

        self.task(cx, async move { client.remove_all_devices().await }, move |this, result, cx| {
            this.acct.removing_devices = false;
            cx.notify();
            match result {
                Ok(()) => signed_out(cx),
                Err(Error::Unauthorized) => cx.emit(SessionExpired),
                Err(_) => toast::error(cx, t("account.profile.removeAllFailed")),
            }
        });
    }

    /// 账单与积分明细只对个人工作区、团队所有者和管理员开放
    fn billing_task<T: Send + 'static>(
        &mut self,
        cx: &mut Context<Self>,
        future: impl Future<Output = Result<T, Error>> + Send + 'static,
        done: impl FnOnce(&mut Self, Result<T, Error>, &mut Context<Self>) + 'static,
    ) {
        let forbidden = || Error::Status { status: 403, message: t("errors.team.managersOnly") };
        if !self.can_manage_billing() {
            done(self, Err(forbidden()), cx);
            return;
        }
        let epoch = self.acct.billing_epoch;
        self.task(cx, future, move |this, result, cx| {
            if epoch != this.acct.billing_epoch || !this.can_manage_billing() {
                done(this, Err(forbidden()), cx);
                return;
            }
            if matches!(result, Err(Error::Status { status: 403, .. })) && this.account.workspace.is_some() {
                this.clear_billing();
                this.load_profile(cx);
                cx.notify();
            }
            done(this, result, cx);
        });
    }

    pub fn load_lots(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.billing_task(cx, async move { client.credit_lots().await }, |this, result, cx| {
            this.acct.lots = match result {
                Ok(lots) => Load::Ready(lots),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });
    }

    /// 只读取当前团队管理员可选的成员
    pub fn load_log_members(&mut self, done: impl FnOnce(Reply<Vec<Member>>, &mut App) + 'static, cx: &mut Context<Self>) {
        let Some(team) = self.account.workspace.as_ref().map(|team| team.key.clone()) else { return };
        let client = self.client.clone();
        self.billing_task(
            cx,
            async move {
                let detail = client.team_detail(&team).await?;
                if detail.team.key != team || !matches!(detail.team.role.as_str(), "owner" | "admin") {
                    return Err(Error::Status { status: 403, message: String::new() });
                }
                Ok(detail.members)
            },
            move |_, result, cx| done(result.map_err(|error| message(&error)), cx),
        );
    }

    /// 切换筛选条件时从第一页重新读取，只采用最后一次请求的结果
    pub fn load_logs(&mut self, page: u32, filter: LogFilter, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.acct.logs_request += 1;
        let request = self.acct.logs_request;

        if page == 1 || !matches!(self.acct.logs, Load::Ready(_)) {
            self.acct.logs = Load::Loading;
            cx.notify();
        }

        self.billing_task(cx, async move { client.credit_logs(page, &filter).await }, move |this, result, cx| {
            if request != this.acct.logs_request {
                return;
            }
            match result {
                Ok(page) => this.acct.logs = Load::Ready(page),
                Err(_) if !matches!(this.acct.logs, Load::Ready(_)) => this.acct.logs = Load::Failed,
                Err(error) => toast::error(cx, message(&error)),
            }
            cx.notify();
        });
    }

    /// 兑换礼品卡：成功后更新余额，`done` 收到结果
    pub fn redeem(&mut self, code: String, done: impl FnOnce(Reply<()>, &mut App) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.billing_task(cx, async move { client.redeem_gift(code.trim()).await }, move |this, result, cx| match result {
            Ok(redeemed) => {
                this.account.credits = redeemed.balance;
                this.load_profile(cx);
                this.load_lots(cx);
                done(Ok(()), cx);
            }
            Err(error) => done(Err(message(&error)), cx),
        });
    }

    /// 导出筛选条件下的全部流水，`done` 收到流水
    pub fn export_logs(
        &mut self,
        filter: LogFilter,
        done: impl FnOnce(Reply<Vec<shotpoet_core::api::billing::CreditLog>>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();

        self.billing_task(cx, async move { client.export_credit_logs(&filter).await }, move |_, result, cx| {
            done(result.map_err(|error| message(&error)), cx)
        });
    }

    pub fn load_orders(&mut self, page: u32, cx: &mut Context<Self>) {
        let client = self.client.clone();

        if !matches!(self.acct.orders, Load::Ready(_)) {
            self.acct.orders = Load::Loading;
        }

        self.billing_task(cx, async move { client.orders(page).await }, |this, result, cx| {
            match result {
                Ok(page) => this.acct.orders = Load::Ready(page),
                Err(_) if !matches!(this.acct.orders, Load::Ready(_)) => this.acct.orders = Load::Failed,
                Err(error) => toast::error(cx, message(&error)),
            }
            cx.notify();
        });
    }

    /// 下载发票的内容，`done` 收到文件内容
    pub fn invoice(&mut self, payment_id: String, done: impl FnOnce(Reply<Vec<u8>>, &mut App) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.billing_task(cx, async move { client.invoice(&payment_id).await }, move |_, result, cx| {
            done(result.map(|(bytes, _)| bytes).map_err(|error| message(&error)), cx)
        });
    }

    pub fn load_referral(&mut self, page: u32, cx: &mut Context<Self>) {
        let client = self.client.clone();

        if !matches!(self.acct.referral, Load::Ready(_)) {
            self.acct.referral = Load::Loading;
        }

        self.task(cx, async move { client.referral(page).await }, |this, result, cx| {
            match result {
                Ok(referral) => this.acct.referral = Load::Ready(referral),
                Err(_) if !matches!(this.acct.referral, Load::Ready(_)) => this.acct.referral = Load::Failed,
                Err(error) => toast::error(cx, message(&error)),
            }
            cx.notify();
        });
    }

    /// 保存自定义邀请码，`done` 收到结果
    pub fn save_invite_code(&mut self, code: String, done: impl FnOnce(Reply<String>, &mut App) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(cx, async move { client.set_invite_code(&code).await }, move |this, result, cx| match result {
            Ok(saved) => {
                if let Load::Ready(referral) = &mut this.acct.referral {
                    referral.code = saved.clone();
                }
                cx.notify();
                done(Ok(saved), cx);
            }
            Err(error) => done(Err(message(&error)), cx),
        });
    }

    pub fn mcp_enabled(&self) -> bool {
        !self.client.is_canvas_guest()
            && self.client.has_session()
            && self.acct.profile.as_ref().is_some_and(|profile| profile.features.iter().any(|feature| feature == "mcp"))
    }

    pub fn load_tokens(&mut self, cx: &mut Context<Self>) {
        if !self.mcp_enabled() {
            return;
        }
        self.acct.mcp_request += 1;
        let request = self.acct.mcp_request;
        let client = self.client.clone();

        self.task(cx, async move { client.mcp_tokens().await }, move |this, result, cx| {
            if this.acct.mcp_request != request || !this.mcp_enabled() {
                return;
            }
            this.acct.tokens = match result {
                Ok(tokens) => Load::Ready(tokens),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });

        let client = self.client.clone();

        self.task(cx, async move { client.mcp_apps().await }, move |this, result, cx| {
            if this.acct.mcp_request != request || !this.mcp_enabled() {
                return;
            }
            this.acct.apps = match result {
                Ok(apps) => Load::Ready(apps),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });
    }

    /// 个人令牌创建时选择画布权限，展示服务端确认的授权范围
    pub fn create_token(
        &mut self,
        name: String,
        canvas: bool,
        done: impl FnOnce(Reply<CreatedToken>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        if !self.mcp_enabled() || self.acct.changing_team {
            done(Err(t("account.mcp.createFailed")), cx);
            return;
        }
        let client = self.client.clone();
        self.task(cx, async move { client.create_mcp_token(&name, canvas).await }, move |this, result, cx| match result {
            Ok(created) if this.mcp_enabled() => {
                this.load_tokens(cx);
                done(Ok(created), cx);
            }
            Ok(_) => done(Err(t("account.mcp.createFailed")), cx),
            Err(error) => done(Err(message(&error)), cx),
        });
    }

    /// 撤销令牌或应用授权，成功后从列表移除
    pub fn revoke(&mut self, key: String, app: bool, on_revoked: impl FnOnce(&mut App) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let target = key.clone();

        self.task(
            cx,
            async move { if app { client.revoke_mcp_app(&target).await } else { client.revoke_mcp_token(&target).await } },
            move |this, result, cx| match result {
                Ok(()) => {
                    if app {
                        if let Load::Ready(apps) = &mut this.acct.apps {
                            apps.retain(|item| item.grant.key != key);
                        }
                    } else if let Load::Ready(tokens) = &mut this.acct.tokens {
                        tokens.retain(|item| item.key != key);
                    }
                    this.load_tokens(cx);
                    on_revoked(cx);
                    toast::show(cx, t("account.mcp.revoked"), true);
                    cx.notify();
                }
                Err(_) => toast::error(cx, t("account.mcp.revokeFailed")),
            },
        );
    }

    /// 保存授权的积分上限，`done` 收到结果
    pub fn set_limits(&mut self, key: String, limits: Limits, done: impl FnOnce(Reply<()>, &mut App) + 'static, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(cx, async move { client.set_mcp_limits(&key, limits).await }, move |this, result, cx| match result {
            Ok(_) => {
                this.load_tokens(cx);
                toast::show(cx, t("account.mcp.limitsSaved"), true);
                done(Ok(()), cx);
            }
            Err(error) => done(Err(message(&error)), cx),
        });
    }

    /// 读取本机的凭证状态与钥匙串可用性，以及云端的渠道、供应商与自定义模型
    pub fn load_channels(&mut self, cx: &mut Context<Self>) {
        if self.account.workspace.is_some() {
            return;
        }
        self.refresh_saved(cx);

        let client = self.client.clone();
        self.task(cx, async move { client.channels().await }, |this, result, cx| {
            this.acct.channels = match result {
                Ok(channels) => Load::Ready(channels),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });

        let client = self.client.clone();
        self.task(cx, async move { client.channel_providers().await }, |this, result, cx| {
            this.acct.providers = match result {
                Ok(providers) => Load::Ready(providers),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });

        let client = self.client.clone();
        self.task(cx, async move { client.own_models().await }, |this, result, cx| {
            this.acct.own_models = match result {
                Ok(models) => Load::Ready(models),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });
    }

    pub fn refresh_saved(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let loaded = shotpoet_core::spawn(async {
                (Store::open().list().unwrap_or_default(), shotpoet_core::vault::get("availability-probe").is_ok())
            })
            .await;
            if let Ok((saved, secure)) = loaded {
                let _ = this.update(cx, |this, cx| {
                    this.acct.saved = saved;
                    this.acct.secure = secure;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    /// 切换渠道的启用状态
    pub fn toggle_channel(&mut self, channel: Channel, enabled: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let input = ChannelInput::toggled(&channel, enabled);
        let key = channel.key.clone();

        self.task(cx, async move { client.update_channel(&key, &input).await }, |this, result, cx| match result {
            Ok(_) => this.load_channels(cx),
            Err(error) => {
                toast::error(cx, message(&error));
                this.load_channels(cx);
            }
        });
    }

    pub fn toggle_own_model(&mut self, model: OwnModel, enabled: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();
        let input = OwnModelInput::toggled(&model, enabled);
        let key = model.key.clone();

        self.task(cx, async move { client.update_own_model(&key, &input).await }, |this, result, cx| {
            if let Err(error) = result {
                toast::error(cx, message(&error));
            }
            this.load_channels(cx);
        });
    }

    /// 新建或修改渠道：能查余额的供应商先在本机检查 API Key，再保存云端的元数据，最后把凭证存进钥匙串；`done` 收到结果
    pub fn save_channel(
        &mut self,
        existing: Option<String>,
        input: ChannelInput,
        api_key: String,
        check: bool,
        done: impl FnOnce(Reply<()>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();

        self.task(
            cx,
            async move {
                if check && !api_key.is_empty() {
                    let params =
                        ChannelParams { provider: input.provider.clone(), base_url: input.base_url.clone(), api_key: api_key.clone() };
                    if let Err(error) = Runner::new(env!("CARGO_PKG_VERSION")).check(params).await {
                        return Ok(Err(t_with("account.channels.checkFailed", &[("error", error)])));
                    }
                }

                let record = match &existing {
                    Some(key) => client.update_channel(key, &input).await?,
                    None => client.create_channel(&input).await?,
                };

                if !api_key.is_empty() {
                    let params = Params {
                        api_key: Some(api_key),
                        workflow: None,
                        provider: record.provider.clone(),
                        base_url: record.base_url.clone(),
                    };
                    if let Err(error) = Store::open().save(&record.key, params) {
                        return Ok(Err(t_with("account.channels.keySaveFailed", &[("error", error.to_string())])));
                    }
                }

                Ok(Ok(()))
            },
            move |this, result, cx| {
                this.load_channels(cx);
                match result {
                    Ok(Ok(())) => done(Ok(()), cx),
                    Ok(Err(text)) => done(Err(text), cx),
                    Err(error) => done(Err(message(&error)), cx),
                }
            },
        );
    }

    /// 新建或修改自定义模型；ComfyUI 另存工作流
    #[allow(clippy::too_many_arguments)] // 表单各项与完成回调各为独立参数
    pub fn save_own_model(
        &mut self,
        existing: Option<String>,
        input: OwnModelInput,
        api_key: Option<String>,
        workflow: Option<String>,
        save_credentials: bool,
        done: impl FnOnce(Reply<()>, &mut App) + 'static,
        cx: &mut Context<Self>,
    ) {
        let client = self.client.clone();

        self.task(
            cx,
            async move {
                let record = match &existing {
                    Some(key) => client.update_own_model(key, &input).await?,
                    None => client.create_own_model(&input).await?,
                };

                if save_credentials {
                    let params = Params { api_key, workflow, provider: record.provider.clone(), base_url: record.base_url.clone() };
                    if let Err(error) = Store::open().save(&record.key, params) {
                        return Ok(Err(t_with("account.channels.keySaveFailed", &[("error", error.to_string())])));
                    }
                }

                Ok(Ok(()))
            },
            move |this, result, cx| {
                this.load_channels(cx);
                match result {
                    Ok(Ok(())) => done(Ok(()), cx),
                    Ok(Err(text)) => done(Err(text), cx),
                    Err(error) => done(Err(message(&error)), cx),
                }
            },
        );
    }

    /// 删除渠道或自定义模型：云端的记录与本机的凭证
    pub fn delete_channel(&mut self, key: String, own: bool, cx: &mut Context<Self>) {
        let client = self.client.clone();

        self.task(
            cx,
            async move {
                if own {
                    client.delete_own_model(&key).await?
                } else {
                    client.delete_channel(&key).await?
                }
                let _ = Store::open().remove(&key);

                Ok(())
            },
            move |this, result, cx| match result {
                Ok(()) => {
                    toast::show(cx, t(if own { "account.ownModels.deleted" } else { "account.channels.deleted" }), true);
                    this.load_channels(cx);
                }
                Err(_) => toast::error(cx, t("account.channels.deleteFailed")),
            },
        );
    }

    /// 读取最近用过的根目录
    pub fn load_recent_roots(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else { return };

        cx.spawn(async move |this, cx| {
            let roots = shotpoet_core::spawn(async move { local.workspace.recent_roots().await.unwrap_or_default() }).await;
            if let Ok(roots) = roots {
                let _ = this.update(cx, |this, cx| {
                    this.acct.recent_roots = roots;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub fn library_status(&self) -> (String, bool) {
        let sync = &self.sync;
        if self.root.is_none() {
            (t("account.folder.choose"), false)
        } else if sync.different_scope {
            (t("account.folder.scopeError"), true)
        } else if sync.offline {
            (t("account.folder.offline"), true)
        } else if sync.unavailable {
            (t("account.folder.unavailable"), true)
        } else if sync.limited {
            (t("account.folder.limited"), true)
        } else if sync.failed > 0 {
            (t_with("account.folder.failed", &[("count", sync.failed.to_string())]), true)
        } else if sync.pending > 0 || !self.tasks.running.is_empty() {
            let count = sync.pending + self.tasks.running.len();
            (t_with("account.folder.pending", &[("count", count.to_string())]), false)
        } else {
            (t(if sync.scanning { "account.folder.scanning" } else { "account.folder.ready" }), false)
        }
    }

    pub fn sync_history(&mut self, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else { return };
        if self.acct.choosing {
            return;
        }
        self.acct.choosing = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move { local.workspace.include_history().await }).await;
            let _ = this.update(cx, |this, cx| {
                this.acct.choosing = false;
                if matches!(result, Ok(Ok(()))) {
                    this.sync_library(cx);
                } else {
                    this.acct.folder_error = Some(t("account.folder.invalid"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn sync_library(&mut self, cx: &mut Context<Self>) {
        self.acct.folder_error = None;
        self.acct.folder_busy = false;
        if let Some(local) = &self.local {
            local.saver.rescan();
            local.tasks.claim_now();
        }
        self.refresh_library(cx);
        cx.notify();
    }

    /// 选择系统目录或最近用过的资源库
    pub fn use_root(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(local) = self.local.clone() else { return };

        if self.acct.choosing {
            return;
        }
        let exporting = self.export.job.as_ref().is_some_and(|job| job.busy());
        self.acct.choosing = true;
        self.acct.folder_error = None;
        self.acct.folder_busy = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(async move {
                let target = local;
                let busy = exporting || target.tasks.busy() || target.saver.status().pending != 0;
                let chosen = target.workspace.choose(path, busy).await;
                if matches!(chosen, Ok(Chosen::Root(_))) {
                    target.tasks.claim_now();
                    target.saver.rescan();
                }

                chosen
            })
            .await;

            let _ = this.update(cx, |this, cx| {
                this.acct.choosing = false;
                match result {
                    Ok(Ok(Chosen::Root(root))) => {
                        this.root = Some(root);
                        this.refresh_library(cx);
                    }
                    Ok(Ok(Chosen::Busy)) => this.acct.folder_busy = true,
                    Ok(Err(shotpoet_local::Error::DifferentScope)) => this.acct.folder_error = Some(t("account.folder.scopeError")),
                    _ => this.acct.folder_error = Some(t("account.folder.invalid")),
                }
                this.load_recent_roots(cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// 项目的积分汇总，打开积分抽屉时读取
    pub fn load_project_credits(&mut self, project: String, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self.acct.project_credits = Load::Loading;
        cx.notify();

        self.task(cx, async move { client.project_credits(&project).await }, |this, result, cx| {
            this.acct.project_credits = match result {
                Ok(summary) => Load::Ready(summary),
                Err(_) => Load::Failed,
            };
            cx.notify();
        });
    }
}
