//! 公开链接只在打开的作品和工作区内生效，写入前核对当前链接和权限

use super::*;
use shotpoet_core::api::{Client, Error};

#[derive(Clone, Copy)]
pub(super) enum LinkOp {
    Load,
    Save { download: Option<bool>, declared: Option<bool> },
    Revoke,
}

fn failed() -> Error {
    Error::Server(t("share.failed"))
}

async fn declaration_required(client: &Client) -> Result<bool, Error> {
    match client.site().host_str() {
        Some("shotpoet.com" | "www.shotpoet.com") => Ok(true),
        Some("shotpoet.ai" | "www.shotpoet.ai") => Ok(false),
        _ => {
            let config: serde_json::Value = client.get("/api/site-config").await?;
            match config["legalVariant"].as_str() {
                Some("com") => Ok(true),
                Some("ai") => Ok(false),
                _ => Err(failed()),
            }
        }
    }
}

fn signature(link: &ShareLink) -> (&str, bool, bool, bool) {
    (&link.token, link.has_original, link.allow_download, link.ai_declared)
}

impl ShareDialog {
    pub(super) fn current(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        !self.closed
            && !self.suspended
            && !self.refresh
            && !self.client.workspace_gone()
            && !self.client.is_canvas_guest()
            && Arc::ptr_eq(&self.client, &store.client)
            && self.target.source.as_ref().is_none_or(|s| s.current(cx))
    }

    pub(super) fn close(&mut self, cx: &mut Context<Self>) {
        self.closed = true;
        cx.emit(DismissEvent);
    }

    pub(super) fn on_activation(&mut self, active: bool, cx: &mut Context<Self>) {
        if self.target.asset.is_none() || self.closed {
            return;
        }
        self.suspended = !active;
        self.refresh = true;
        if active && !self.busy {
            self.request(LinkOp::Load, cx);
        }
        cx.notify();
    }

    pub(super) fn can_declare(&self) -> bool {
        self.com && self.target.model.is_none() && !self.target.ai_generated
    }

    pub(super) fn original(&self) -> bool {
        match &self.link {
            Link::Ready(link) => link.has_original,
            Link::None => self.target.has_original,
            _ => false,
        }
    }

    pub(super) fn toggle(&mut self, download: bool, value: bool, cx: &mut Context<Self>) {
        if self.busy || !self.current(cx) || (download && !self.original()) || (!download && !self.can_declare()) {
            return;
        }
        if matches!(self.link, Link::Ready(_)) {
            self.request(LinkOp::Save { download: download.then_some(value), declared: (!download).then_some(value) }, cx);
        } else if matches!(self.link, Link::None) {
            if download {
                self.download = value;
            } else {
                self.declared = value;
            }
            cx.notify();
        }
    }

    pub(super) fn create(&mut self, cx: &mut Context<Self>) {
        if matches!(self.link, Link::None) {
            let download = Some(self.original() && self.download);
            let declared = self.can_declare().then_some(self.declared);
            self.request(LinkOp::Save { download, declared }, cx);
        }
    }

    pub(super) fn request(&mut self, action: LinkOp, cx: &mut Context<Self>) {
        let Some(asset) = self.target.asset.clone() else { return };
        if self.client.workspace_gone() || self.client.is_canvas_guest() {
            self.close(cx);
            return;
        }
        let loading = matches!(action, LinkOp::Load);
        if self.busy || self.suspended || self.closed || (!loading && !self.current(cx)) {
            return;
        }
        let before = match &self.link {
            Link::Ready(link) => Some(link.clone()),
            _ if matches!(action, LinkOp::Revoke) => return,
            _ => None,
        };
        let client = self.client.clone();
        let source = self.target.source.clone();
        let was_com = self.com;
        if loading {
            self.link = Link::Loading;
        }
        self.busy = true;
        self.refresh = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = async {
                let reader = client.clone();
                let id = asset.clone();
                let (com, link) = shotpoet_core::spawn(async move {
                    let com = declaration_required(&reader).await?;
                    let link = reader.share_link(&id).await?;
                    Ok::<_, Error>((com, link))
                })
                .await
                .map_err(|_| failed())??;
                if let Some(source) = &source {
                    source.verify(cx).await?;
                }
                if loading {
                    return Ok((com, link, false));
                }
                if com != was_com || before.as_ref().map(signature) != link.as_ref().map(signature) {
                    return Ok((com, link, true));
                }
                if !this.update(cx, |dialog, cx| dialog.current(cx)).unwrap_or(false) {
                    return Err(Error::WorkspaceGone);
                }
                let saved = shotpoet_core::spawn(async move {
                    match action {
                        LinkOp::Save { download, declared } => {
                            client.save_share(&asset, download, declared).await?.map(Some).ok_or_else(failed)
                        }
                        LinkOp::Revoke => client.revoke_share(&asset).await.map(|_| None),
                        LinkOp::Load => unreachable!(),
                    }
                })
                .await
                .map_err(|_| failed())??;
                if let Some(source) = &source {
                    source.verify(cx).await?;
                }
                Ok((com, saved, false))
            }
            .await;
            let _ = this.update(cx, |dialog, cx| {
                dialog.busy = false;
                cx.notify();
                if dialog.suspended {
                    return;
                }
                if dialog.refresh {
                    dialog.request(LinkOp::Load, cx);
                    return;
                }
                if !dialog.current(cx) {
                    dialog.close(cx);
                    return;
                }
                match result {
                    Ok((com, link, changed)) => {
                        dialog.com = com;
                        dialog.link = link.map_or(Link::None, Link::Ready);
                        if !loading || matches!(dialog.link, Link::Ready(_)) || was_com != com {
                            dialog.download = false;
                            dialog.declared = false;
                        }
                        if changed {
                            crate::ui::toast::error(cx, t("share.changed"));
                        } else if matches!(action, LinkOp::Revoke) {
                            crate::ui::toast::show(cx, t("share.revoked"), true);
                        }
                    }
                    Err(error) => {
                        dialog.link = Link::Failed(if loading { "share.loadFailed" } else { "share.failed" });
                        if matches!(error, Error::Unauthorized) {
                            dialog.store.update(cx, |_, cx| cx.emit(crate::store::SessionExpired));
                        } else if !loading {
                            crate::ui::toast::error(cx, crate::store::start::error_text(&error, "share.failed"));
                        }
                    }
                }
            });
        })
        .detach();
    }
}
