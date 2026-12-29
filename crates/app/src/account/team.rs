//! 团队资料与成员列表，查看其他团队时保留当前工作区

use std::rc::Rc;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::api::{
    Error,
    account::Team,
    teams::{Change, Detail, Invitation, Member},
};

use super::SwitchWorkspace;
use super::parts::*;
use crate::i18n::{t, t_with};
use crate::store::{AppStore, SessionExpired, storyboard::failure_text};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{button, dialog, field, toast};

mod form;
mod view;
use form::{Editor, Form};

fn text(key: &str) -> String {
    t(&format!("account.team.{key}"))
}

fn with(key: &str, values: &[(&str, String)]) -> String {
    t_with(&format!("account.team.{key}"), values)
}

fn role(key: &str) -> String {
    text(&format!("roles.{key}"))
}

fn manager(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

fn limit(cap: Option<i64>) -> String {
    match cap {
        None => text("noLimit"),
        Some(0) => text("paused"),
        Some(n) => group(n),
    }
}

pub struct TeamPanel {
    store: Entity<AppStore>,
    canvas: bool,
    teams: Vec<Team>,
    selected: Option<String>,
    detail: Option<Detail>,
    editor: Option<Editor>,
    loading: bool,
    error: Option<String>,
}

impl TeamPanel {
    pub fn new(store: Entity<AppStore>, canvas: bool, cx: &mut Context<Self>) -> Self {
        let mut role = store.read(cx).account.workspace.as_ref().map(|w| w.role.clone());
        cx.observe(&store, move |this, store, cx| {
            let store = store.read(cx);
            let workspace = store.account.workspace.as_ref();
            let changed = workspace.map(|w| &w.role) != role.as_ref();
            if this.editor.as_ref().is_some_and(|editor| matches!(editor.form, Form::Join))
                && (changed || !store.client.has_session() || store.client.workspace_gone())
            {
                this.editor = None;
            }
            if changed {
                role = workspace.map(|w| w.role.clone());
                if workspace.is_some_and(|w| this.selected.as_ref() == Some(&w.key)) {
                    this.detail = None;
                    this.editor = None;
                    this.reload(cx);
                }
            }
            cx.notify();
        })
        .detach();
        Self { store, canvas, teams: vec![], selected: None, detail: None, editor: None, loading: false, error: None }
    }

    fn inside(&self, key: &str, cx: &App) -> bool {
        self.store.read(cx).account.workspace.as_ref().is_some_and(|w| w.key == key)
    }

    fn busy(&self, cx: &App) -> bool {
        self.loading || self.store.read(cx).acct.changing_team
    }

    fn creatable(&self, cx: &App) -> bool {
        !self.teams.iter().any(|team| team.role == "owner")
            && self.store.read(cx).acct.profile.as_ref().is_some_and(|profile| profile.features.iter().any(|f| f == "team"))
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        self.error = None;
        self.editor = None;
        self.loading = true;
        let store = self.store.read(cx);
        let client = store.client.clone();
        let selected = self.selected.clone();
        let workspace = store.account.workspace.as_ref().map(|w| w.key.clone());
        let role = store.account.workspace.as_ref().map(|w| w.role.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let read = shotpoet_core::spawn(async move {
                let teams = client.teams().await?;
                let find = |key: &Option<String>| teams.iter().find(|t| Some(&t.key) == key.as_ref());
                let target = find(&selected).or_else(|| find(&workspace)).or_else(|| teams.first());
                let detail = if let Some(team) = target { Some(client.team_detail(&team.key).await?) } else { None };
                Ok::<_, Error>((teams, detail))
            })
            .await
            .unwrap_or_else(|_| Err(Error::Server(String::new())));
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                if this.store.read(cx).account.workspace.as_ref().map(|w| &w.role) != role.as_ref() {
                    return this.reload(cx);
                }
                match read {
                    Ok((teams, detail)) => {
                        this.selected = detail.as_ref().map(|d| d.team.key.clone());
                        this.teams = teams;
                        this.detail = detail;
                    }
                    Err(err) => {
                        this.detail = None;
                        this.error = Some(failure_text(&err, &t("account.loadFailed")));
                        if matches!(err, Error::Unauthorized) {
                            this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn change(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.busy(cx) {
            return;
        }
        let key = self.selected.clone().unwrap_or_default();
        let invitation = if let Change::Accept(id) = &change { Some(id.clone()) } else { None };
        let message = match &change {
            Change::Create { .. } => text("created"),
            Change::Accept(_) => text("joined"),
            Change::Invite { email, .. } => with("inviteSent", &[("email", email.clone())]),
            Change::Revoke(_) => text("revoked"),
            Change::Resend(_) => text("resent"),
            Change::Leave => text("left"),
            Change::Transfer(_) => text("transferred"),
            Change::Remove(_) => text("removed"),
            _ => text("saved"),
        };
        let panel = cx.entity().downgrade();
        self.store.update(cx, |store, cx| {
            store.change_team(
                key,
                change,
                move |result, cx| {
                    let _ = panel.update(cx, |this, cx| match result {
                        Ok(selected) => {
                            let confirmed = invitation.is_some() && selected.is_none();
                            toast::show(cx, if confirmed { text("join.accepted") } else { message }, true);
                            if let Some(key) = selected {
                                this.selected = Some(key.clone());
                                if !this.canvas
                                    && let Some((id, _)) = this.editor.as_ref().and_then(|editor| editor.invitation.as_ref())
                                    && invitation.as_ref() == Some(id)
                                {
                                    this.store.update(cx, |_, cx| cx.emit(SwitchWorkspace(key)));
                                }
                            }
                            this.reload(cx);
                        }
                        Err(err) => {
                            // 加入结果不确定时只保留输入的链接，重新预览后由用户确认
                            if invitation.is_some()
                                && matches!(
                                    err,
                                    Error::Network(_)
                                        | Error::Decode(_)
                                        | Error::RateLimited { .. }
                                        | Error::Status { status: 408 | 500..=599, .. }
                                )
                                && this.store.read(cx).client.has_session()
                                && !this.store.read(cx).client.workspace_gone()
                                && let Some(editor) = this.editor.as_mut().filter(|e| matches!(e.form, Form::Join))
                            {
                                editor.invitation = None;
                                toast::error(
                                    cx,
                                    if matches!(err, Error::RateLimited { .. }) {
                                        t("errors.http.tooManyRequests")
                                    } else {
                                        text("join.unconfirmed")
                                    },
                                );
                                cx.notify();
                                return;
                            }
                            toast::error(cx, failure_text(&err, &text("actionFailed")));
                            if matches!(err, Error::Status { status: 403 | 404 | 409, .. })
                                || this.editor.as_ref().is_some_and(|e| matches!(e.form, Form::Invite | Form::Join))
                            {
                                this.reload(cx);
                            }
                        }
                    });
                },
                cx,
            );
        });
    }

    fn confirm(&self, change: Change, action: &str, params: &[(&str, String)], cx: &mut Context<Self>) {
        let panel = cx.entity().downgrade();
        let team = self.selected.clone();
        let role = self.detail.as_ref().map(|d| d.team.role.clone());
        let leaving = matches!(change, Change::Leave) && team.as_deref().is_some_and(|key| self.inside(key, cx));
        let discard = leaving && self.store.read(cx).unsent_agent(cx);
        let request = dialog::Confirm {
            title: with(&format!("{action}Title"), params).into(),
            text: with(&format!("{action}Text"), params).into(),
            ok: if discard { t("agentExit.leave") } else { text(action) }.into(),
            danger: action != "transfer",
            on_ok: Rc::new(move |_, cx| {
                let _ = panel.update(cx, |this, cx| {
                    if this.selected == team && this.detail.as_ref().map(|d| &d.team.role) == role.as_ref() {
                        if leaving {
                            this.leave_current_team(discard, cx);
                        } else {
                            this.change(change.clone(), cx);
                        }
                    } else if leaving {
                        toast::error(cx, text("leaveChanged"));
                    }
                });
            }),
        };
        if discard {
            super::confirm_agent_exit(&self.store, request, cx);
        } else {
            dialog::confirm(cx, request);
        }
    }

    fn leave_current_team(&self, discard: bool, cx: &mut Context<Self>) {
        let Some(team) = self.detail.as_ref().map(|d| d.team.clone()) else { return };
        let store = self.store.read(cx);
        if self.busy(cx) || team.role == "owner" || !self.inside(&team.key, cx) {
            return;
        }
        if !discard && store.unsent_agent(cx) {
            self.confirm(Change::Leave, "leave", &[("team", team.name)], cx);
            return;
        }

        let panel = cx.weak_entity();
        let navigation = store.start.navigation;
        let hold = store.agent_exit.clone();
        let resume = Rc::new(move |cx: &mut App| {
            let _ = &hold;
            let _ = panel.update(cx, |this, cx| {
                this.canvas = false;
                let state = this.store.read(cx);
                if !state.client.has_session() || state.client.workspace_gone() || state.start.navigation != navigation {
                    return;
                }
                if this.selected.as_ref() != Some(&team.key)
                    || this.detail.as_ref().map(|d| &d.team) != Some(&team)
                    || state.account.workspace.as_ref().is_none_or(|w| w.key != team.key || w.role != team.role)
                {
                    this.reload(cx);
                    toast::error(cx, text("leaveChanged"));
                    return;
                }
                if !discard && state.unsent_agent(cx) {
                    this.confirm(Change::Leave, "leave", &[("team", team.name.clone())], cx);
                } else {
                    this.change(Change::Leave, cx);
                }
            });
        });
        self.store.update(cx, |_, cx| cx.emit(super::LeaveTeam(resume)));
    }
}
