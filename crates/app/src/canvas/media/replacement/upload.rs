//! 替换用的本机文件只在核对当前登录身份、画布访问及原节点之后上传

use super::*;
use crate::store::chat::FileKind;
use crate::ui::dialog;
use shotpoet_core::api::library::UPLOAD_ACCEPT;

#[derive(Clone)]
pub(super) enum Source {
    Library(String),
    Local(UploadFile),
}

fn failure(error: &Error) -> String {
    match error {
        Error::Status { status: 500.., .. } => t("errors.http.internal"),
        Error::RateLimited { .. } => t("errors.http.tooManyRequests"),
        _ => crate::store::chat::failure_text(error, &t("canvas.node.replaceFailed")),
    }
}

impl Canvas {
    pub(in crate::canvas) fn replace_file(&mut self, cx: &mut Context<Self>) {
        let Some(expected) = self.take_replacement(cx) else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t("canvas.node.replace").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.first() else { return };
            let file = UploadFile::path(path);
            let mime = FileKind::mime(&file.name);
            let _ = this.update(cx, |this, cx| {
                if !this.can_import(cx) || !expected.scope.current(this, cx) {
                    return;
                }
                if !UPLOAD_ACCEPT.contains(&mime.as_str()) || !mime.starts_with(&format!("{}/", expected.kind)) {
                    return toast::error(cx, t(&format!("canvas.node.replaceFormats.{}", expected.kind)));
                }
                this.confirm_upload(expected, Source::Local(file.with_mime(mime)), cx);
            });
        })
        .detach();
    }

    pub(super) fn confirm_upload(&mut self, expected: Replacement, source: Source, cx: &mut Context<Self>) {
        if !expected.selected(self, cx) || self.busy {
            return toast::error(cx, t("canvasReplace.changed"));
        }
        let mut warnings = Vec::new();
        if self.node(&expected.id).is_some_and(|node| array(&node["versions"]).len() > 1) {
            warnings.push(t("canvasReplace.history"));
        }
        if expected.drops_images(self) {
            warnings.push(t("canvasReplace.video"));
        }
        if warnings.is_empty() {
            return self.apply_upload(expected, source, cx);
        }
        let target = cx.weak_entity();
        dialog::confirm(
            cx,
            dialog::Confirm {
                title: t("canvas.node.replace").into(),
                text: warnings.join("\n").into(),
                ok: t("canvas.node.replace").into(),
                danger: true,
                on_ok: Rc::new(move |_, cx| {
                    let _ = target.update(cx, |this, cx| this.apply_upload(expected.clone(), source.clone(), cx));
                }),
            },
        );
    }

    fn apply_upload(&mut self, mut expected: Replacement, source: Source, cx: &mut Context<Self>) {
        if !self.can_import(cx) || !expected.selected(self, cx) || self.busy {
            return toast::error(cx, t("canvasReplace.changed"));
        }
        let file = match source {
            Source::Library(asset) => return self.replace_content(expected, asset, cx),
            Source::Local(file) => file,
        };
        let slot = self.slots.take(&expected.id, Op::Replace);
        cx.notify();
        let epoch = self.access_epoch;
        cx.spawn(async move |this, cx| {
            let scope = expected.scope.clone();
            let snapshot = shotpoet_core::spawn(async move { scope.snapshot().await }).await;
            let Ok(upload) = this.update(cx, |this, cx| {
                if !expected.scope.current(this, cx) {
                    return false;
                }
                let snapshot = snapshot.unwrap_or_else(|_| Err(Error::Server(t("canvas.node.replaceFailed"))));
                if matches!(snapshot, Err(Error::Unauthorized)) {
                    this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                }
                match this.check_media_access(snapshot, cx) {
                    Ok(s) if expected.current(this, cx) && !expected.unsaved(this) && expected.matches(&s) => {
                        toast::show(cx, t_with("library.tile.uploading", &[("name", file.name.clone())]), false);
                        return true;
                    }
                    Ok(_) => {
                        this.load(true, cx);
                        toast::error(cx, t("canvasReplace.changed"));
                    }
                    Err(e) => toast::error(cx, failure(&e)),
                }
                false
            }) else {
                return;
            };
            let result = if upload {
                let client = expected.scope.client.clone();
                Some(
                    shotpoet_core::spawn(async move {
                        imports::check_media(&file).await?;
                        client.upload(&file).await
                    })
                    .await,
                )
            } else {
                None
            };
            // 其他节点的写入进行中时等它结束，再提交这次替换
            while this.update(cx, |this, _| this.access_epoch == epoch && this.busy).unwrap_or_default() {
                cx.background_executor().timer(Duration::from_millis(60)).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.access_epoch != epoch {
                    return;
                }
                drop(slot);
                let Some(result) = result else {
                    this.cancel_close();
                    cx.notify();
                    return;
                };
                if matches!(result, Ok(Err(Error::Unauthorized))) {
                    this.store.update(cx, |_, cx| cx.emit(SessionExpired));
                }
                if !expected.scope.current(this, cx) || matches!(result, Ok(Err(Error::Unauthorized | Error::WorkspaceGone))) {
                    return this.deny_access(cx);
                }
                let error = match result {
                    Ok(Ok(item))
                        if !item.output.id.is_empty()
                            && item.output.deleted_at.is_none()
                            && item.output.status == "succeeded"
                            && json!(item.kind) == expected.kind =>
                    {
                        this.save_uploaded(&item, cx);
                        if expected.settled(this, cx) {
                            expected.uploaded = true;
                            this.replace_content(expected, item.output.id, cx);
                            None
                        } else {
                            Some(t("canvasReplace.uploaded"))
                        }
                    }
                    Ok(Err(e)) => Some(failure(&e)),
                    _ => Some(t("canvas.node.replaceFailed")),
                };
                if let Some(message) = error {
                    this.cancel_close();
                    toast::error(cx, message);
                } else if this.closing {
                    this.close(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }
}
