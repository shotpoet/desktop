//! 分享链接的权限、复制与撤销

use crate::i18n::t_with;
use shotpoet_core::api::{
    Error,
    canvas_live::{Access, Link, Share},
};

use super::*;
use crate::ui::{
    button,
    popup::{self, Align, BoundsCell, Place, Side},
    segmented::segmented,
    toast,
};

#[derive(Default)]
pub(super) struct Sharing {
    pub(super) open: bool,
    opening: u64,
    target: BoundsCell,
    busy: bool,
    failed: bool,
    link: Option<Share>,
    access: Access,
}

#[derive(Clone, Copy)]
enum Request {
    Refresh,
    Copy,
    Save(Access),
    Revoke,
}

enum Outcome {
    Done,
    Changed,
    Failed,
}

fn identity(share: &Share) -> (String, Access) {
    (share.token.clone(), share.access)
}

impl Request {
    async fn run(self, room: Connection, expected: Option<(String, Access)>) -> Result<(Option<Share>, Outcome), Error> {
        // 成员端不会收到其他成员改动访客链接的通知
        let current = room.link(Link::Read).await?;
        if matches!(self, Self::Refresh) {
            return Ok((current, Outcome::Done));
        }
        if current.as_ref().map(identity) != expected {
            return Ok((current, Outcome::Changed));
        }
        let action = match self {
            Self::Save(access) => Link::Save(access),
            Self::Revoke => Link::Revoke,
            Self::Copy | Self::Refresh => return Ok((current, Outcome::Done)),
        };
        let latest = match room.link(action).await {
            Ok(value) => value,
            // 断网时请求可能已生效，仅重新读取，避免重复创建或撤销
            Err(Error::Network(_) | Error::Decode(_) | Error::Status { status: 408 | 500.., .. }) => room.link(Link::Read).await?,
            Err(error) => return Err(error),
        };
        let outcome = match (action, latest.as_ref()) {
            (Link::Revoke, None) => Outcome::Done,
            (Link::Save(wanted), Some(link))
                if link.access == wanted && expected.as_ref().is_none_or(|(token, _)| *token == link.token) =>
            {
                Outcome::Done
            }
            _ if latest.as_ref().map(identity) == expected => Outcome::Failed,
            _ => Outcome::Changed,
        };
        Ok((latest, outcome))
    }
}

impl Canvas {
    fn request_link(&mut self, action: Request, cx: &mut Context<Self>) {
        let Some(room) = self.room.connection.clone() else { return };
        if !self.owner() || !self.room.sharing.open || self.room.sharing.busy {
            return;
        }
        let panel = &mut self.room.sharing;
        let opening = panel.opening;
        panel.busy = true;
        panel.failed = false;
        if matches!(action, Request::Refresh) {
            panel.link = None;
            panel.access = Access::View;
        }
        let expected = panel.link.as_ref().map(identity);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = shotpoet_core::spawn(action.run(room, expected)).await;
            let _ = this.update(cx, |this, cx| {
                if !this.owner() {
                    return;
                }
                let panel = &mut this.room.sharing;
                panel.busy = false;
                match result {
                    Ok(Ok((link, outcome))) => {
                        panel.access = link.as_ref().map_or(Access::View, |share| share.access);
                        panel.link = link;
                        match outcome {
                            Outcome::Changed => toast::error(cx, t("canvasCollab.shareChanged")),
                            Outcome::Failed => toast::error(cx, t("share.failed")),
                            Outcome::Done if matches!(action, Request::Revoke) => toast::show(cx, t("share.revoked"), true),
                            Outcome::Done if matches!(action, Request::Copy) && panel.open && panel.opening == opening => {
                                if let Some(share) = &panel.link {
                                    let mut url = this.store.read(cx).client.site().clone();
                                    url.set_path(&format!("/c/{}", share.token));
                                    cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
                                    toast::show(cx, t("menu.linkCopied"), true);
                                }
                            }
                            Outcome::Done => {}
                        }
                    }
                    failure => {
                        panel.link = None;
                        panel.failed = true;
                        if !matches!(action, Request::Refresh) {
                            toast::error(cx, t("canvasCollab.shareUnknown"));
                        }
                        if let Ok(Err(err)) = failure {
                            this.check_room_access(&err, cx);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn share_button(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let panel = &self.room.sharing;
        let mut trigger = action("canvas-share", "share", "canvas.share.title", p).relative().child(panel.target.track()).on_click(
            cx.listener(|this, _, _, cx| {
                this.room.sharing.open = true;
                this.room.sharing.opening += 1;
                if this.realtime() {
                    this.request_link(Request::Refresh, cx);
                }
                cx.notify();
            }),
        );
        if panel.open {
            let content = self.share_panel(cx);
            let this = cx.weak_entity();
            let popup = popup::popup(window, cx, panel.target.get(), Place::new(Side::Below, Align::End, 12.), content, move |_, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.room.sharing.open = false;
                    cx.notify();
                });
            });
            trigger = trigger.bg(p.surface_hover).child(popup);
        }
        trigger.into_any_element()
    }

    fn share_panel(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = cx.theme();
        let panel = &self.room.sharing;
        let mut body = div()
            .w(px(360.))
            .v_flex()
            .p(px(16.))
            .gap(px(12.))
            .rounded(px(16.))
            .bg(p.surface)
            .text_color(p.primary)
            .shadow(p.popover())
            .child(div().t_body_strong().child(t("canvas.share.title")));
        let store = self.store.read(cx);
        if let Some(team) = &store.account.workspace {
            let mut url = store.client.site().clone();
            url.set_path(&format!("/canvas/{}", self.slug));
            url.query_pairs_mut().clear().append_pair("team", &team.key);
            body = body
                .child(div().t_caption().text_color(p.tertiary).child(t_with("canvasLink.teamShared", &[("team", team.name.clone())])))
                .child(button::outline("canvas-members", t("account.team.membership")).icon("group").fill().on_click(cx.listener(
                    |this, _, _, cx| {
                        this.room.sharing.open = false;
                        this.open_team(cx);
                    },
                )))
                .child(button::outline("canvas-copy-team", t("canvasLink.copyTeam")).icon("copy").fill().on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(url.to_string()));
                    toast::show(cx, t("menu.linkCopied"), true);
                }));
            if !self.realtime() {
                return body.into_any_element();
            }
            body = body.child(div().border_t_1().border_color(p.border).pt(px(12.)).t_body_strong().child(t("canvasLink.guestLink")));
        }
        if panel.failed {
            return body
                .child(
                    div().h_flex().gap(px(12.)).items_center().child(div().flex_1().t_caption().child(t("share.loadFailed"))).child(
                        button::outline("canvas-share-retry", t("common.retry"))
                            .small()
                            .on_click(cx.listener(|this, _, _, cx| this.request_link(Request::Refresh, cx))),
                    ),
                )
                .into_any_element();
        }
        let this = cx.weak_entity();
        let tabs = segmented(
            "canvas-share-access",
            vec![(Access::View, t("canvas.share.view").into()), (Access::Edit, t("canvas.share.edit").into())],
            &panel.access,
            cx,
            move |wanted, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    let state = &mut this.room.sharing;
                    if !state.busy && state.access != wanted {
                        if state.link.is_some() {
                            this.request_link(Request::Save(wanted), cx);
                        } else {
                            state.access = wanted;
                            cx.notify();
                        }
                    }
                });
            },
        )
        .into_any_element();
        body = body.child(tabs).child(div().t_caption().text_color(p.secondary).child(t(if panel.access == Access::Edit {
            "canvas.share.editHint"
        } else {
            "canvas.share.viewHint"
        })));
        if let Some(share) = &panel.link {
            let mut url = store.client.site().clone();
            url.set_path(&format!("/c/{}", share.token));
            let link = url.to_string();
            body = body
                .child(
                    div()
                        .h_flex()
                        .gap(px(8.))
                        .h(px(44.))
                        .pl(px(12.))
                        .pr(px(4.))
                        .items_center()
                        .bg(p.background)
                        .rounded(px(12.))
                        .child(div().min_w_0().flex_1().t_body().truncate().child(link))
                        .child(
                            button::primary("canvas-share-copy", t("share.copy"))
                                .disabled(panel.busy)
                                .on_click(cx.listener(|this, _, _, cx| this.request_link(Request::Copy, cx))),
                        ),
                )
                .child(
                    div().child(
                        button::outline("canvas-share-revoke", t("canvas.share.revoke"))
                            .small()
                            .busy(panel.busy)
                            .on_click(cx.listener(|this, _, _, cx| this.request_link(Request::Revoke, cx))),
                    ),
                );
        } else {
            body = body.child(
                button::primary("canvas-share-create", t("canvas.share.create"))
                    .fill()
                    .busy(panel.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.request_link(Request::Save(this.room.sharing.access), cx))),
            );
        }
        body.into_any_element()
    }
}
