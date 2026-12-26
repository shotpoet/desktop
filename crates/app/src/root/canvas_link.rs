//! 按成员身份处理团队画布与访客画布，切换工作区后再打开目标项目

use std::rc::Rc;

use super::*;
use crate::canvas::{Canvas, CloseCanvas, SignInForCanvas};
use crate::i18n::t_with;
use crate::ui::dialog::{Confirm, confirm};

impl Root {
    pub(super) fn enter_link(&mut self, store: Option<Entity<AppStore>>, link: CanvasLink, window: &mut Window, cx: &mut Context<Self>) {
        if self.guest.is_some() || self.shell.as_ref().is_some_and(|shell| shell.read(cx).canvas_busy(cx)) {
            return;
        }
        match link {
            CanvasLink::Guest(target) => {
                let Some(client) = self.client.canvas_guest(&target.slug) else {
                    return toast::error(cx, t("canvasLink.invalid"));
                };
                let guest = cx.new(|_| AppStore::guest(client));
                cx.subscribe(&guest, |this, _, _: &SessionExpired, cx| {
                    if this.guest.is_some() && !this.client.has_session() {
                        this.sign_out(cx);
                    }
                })
                .detach();
                let canvas = cx.new(|cx| Canvas::new(guest, &target, window, cx));
                cx.subscribe(&canvas, |this, _, _: &CloseCanvas, cx| {
                    this.guest = None;
                    cx.notify();
                })
                .detach();
                cx.subscribe(&canvas, move |this, _, _: &SignInForCanvas, cx| {
                    this.guest = None;
                    this.pending_link = Some(CanvasLink::Guest(target.clone()));
                    this.sign_in(cx);
                })
                .detach();
                self.guest = Some(canvas);
                cx.notify();
            }
            CanvasLink::Project { target, team } => {
                let Some(store) = store else {
                    self.pending_link = Some(CanvasLink::Project { target, team });
                    self.sign_in(cx);
                    return;
                };
                let current = store.read(cx).account.workspace.as_ref().map(|v| &v.key);
                if team.is_none() || team.as_ref().is_some_and(|t| Some(t) == current) {
                    store.update(cx, |_, cx| cx.emit(target));
                    return;
                }
                let client = self.client.clone();
                cx.spawn(async move |this, cx| {
                    let result = shotpoet_core::spawn(async move { client.teams().await }).await;
                    let _ = this.update(cx, |this, cx| {
                        if !Arc::ptr_eq(&store.read(cx).client, &this.client) || !matches!(this.status, Status::SignedIn(_)) {
                            return;
                        }
                        let teams = match result {
                            Ok(Ok(teams)) => teams,
                            Ok(Err(api::Error::Unauthorized)) => return this.sign_out(cx),
                            _ => return toast::error(cx, t("team.switchFailed")),
                        };
                        let Some(workspace) = teams.into_iter().find(|item| Some(&item.key) == team.as_ref()) else {
                            return toast::error(cx, t("canvasLink.teamDenied"));
                        };
                        let root = cx.weak_entity();
                        confirm(
                            cx,
                            Confirm {
                                title: t_with("canvasLink.switchTeam", &[("team", workspace.name)]).into(),
                                text: t("canvasLink.workspaceHint").into(),
                                ok: t("canvasLink.switchTo").into(),
                                danger: false,
                                on_ok: Rc::new(move |_, cx| {
                                    let _ = root.update(cx, |this, cx| {
                                        this.switch_workspace(store.clone(), &workspace.key, cx);
                                        if matches!(this.status, Status::Switching) {
                                            this.pending_link = Some(CanvasLink::Project { target: target.clone(), team: team.clone() });
                                        }
                                    });
                                }),
                            },
                        );
                    });
                })
                .detach();
            }
        }
    }
}
