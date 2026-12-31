//! 按成员身份处理团队画布与访客画布，切换工作区后再打开目标项目

use std::rc::Rc;

use super::*;
use crate::canvas::{Canvas, CloseCanvas, SignInForCanvas};
use crate::i18n::t_with;
use crate::ui::dialog::{Confirm, confirm};

pub(super) enum PendingLink {
    Open(CanvasLink),
    RetrySwitch(CanvasLink),
}

enum TeamAction {
    Switch(String),
    Retry(&'static str),
}

impl Root {
    pub(super) fn link_switch_failed(&mut self, cx: &mut Context<Self>) {
        if let Some(PendingLink::Open(link @ CanvasLink::Project { team: Some(_), .. })) = self.pending_link.take() {
            self.pending_link = Some(PendingLink::RetrySwitch(link));
        } else {
            toast::error(cx, t("team.switchFailed"));
        }
    }

    pub(super) fn link_active(&self, store: &Entity<AppStore>, navigation: u64, cx: &App) -> bool {
        let store = store.read(cx);
        Arc::ptr_eq(&store.client, &self.client)
            && self.client.has_session()
            && !self.client.workspace_gone()
            && matches!(self.status, Status::SignedIn(_))
            && store.start.navigation == navigation
            && self.guest.is_none()
            && self.shell.as_ref().is_some_and(|shell| !shell.read(cx).canvas_busy(cx))
            && crate::ui::dialog::current(cx).is_none()
    }

    // 登录或切换后，原链接只能交给本次创建的工作区
    pub(super) fn resume_link(&self, store: &Entity<AppStore>, pending: PendingLink, cx: &mut Context<Self>) {
        let root = cx.weak_entity();
        let navigation = store.read(cx).start.navigation;
        let source = store.downgrade();
        cx.defer(move |cx| {
            let Some(store) = source.upgrade() else { return };
            let _ = root.update(cx, |this, cx| {
                if !this.link_active(&store, navigation, cx) {
                    return;
                }
                match pending {
                    PendingLink::Open(link) => store.update(cx, |_, cx| cx.emit(link)),
                    PendingLink::RetrySwitch(link) => this.prompt_team(&store, link, TeamAction::Retry("team.switchFailed"), cx),
                }
            });
        });
    }

    fn prompt_team(&self, store: &Entity<AppStore>, link: CanvasLink, action: TeamAction, cx: &mut Context<Self>) {
        let root = cx.weak_entity();
        let navigation = store.read(cx).start.navigation;
        let source = store.downgrade();
        let (title, text, ok) = match &action {
            TeamAction::Switch(name) => {
                (t_with("canvasLink.switchTeam", &[("team", name.clone())]), t("canvasLink.workspaceHint"), t("canvasLink.switchTo"))
            }
            TeamAction::Retry(reason) => (t("canvasLink.open"), t(reason), t("common.retry")),
        };
        let discard = matches!(action, TeamAction::Switch(_)) && store.read(cx).unsent_agent(cx);
        let request = Confirm {
            title: title.into(),
            text: text.into(),
            ok: if discard { t("agentExit.switch") } else { ok }.into(),
            danger: false,
            on_ok: Rc::new(move |window, cx| {
                let Some(store) = source.upgrade() else { return };
                let _ = root.update(cx, |this, cx| {
                    if !this.link_active(&store, navigation, cx) {
                        return;
                    }
                    if matches!(action, TeamAction::Retry(_)) {
                        this.enter_link(Some(store), link.clone(), window, cx);
                    } else if let CanvasLink::Project { team: Some(team), .. } = &link {
                        if !discard
                            && store.read(cx).unsent_agent(cx)
                            && let TeamAction::Switch(name) = &action
                        {
                            this.prompt_team(&store, link.clone(), TeamAction::Switch(name.clone()), cx);
                            return;
                        }
                        this.switch_workspace(store, team, discard, cx);
                        if matches!(this.status, Status::Switching { .. }) {
                            this.pending_link = Some(PendingLink::Open(link.clone()));
                        }
                    }
                });
            }),
        };
        if discard {
            crate::account::confirm_agent_exit(store, request, cx);
        } else {
            confirm(cx, request);
        }
    }

    pub(super) fn enter_link(&mut self, store: Option<Entity<AppStore>>, link: CanvasLink, window: &mut Window, cx: &mut Context<Self>) {
        if crate::studio::active(cx).is_some()
            || self.guest.is_some()
            || self.shell.as_ref().is_some_and(|shell| shell.read(cx).canvas_busy(cx))
        {
            return;
        }
        if let Some(store) = &store {
            if !Arc::ptr_eq(&store.read(cx).client, &self.client) || !matches!(self.status, Status::SignedIn(_)) {
                return;
            }
            store.update(cx, |store, _| store.start.navigation += 1);
        } else if matches!(self.status, Status::SignedOut(LoginState::Idle | LoginState::Failed(_))) {
            self.pending_link = None;
        } else {
            return;
        }
        match link {
            CanvasLink::Guest(target) => {
                let Some(client) = self.client.canvas_guest(&target.slug) else {
                    return toast::error(cx, t("canvasLink.invalid"));
                };
                let guest = cx.new(|_| AppStore::guest(client));
                let canvas = cx.new(|cx| Canvas::new(guest.clone(), &target, window, cx));
                let id = canvas.entity_id();
                cx.subscribe(&guest, move |this, _, _: &SessionExpired, cx| {
                    if this.guest.as_ref().is_some_and(|current| current.entity_id() == id) && !this.client.has_session() {
                        this.sign_out(cx);
                    }
                })
                .detach();
                cx.subscribe(&canvas, |this, source, _: &CloseCanvas, cx| {
                    if this.guest.as_ref() != Some(&source) {
                        return;
                    }
                    this.guest = None;
                    if matches!(this.status, Status::Switching { .. }) {
                        this.resume_switch(cx);
                        return;
                    }
                    let sidebar = this.shell.is_some() && !crate::workspace::layout::Layout::get(cx).sidebar_collapsed;
                    toast::set_inset(cx, if sidebar { crate::workspace::layout::SIDEBAR_WIDTH } else { 0. });
                    cx.notify();
                })
                .detach();
                cx.subscribe(&canvas, move |this, source, _: &SignInForCanvas, cx| {
                    if this.guest.as_ref() != Some(&source) {
                        return;
                    }
                    this.guest = None;
                    this.pending_link = Some(PendingLink::Open(CanvasLink::Guest(target.clone())));
                    this.sign_in(cx);
                })
                .detach();
                self.guest = Some(canvas);
                toast::set_inset(cx, 0.);
                cx.notify();
            }
            CanvasLink::Project { target, team } => {
                if team.as_deref() == Some("") {
                    return toast::error(cx, t("canvasLink.invalid"));
                }
                let Some(store) = store else {
                    self.pending_link = Some(PendingLink::Open(CanvasLink::Project { target, team }));
                    self.sign_in(cx);
                    return;
                };
                let current = store.read(cx).account.workspace.as_ref().map(|v| &v.key);
                if team.is_none() || team.as_ref().is_some_and(|t| Some(t) == current) {
                    store.update(cx, |_, cx| cx.emit(target));
                    return;
                }
                let client = self.client.clone();
                let navigation = store.read(cx).start.navigation;
                let source = store.downgrade();
                cx.spawn(async move |this, cx| {
                    let result = shotpoet_core::spawn(async move { client.teams().await }).await;
                    let _ = this.update(cx, |this, cx| {
                        let Some(store) = source.upgrade() else { return };
                        if matches!(result, Ok(Err(api::Error::Unauthorized))) {
                            if Arc::ptr_eq(&store.read(cx).client, &this.client) && !this.client.has_session() {
                                this.sign_out(cx);
                            }
                            return;
                        }
                        if !this.link_active(&store, navigation, cx) {
                            return;
                        }
                        let action = match result {
                            Ok(Ok(teams)) => {
                                let Some(workspace) = teams.into_iter().find(|item| Some(&item.key) == team.as_ref()) else {
                                    return toast::error(cx, t("canvasLink.teamDenied"));
                                };
                                TeamAction::Switch(workspace.name)
                            }
                            Ok(Err(api::Error::WorkspaceGone)) => return,
                            _ => TeamAction::Retry("canvasLink.loadFailed"),
                        };
                        this.prompt_team(&store, CanvasLink::Project { target, team }, action, cx);
                    });
                })
                .detach();
            }
        }
    }
}
