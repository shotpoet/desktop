//! 本机附件只随当前会话的消息发送

use super::*;
use crate::store::chat::{AttachError, Attached, FileKind, check_attachment};
use shotpoet_core::api::library::{UploadFile, UploadSource};
use std::{io::Read, path::PathBuf, sync::Arc};

const LIMIT: usize = 10;

fn read_attachment(file: UploadFile, id: u64, total: usize, texts: usize) -> Result<Attached, String> {
    let name = file.name;
    let read_error = || t_with("canvasAgent.composer.readFailed", &[("name", name.clone())]);
    let size = match &file.source {
        UploadSource::Bytes(data) => data.len(),
        UploadSource::Path(path) => {
            let info = path.metadata().map_err(|_| read_error())?;
            if !info.is_file() {
                return Err(t("agent.composer.unsupported"));
            }
            usize::try_from(info.len()).map_err(|_| read_error())?
        }
    };
    let kind = check_attachment(&name, size, total, texts).map_err(|error| match error {
        AttachError::Unsupported => t("agent.composer.unsupported"),
        AttachError::TooLarge { mb } => t_with("agent.composer.tooLarge", &[("size", mb.to_string())]),
    })?;
    if size == 0 {
        return Err(t("errors.agent.fileEmpty"));
    }
    let data = match file.source {
        UploadSource::Bytes(data) => data,
        UploadSource::Path(path) => {
            let mut data = Vec::with_capacity(size);
            std::fs::File::open(path).and_then(|file| file.take(size as u64 + 1).read_to_end(&mut data)).map_err(|_| read_error())?;
            if data.len() != size {
                return Err(read_error());
            }
            data
        }
    };
    if kind == FileKind::Text && std::str::from_utf8(&data).is_err() {
        return Err(t("errors.agent.textEncoding"));
    }
    let image = if kind == FileKind::Image { crate::images::decode(data.clone(), None) } else { None };
    Ok(Attached { id, name, kind, data: Arc::new(data), image })
}

fn add_files(incoming: Vec<UploadFile>, mut files: Vec<Attached>) -> (Vec<Attached>, Option<String>) {
    let mut total = files.iter().map(|f| f.data.len()).sum();
    let mut texts = files.iter().filter(|f| f.kind == FileKind::Text).map(|f| f.data.len()).sum();
    let mut error = None;
    for file in incoming {
        if files.len() >= LIMIT {
            error = Some(t_with("canvasAgent.composer.tooMany", &[("count", LIMIT.to_string())]));
            break;
        }
        let id = files.last().map_or(1, |file| file.id + 1);
        match read_attachment(file, id, total, texts) {
            Ok(file) => {
                total += file.data.len();
                if file.kind == FileKind::Text {
                    texts += file.data.len();
                }
                files.push(file);
            }
            Err(message) => {
                error.get_or_insert(message);
            }
        }
    }
    (files, error)
}

impl Canvas {
    pub(super) fn paste_attachment(&mut self, item: &ClipboardItem, cx: &mut Context<Self>) -> bool {
        let Some(files) = self.pasted_files(item, cx) else { return false };
        if !files.is_empty() {
            self.add_attachments(Some(files), cx);
        }
        true
    }

    pub(super) fn attach_files(&mut self, paths: Option<Vec<PathBuf>>, cx: &mut Context<Self>) {
        self.add_attachments(paths.map(|paths| paths.into_iter().map(UploadFile::path).collect()), cx);
    }

    fn add_attachments(&mut self, incoming: Option<Vec<UploadFile>>, cx: &mut Context<Self>) {
        let chat = &self.assistant;
        if !self.can_import(cx)
            || !self.chat_open
            || chat.saving
            || chat.composer.reading
            || chat.menu
            || (chat.current.is_empty() && chat.loading)
        {
            return;
        }
        let Some(editor) = chat.composer.input.as_ref().map(|i| i.entity_id()) else { return };
        let epoch = self.access_epoch;
        let session = chat.current.clone();
        let draft = &mut self.assistant.composer;
        draft.reading = true;
        draft.attachment_request += 1;
        let request = draft.attachment_request;
        let picker = incoming
            .is_none()
            .then(|| cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None }));
        let files = draft.files.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let incoming = match picker {
                Some(picker) => {
                    picker.await.ok().and_then(Result::ok).flatten().map(|paths| paths.into_iter().map(UploadFile::path).collect())
                }
                None => incoming,
            };
            let result = if let Some(incoming) = incoming {
                Some(cx.background_executor().spawn(async move { add_files(incoming, files) }).await)
            } else {
                None
            };
            let _ = this.update(cx, |this, cx| {
                let draft = &this.assistant.composer;
                if this.access_epoch != epoch
                    || !draft.reading
                    || draft.attachment_request != request
                    || draft.input.as_ref().map(|i| i.entity_id()) != Some(editor)
                {
                    return;
                }
                this.assistant.composer.reading = false;
                if this.can_import(cx)
                    && this.assistant.current == session
                    && let Some((files, error)) = result
                {
                    this.assistant.composer.files = files;
                    if let Some(message) = error {
                        toast::error(cx, message);
                    }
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
