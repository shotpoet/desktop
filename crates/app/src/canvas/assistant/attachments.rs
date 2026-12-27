//! 本机附件只随当前会话的消息发送

use super::*;
use crate::store::chat::{AttachError, Attached, FileKind, check_attachment};
use std::{path::PathBuf, sync::Arc};

const LIMIT: usize = 10;

fn add_files(paths: Vec<PathBuf>, mut files: Vec<Attached>) -> Result<Vec<Attached>, String> {
    if files.len() + paths.len() > LIMIT {
        return Err(t_with("canvasAgent.composer.tooMany", &[("count", LIMIT.to_string())]));
    }
    let mut total = files.iter().map(|f| f.data.len()).sum();
    let mut texts = files.iter().filter(|f| f.kind == FileKind::Text).map(|f| f.data.len()).sum();
    for path in paths {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let read_error = || t_with("canvasAgent.composer.readFailed", &[("name", name.clone())]);
        let info = path.metadata().map_err(|_| read_error())?;
        if !info.is_file() {
            return Err(t("agent.composer.unsupported"));
        }
        let kind = check_attachment(&name, info.len() as usize, total, texts).map_err(|error| match error {
            AttachError::Unsupported => t("agent.composer.unsupported"),
            AttachError::TooLarge { mb } => t_with("agent.composer.tooLarge", &[("size", mb.to_string())]),
        })?;
        let data = std::fs::read(&path).map_err(|_| read_error())?;
        if data.len() as u64 != info.len() {
            return Err(read_error());
        }
        total += data.len();
        if kind == FileKind::Text {
            texts += data.len();
        }
        let image = if kind == FileKind::Image { crate::images::decode(data.clone(), None) } else { None };
        let id = files.last().map_or(1, |file| file.id + 1);
        files.push(Attached { id, name, kind, data: Arc::new(data), image });
    }
    Ok(files)
}

impl Canvas {
    pub(super) fn attach_files(&mut self, paths: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        if !self.owner() || self.assistant.saving || self.assistant.composer.reading || self.assistant.menu {
            return;
        }
        let Some(editor) = self.assistant.composer.input.as_ref().map(|i| i.entity_id()) else { return };
        self.assistant.composer.reading = true;
        let picker = paths
            .is_none()
            .then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None }));
        let files = self.assistant.composer.files.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let paths = match picker {
                Some(picker) => picker.await.ok().and_then(Result::ok).flatten(),
                None => paths,
            };
            let result = if let Some(paths) = paths {
                Some(cx.background_executor().spawn(async move { add_files(paths, files) }).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                if !this.owner() || this.assistant.composer.input.as_ref().map(|i| i.entity_id()) != Some(editor) {
                    return;
                }
                this.assistant.composer.reading = false;
                match result {
                    Some(Ok(files)) => this.assistant.composer.files = files,
                    Some(Err(error)) => toast::error(cx, error),
                    None => {}
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn attachments(&self, p: Palette, cx: &mut Context<Self>) -> AnyElement {
        let editing = !self.assistant.saving && !self.assistant.composer.reading;
        div()
            .id("canvas-chat-files")
            .max_h(px(76.))
            .overflow_y_scroll()
            .child(div().h_flex().flex_wrap().gap(px(5.)).children(self.assistant.composer.files.iter().map(|file| {
                let id = file.id;
                let glyph = match file.kind {
                    FileKind::Image => "type-image",
                    FileKind::Video => "type-video",
                    FileKind::Audio => "music",
                    FileKind::Text => "text",
                };
                div()
                    .id(("assistant-file", id as usize))
                    .h_flex()
                    .items_center()
                    .rounded(px(8.))
                    .gap(px(4.))
                    .max_w(px(142.))
                    .p(px(5.))
                    .bg(p.surface)
                    .t_caption()
                    .tooltip(tooltip::text(t_with("agent.composer.remove", &[("name", file.name.clone())])))
                    .when_some(file.image.clone(), |d, im| d.child(img(im).size(px(20.)).object_fit(ObjectFit::Cover).rounded(px(4.))))
                    .when(file.image.is_none(), |d| d.child(icon(glyph, 14, p.secondary)))
                    .child(div().min_w_0().truncate().child(file.name.clone()))
                    .child(icon("close", 12, p.secondary))
                    .when(editing, |d| {
                        d.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                            this.assistant.composer.files.retain(|f| f.id != id);
                            cx.notify();
                        }))
                    })
            })))
            .into_any_element()
    }
}
