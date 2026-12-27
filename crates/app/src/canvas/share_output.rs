//! 图片和视频单个结果的公开分享。链接由当前工作区管理，画布访客不参与

use super::*;
use crate::workspace::overlays::{ShareDialog, ShareTarget};
use std::sync::Arc;

pub(super) struct Dialog {
    source: Rc<Source>,
    view: Entity<ShareDialog>,
}

pub(crate) struct Source {
    canvas: WeakEntity<Canvas>,
    scope: media::Scope,
    asset: media::Asset,
    details: Details,
}

#[derive(PartialEq)]
struct Details {
    file: String,
    title: String,
    model: String,
    ai_generated: bool,
}

fn record(node: &Value) -> &Value {
    if node["kind"] == "asset" { &node["upload"] } else { &node["generation"] }
}

fn details(node: &Value) -> Details {
    let out = output(node);
    let record = record(node);
    let title = [&out["title"], &record["title"]].into_iter().filter_map(Value::as_str).find(|s| !s.is_empty());
    Details {
        file: out["file"].as_str().unwrap_or_default().to_owned(),
        title: title.unwrap_or_default().to_owned(),
        model: if node["kind"] == "asset" || out["uploaded"] == true {
            String::new()
        } else {
            record["model"].as_str().unwrap_or_default().to_owned()
        },
        ai_generated: record["aiGenerated"] == true || out["aiGenerated"] == true,
    }
}

impl Source {
    fn matches(&self, canvas: &Canvas, cx: &App) -> bool {
        !canvas.closing
            && canvas.public_share.as_ref().is_some_and(|dialog| std::ptr::eq(self, dialog.source.as_ref()))
            && self.scope.current(canvas, cx)
            && self.asset.current(canvas)
            && canvas.node(&self.asset.node).is_some_and(|node| details(node) == self.details)
    }

    pub(crate) fn current(&self, cx: &App) -> bool {
        self.canvas.upgrade().is_some_and(|view| self.matches(view.read(cx), cx))
    }

    pub(crate) fn poster(&self, cx: &App) -> Option<Arc<RenderImage>> {
        let view = self.canvas.upgrade()?;
        let canvas = view.read(cx);
        if !self.matches(canvas, cx) {
            return None;
        }
        let node = canvas.node(&self.asset.node)?;
        canvas.video_posters.get(node).map(|poster| poster.image.clone())
    }

    pub(crate) async fn verify(&self, cx: &mut AsyncApp) -> Result<(), Error> {
        let scope = self.scope.clone();
        let snapshot = shotpoet_core::spawn(async move {
            scope.profile().await?;
            scope.snapshot().await
        })
        .await
        .map_err(|_| Error::Server(t("share.loadFailed")))?;
        self.canvas
            .update(cx, |canvas, cx| {
                if !self.matches(canvas, cx) {
                    return Err(Error::WorkspaceGone);
                }
                let same = snapshot
                    .as_ref()
                    .ok()
                    .and_then(|snapshot| canvas.media_source(snapshot, &self.asset.node))
                    .is_some_and(|node| details(node) == self.details);
                self.asset.verify(canvas, snapshot, cx)?;
                if !same {
                    canvas.load(true, cx);
                    return Err(Error::Server(t("canvas.history.changed")));
                }
                Ok(())
            })
            .unwrap_or(Err(Error::WorkspaceGone))
    }
}

impl Canvas {
    pub(in crate::canvas) fn share_output(&mut self, asset: media::Asset, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.public_share.is_some() || media::Asset::selected(self).as_ref() != Some(&asset) {
            return;
        }
        let Some(node) = self.node(&asset.node) else { return };
        let out = output(node);
        if !matches!(media(node), "image" | "video") || out["kind"] == "audio" {
            return;
        }
        let scope = media::Scope::new(self, cx);
        if !scope.current(self, cx) {
            return;
        }
        let source = Rc::new(Source { canvas: cx.weak_entity(), scope, asset, details: details(node) });
        let target = ShareTarget {
            asset: Some(source.asset.id.clone()),
            title: source.details.title.clone(),
            image: preview(node).map(str::to_owned),
            video: (media(node) == "video").then(|| out["video"].as_str().unwrap_or(&source.details.file).to_owned()),
            model: (!source.details.model.is_empty()).then(|| self.info_model(record(node), cx)),
            has_original: !source.details.file.is_empty(),
            ai_generated: source.details.ai_generated,
            source: Some(source.clone()),
            ..Default::default()
        };
        self.panel = None;
        self.playback.clear(cx);
        self.pause_cut(cx);
        let view = cx.new(|cx| ShareDialog::new(self.store.clone(), target, window, cx));
        cx.subscribe_in(&view, window, |this, view, _: &DismissEvent, window, cx| {
            if this.public_share.as_ref().is_some_and(|d| d.view == *view) {
                this.public_share = None;
                this.focus.focus(window, cx);
                cx.notify();
            }
        })
        .detach();
        self.public_share = Some(Dialog { source, view });
        cx.notify();
    }

    pub(super) fn public_share_view(&mut self, cx: &mut Context<Self>) -> Option<Entity<ShareDialog>> {
        let dialog = self.public_share.as_ref()?;
        if dialog.source.matches(self, cx) {
            return Some(dialog.view.clone());
        }
        self.public_share = None;
        None
    }
}
