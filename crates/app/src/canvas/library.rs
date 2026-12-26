//! 选中素材的原件位置随共享索引和资源库状态刷新

use super::*;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct CopyState {
    asset: String,
    revision: u64,
    path: Option<PathBuf>,
    loading: bool,
}

impl Canvas {
    pub(super) fn library_control(&mut self, node: &Value, cx: &mut Context<Self>) -> Option<AnyElement> {
        let out = output(node);
        if !self.owner() || out["status"] != "succeeded" || !out["deletedAt"].is_null() {
            return None;
        }
        let id = out["id"].as_str()?.to_owned();
        let store = self.store.read(cx);
        let local = store.local.clone()?;
        let root = store.root.clone()?;
        let revision = store.library_revision;
        let sync = &store.sync;
        if sync.offline || sync.workspace_changed {
            return Some(
                button::outline("copy-library-offline", t("account.folder.disconnected"))
                    .small()
                    .fill()
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |_, cx| cx.emit(OpenLibrary))))
                    .into_any_element(),
            );
        }
        if self.copy.asset != id || self.copy.revision != revision {
            self.copy = CopyState { asset: id.clone(), revision, loading: true, path: None };
            let asset = id.clone();
            let workspace = local.workspace.clone();
            let directory = root.clone();
            cx.spawn(async move |this, cx| {
                let lookup = asset.clone();
                let path = shotpoet_core::spawn(async move {
                    if workspace.verify(&directory).await.is_ok() {
                        workspace.locate(&lookup, Some(&directory)).await.ok().flatten()
                    } else {
                        None
                    }
                })
                .await
                .ok()
                .flatten();
                let _ = this.update(cx, |this, cx| {
                    if this.copy.revision == revision && this.copy.asset == asset {
                        this.copy.path = path;
                        this.copy.loading = false;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        if let Some(path) = self.copy.path.clone() {
            return Some(
                button::outline("copy-reveal", t("agent.local.reveal"))
                    .small()
                    .fill()
                    .on_click(move |_, _, cx| cx.reveal_path(&path))
                    .into_any_element(),
            );
        }
        let file = out["file"].as_str()?.to_owned();
        let kind = media(node).to_owned();
        let name = self.name.clone();
        let saving = local.saver.saving(&id);
        let label = if saving {
            "account.folder.savingFile"
        } else if local.saver.failed(&id) {
            "common.retry"
        } else {
            "account.folder.saveFile"
        };
        Some(
            button::outline("copy-save", t(label))
                .small()
                .fill()
                .icon("download")
                .disabled(self.copy.loading || saving || sync.limited)
                .on_click(move |_, _, cx| {
                    local.saver.save_copy(root.clone(), name.clone(), id.clone(), kind.clone(), file.clone());
                    toast::show(cx, t("account.folder.queued"), true);
                })
                .into_any_element(),
        )
    }
}
