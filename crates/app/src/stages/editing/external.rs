//! 工作台与画布上的外部剪辑操作

use std::path::PathBuf;

use shotpoet_editor::Material;
use shotpoet_exporter::CancellationToken;

use super::{
    widgets::{Tip as _, tool_button},
    *,
};
use crate::{
    editors::{Outcome, Project, Settings, Tool},
    i18n::t_with,
    ui::{button, dialog, toast},
};

pub(super) struct Transfer {
    tool: Tool,
    message: String,
    cancel: Option<CancellationToken>,
    _watch: Task<()>,
    project: Option<PathBuf>,
    failed: bool,
}

impl Drop for Transfer {
    fn drop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }
}

impl EditingStage {
    fn sending(&self) -> bool {
        self.transfer.as_ref().is_some_and(|job| job.cancel.is_some())
    }

    pub(crate) fn leave_warning(&self) -> Option<String> {
        let job = self.transfer.as_ref().filter(|job| job.cancel.is_some())?;
        Some(job.tool.text("editors.leave", &[]))
    }

    pub(super) fn editor_actions(
        &self,
        export: Stateful<Div>,
        ready: bool,
        narrow: bool,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let tool = cx.global::<Settings>().tool;
        if tool == Tool::ShotPoet {
            return export.into_any_element();
        }
        let enabled = ready && !self.sending();
        let compact = self.bounds_of("body").is_some_and(|bounds| f32::from(bounds.size.width) < 480.);
        let action = div()
            .id("external-editor")
            .h_flex()
            .h(px(32.))
            .items_center()
            .gap_2()
            .px(px(if compact { 7. } else { 12. }))
            .rounded_full()
            .bg(p.accent)
            .text_color(p.inverse)
            .t_body_strong()
            .whitespace_nowrap()
            .tip(tool.action())
            .when(!narrow || compact, |d| d.child(icon("agent-editing", 18, p.inverse)))
            .when(!compact, |d| d.child(if narrow { tool.label() } else { tool.action() }))
            .when(!enabled, |d| d.opacity(0.48))
            .when(enabled, |d| {
                d.cursor_pointer().hover(|s| s.opacity(0.9)).on_click(cx.listener(|this, _, _, cx| this.request_editor(None, cx)))
            });
        div().h_flex().flex_none().gap_2().items_center().child(action).child(export).into_any_element()
    }

    pub(crate) fn request_editor(&mut self, selection: Option<Vec<Material>>, cx: &mut Context<Self>) {
        let settings = cx.global::<Settings>().clone();
        if settings.tool == Tool::ShotPoet || self.sending() {
            return;
        }
        let store = self.store.read(cx);
        let Some(board) = &store.board else { return };
        let from_canvas = selection.is_some();
        let (name, timeline) = if let Some(clips) = selection {
            (board.project.name.clone(), Project::selection(clips))
        } else if let Some(edit) = store.current_edit() {
            (format!("{} - {}", board.project.name, edit.name), edit.timeline)
        } else {
            return;
        };
        let count: usize = timeline.tracks.iter().map(|track| track.items.len()).sum();
        if count == 0 {
            toast::error(cx, t("editors.empty"));
            return;
        }
        let format = store.cut_format(board, &store.editing_scope(), &timeline);
        let key = store.project.clone();
        let view = cx.weak_entity();
        let hint = if settings.tool == Tool::Jianying { "editors.confirmJianying" } else { "editors.confirmConcat" };
        dialog::confirm(
            cx,
            dialog::Confirm {
                title: settings.tool.action().into(),
                text: t_with(hint, &[("name", name.clone()), ("count", count.to_string())]).into(),
                ok: t("editors.send").into(),
                danger: false,
                on_ok: Rc::new(move |_, cx| {
                    let _ = view.update(cx, |this, cx| {
                        if this.sending() || this.store.read(cx).project != key || *cx.global::<Settings>() != settings {
                            return;
                        }
                        this.send_project(settings.clone(), name.clone(), timeline.clone(), from_canvas, format.clone(), cx);
                    });
                }),
            },
        );
    }

    fn send_project(
        &mut self,
        settings: Settings,
        name: String,
        timeline: Timeline,
        selection: bool,
        format: crate::store::EditFormat,
        cx: &mut Context<Self>,
    ) {
        let store = self.store.read(cx);
        let Some(materials) = store.materials() else { return };
        let access = store.media_files();
        let cancel = CancellationToken::new();
        let initial = t("editors.starting");
        let (progress, mut status) = tokio::sync::watch::channel(initial.clone());
        let tool = settings.tool;
        let stop = cancel.clone();
        self.store.update(cx, |s, cx| s.pause_preview(cx));

        let task = shotpoet_core::spawn(async move {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => Ok(None),
                _ = access.revoked() => Ok(None),
                result = async {
                    let project = Project::prepare(name, timeline, selection, format, materials, &progress).await?;
                    progress.send_replace(t("editors.connecting"));
                    let outcome = settings.send(&project, &progress).await?;
                    let launched = if let Outcome::Concat(path) = &outcome {
                        settings.open_concat(path).await.is_ok()
                    } else {
                        true
                    };
                    anyhow::Ok(Some((outcome, launched)))
                } => result,
            }
        });
        let watch = cx.spawn(async move |this, cx| {
            while status.changed().await.is_ok() {
                let message = status.borrow_and_update().clone();
                if this
                    .update(cx, |this, cx| {
                        if let Some(job) = &mut this.transfer {
                            job.message = message;
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    return;
                }
            }
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let Some(job) = &mut this.transfer else { return };
                job.cancel = None;
                match result {
                    Ok(Ok(Some((Outcome::Concat(path), opened)))) => {
                        job.message = t(if opened { "editors.concatDone" } else { "editors.openFailed" });
                        job.project = Some(path);
                        job.failed = !opened;
                    }
                    Ok(Ok(Some((Outcome::Jianying(message), _)))) => job.message = message,
                    Ok(Ok(None)) => job.message = t(if job.tool == Tool::Jianying { "editors.stopped" } else { "editors.cancelled" }),
                    Ok(Err(error)) => {
                        job.failed = true;
                        job.message = error.to_string();
                    }
                    Err(_) => {
                        job.failed = true;
                        job.message = t("editors.closed");
                    }
                }
                cx.notify();
            });
        });
        self.transfer = Some(Transfer { tool, message: initial, cancel: Some(stop), _watch: watch, project: None, failed: false });
        cx.notify();
    }

    pub(super) fn transfer_status(&self, p: Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let job = self.transfer.as_ref()?;
        let color = if job.failed { p.warning } else { p.secondary };
        let mut row = div().h_flex().items_center().gap_2().h(px(36.)).flex_none().px_3().bg(p.surface_hover).child(
            div()
                .id("editor-progress")
                .flex_1()
                .min_w_0()
                .truncate()
                .t_caption()
                .text_color(color)
                .tip(job.message.clone())
                .child(job.message.clone()),
        );
        if let Some(path) = job.project.clone() {
            row = row.child(button::outline("show-concat", t("editors.reveal")).small().on_click(move |_, _, cx| cx.reveal_path(&path)));
        }
        if let Some(cancel) = job.cancel.clone() {
            let label = t(if job.tool == Tool::Jianying { "editors.stop" } else { "common.cancel" });
            row = row.child(button::outline("stop-editor", label).small().on_click(move |_, _, _| cancel.cancel()));
        } else {
            row = row.child(tool_button("dismiss-editor", "close", t("common.close"), None, false, false, p).on_click(cx.listener(
                |this, _, _, cx| {
                    this.transfer = None;
                    cx.notify();
                },
            )));
        }
        Some(row.into_any_element())
    }
}
