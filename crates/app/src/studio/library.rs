//! 复用工作台和画布的素材索引，原件由当前工作区的下载器解析

use std::{collections::HashSet, path::PathBuf};

use anyhow::{Context as _, Result};
use gpui_kit::component::scroll::ScrollableElement as _;
use sha2::{Digest, Sha256};
use shotpoet_editor::{Item, SourceKind};

use super::*;
use crate::{
    store::{Material, material_of},
    ui::icon,
};

#[derive(Default)]
pub(super) struct Library {
    pub visible: bool,
    entries: Vec<Entry>,
    selected: HashSet<usize>,
    cursor: Option<usize>,
    scroll: ScrollHandle,
    added: HashSet<String>,
    pending: Option<Task<()>>,
    error: Option<String>,
}

#[derive(Clone)]
struct Entry {
    item: Item,
    file: Material,
    label: String,
    poster: String,
    kind: SourceKind,
    duration: f64,
}

fn entries(store: &AppStore) -> Vec<Entry> {
    let Some(board) = &store.board else { return Vec::new() };
    let mut entries = Vec::new();
    let mut seen = HashSet::new();
    let mut collect = |item: Item, label: String| {
        let Some(file) = material_of(board, &item) else { return };
        let Some(info) = board.source_of(&item) else { return };
        if file.id.is_empty() || !seen.insert(file.id.clone()) {
            return;
        }
        entries.push(Entry { item, file, label, poster: info.src, kind: info.kind, duration: info.duration });
    };
    for clip in &store.canvas_clips {
        let label = store.clip_title(&clip.item).unwrap_or_default().to_owned();
        collect(clip.item.clone(), label);
    }
    if store.canvas_board.is_none() {
        for shot in &board.shots {
            for media in &shot.media {
                let item = Item { shot: Some(shot.key.clone()), media: Some(media.key.clone()), ..Item::default() };
                collect(item, format!("{:02} {} · V{}", shot.number, shot.name.trim(), media.number));
            }
        }
    }
    for upload in &board.uploads {
        if matches!(upload.output.kind.as_str(), "audio" | "video" | "image") {
            collect(Item { upload: Some(upload.output.id.clone()), ..Item::default() }, upload.display_name().to_owned());
        }
    }
    for upload in &store.editing.audios {
        collect(Item { upload: Some(upload.output.id.clone()), ..Item::default() }, upload.display_name().to_owned());
    }
    entries
}

impl Entry {
    fn install(self, root: &std::path::Path, source: &std::path::Path, cancel: &CancellationToken) -> Result<PathBuf> {
        let key = format!("{:x}", Sha256::digest(self.file.id.as_bytes()));
        let dir = root.join("Imports").join(&key);
        std::fs::create_dir_all(&dir)?;
        let file = project::media_name(&self.label, source, "ShotPoet");
        let path = dir.join(&file);
        if !path.is_file() {
            project::copy_media(&dir, source, &file, cancel)?;
        }
        let mut item = self.item;
        item.key = shotpoet_editor::new_key();
        let mut meta = tempfile::NamedTempFile::new_in(&dir)?;
        serde_json::to_writer(&mut meta, &item)?;
        meta.persist(dir.join("source.json"))?;
        Ok(path)
    }
}

impl Studio {
    pub(super) fn import_files(&self, cx: &mut Context<Self>) {
        let project = self.path.clone();
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let _ = this.update(cx, |this, cx| {
                if this.path == project
                    && this.available(this.store.read(cx))
                    && let Some(editor) = &this.editor
                {
                    editor.import(paths);
                }
            });
        })
        .detach();
    }

    pub(super) fn open_library(&mut self, cx: &mut Context<Self>) {
        if self.library.visible {
            return;
        }
        let Some(editor) = &self.editor else { return };
        let items = match studio::bin(editor, &self.path) {
            Ok(items) => items,
            Err(message) => {
                toast::error(cx, message);
                return;
            }
        };
        let store = self.store.read(cx);
        let added = items.iter().filter_map(|item| material_of(store.board.as_ref()?, item).map(|file| file.id)).collect();
        let entries = entries(store);
        self.store.update(cx, |store, cx| {
            for entry in entries.iter().filter(|e| e.kind != SourceKind::Audio && !e.poster.is_empty()).take(64) {
                store.ensure_image(&entry.poster, cx);
            }
        });
        self.library = Library { visible: true, entries, added, ..Default::default() };
        cx.notify();
    }

    pub(super) fn hide_library(&mut self, cx: &mut Context<Self>) {
        self.library = Default::default();
        cx.notify();
    }

    pub(super) fn library_key(&mut self, key: &str, repeat: bool, cx: &mut Context<Self>) {
        if key == "escape" {
            self.hide_library(cx);
            return;
        }
        if self.library.pending.is_some() {
            return;
        }
        match key {
            "enter" if !repeat => self.import_selection(cx),
            "space" if !repeat => {
                if let Some(i) = self.library.cursor {
                    self.toggle_media(i, cx);
                }
            }
            "up" | "down" | "home" | "end" => {
                let cursor = self.library.cursor;
                let mut available =
                    self.library.entries.iter().enumerate().filter(|(_, e)| !self.library.added.contains(&e.file.id)).map(|(i, _)| i);
                let next = match key {
                    "home" => available.next(),
                    "end" => available.next_back(),
                    "up" => available.rfind(|&i| cursor.is_none_or(|at| i < at)),
                    _ => available.find(|&i| cursor.is_none_or(|at| i > at)),
                };
                if let Some(index) = next {
                    self.library.cursor = Some(index);
                    self.library.scroll.scroll_to_item(index);
                    cx.notify();
                }
            }
            _ => {}
        }
    }

    fn toggle_media(&mut self, i: usize, cx: &mut Context<Self>) {
        self.library.cursor = Some(i);
        if !self.library.selected.remove(&i) {
            self.library.selected.insert(i);
        }
        cx.notify();
    }

    fn import_selection(&mut self, cx: &mut Context<Self>) {
        if self.library.pending.is_some() || self.library.selected.is_empty() {
            return;
        }
        let pending: Vec<_> = self
            .library
            .entries
            .iter()
            .enumerate()
            .filter(|(i, _)| self.library.selected.contains(i))
            .map(|(_, entry)| entry.clone())
            .collect();
        let root = self.path.clone();
        let files = self.store.read(cx).media_files();
        self.library.error = None;
        self.library.pending = Some(cx.spawn(async move |this, cx| {
            let result = transfer(files.clone(), |cancel| async move {
                let mut paths = Vec::new();
                for entry in pending {
                    let file = files.file_of(&entry.file).await.context(t("editors.missingMedia"))?;
                    let root = root.clone();
                    let token = cancel.clone();
                    let path = tokio::task::spawn_blocking(move || entry.install(&root, &file, &token)).await??;
                    paths.push(path);
                }
                anyhow::ensure!(files.active(), "{}", t("studio.closed"));
                Ok(paths)
            })
            .await;
            let _ = this.update(cx, |this, cx| {
                this.library.pending = None;
                match result {
                    Ok(paths) if this.available(this.store.read(cx)) => {
                        if let Some(editor) = &this.editor {
                            editor.import(paths);
                        }
                        this.hide_library(cx);
                    }
                    Ok(_) => this.hide_library(cx),
                    Err(error) => this.library.error = Some(error),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    pub(super) fn library_panel(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let store = self.store.read(cx);
        let loading = self.library.pending.is_some();
        let mut list = div().id("studio-items").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.library.scroll).px_3();
        if self.library.entries.is_empty() {
            list = list.child(div().p_5().text_color(p.secondary).child(t("studio.noMedia")));
        }
        for (i, entry) in self.library.entries.iter().enumerate() {
            let added = self.library.added.contains(&entry.file.id);
            let selected = self.library.selected.contains(&i);
            let symbol = match entry.kind {
                SourceKind::Image => "image",
                SourceKind::Video => "type-video",
                SourceKind::Audio => "music",
            };
            let poster = if entry.kind == SourceKind::Audio { None } else { store.image(&entry.poster) };
            let preview = div()
                .flex_none()
                .w(px(86.))
                .h(px(50.))
                .rounded(px(7.))
                .bg(p.surface_hover)
                .h_flex()
                .items_center()
                .justify_center()
                .overflow_hidden();
            let meta = if entry.duration > 0. {
                let seconds = entry.duration.round() as u64;
                format!("{:02}:{:02}", seconds / 60, seconds % 60)
            } else {
                String::new()
            };
            let row = div()
                .id(("add-media", i))
                .h_flex()
                .gap_3()
                .items_center()
                .px_3()
                .h(px(66.))
                .rounded(px(12.))
                .when(self.library.cursor == Some(i), |d| d.bg(p.surface_hover))
                .when(!added, |d| d.cursor_pointer())
                .when(added, |d| d.opacity(0.65))
                .when(selected, |r| r.bg(p.surface.blend(p.accent.opacity(0.10))))
                .hover(move |s| s.bg(p.surface_hover))
                .child(match poster {
                    Some(img_ref) => preview.child(img(img_ref).size_full().rounded(px(7.)).object_fit(ObjectFit::Cover)),
                    None => preview.child(icon(symbol, 20, p.secondary)),
                })
                .child(
                    div().v_flex().flex_1().min_w_0().child(div().truncate().t_body_strong().child(entry.label.clone())).child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap_1()
                            .child(icon(symbol, 14, p.secondary))
                            .child(div().t_caption().text_color(p.secondary).child(meta)),
                    ),
                )
                .when(added, |d| d.child(div().t_caption().text_color(p.secondary).child(t("studio.added"))))
                .when(!added, |d| {
                    d.child(
                        div()
                            .size(px(20.))
                            .rounded_full()
                            .border_1()
                            .border_color(if selected { p.accent } else { p.border_strong })
                            .h_flex()
                            .items_center()
                            .justify_center()
                            .when(selected, |d| d.bg(p.accent).child(icon("check", 14, p.inverse))),
                    )
                })
                .when(!loading && !added, |row| row.on_click(cx.listener(move |this, _, _, cx| this.toggle_media(i, cx))));
            list = list.child(row);
        }
        let count = self.library.selected.len();
        let footer = div()
            .h_flex()
            .justify_end()
            .items_center()
            .gap_2()
            .p_4()
            .child(
                button::outline("library-close", t("common.cancel")).small().on_click(cx.listener(|this, _, _, cx| this.hide_library(cx))),
            )
            .child(
                button::primary("library-import", format!("{} ({count})", t("studio.import")))
                    .small()
                    .busy(loading)
                    .disabled(count == 0 || loading)
                    .on_click(cx.listener(|this, _, _, cx| this.import_selection(cx))),
            );
        let panel = div()
            .v_flex()
            .occlude()
            .w(px(520.))
            .h(px(124. + 66. * self.library.entries.len().clamp(1, 6) as f32))
            .rounded(px(18.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow(p.dialog())
            .child(div().t_heading().p_5().child(t("studio.media")))
            .child(list.vertical_scrollbar(&self.library.scroll))
            .when_some(self.library.error.clone(), |d, msg| d.child(div().px_5().text_color(p.warning).child(msg)))
            .child(footer);
        let close = cx.weak_entity();
        crate::ui::dialog::modal(window, p, panel, move |window, cx| {
            let _ = close.update(cx, |this, cx| {
                if this.library.pending.is_none() {
                    this.hide_library(cx);
                    window.focus(&this.focus, cx);
                }
            });
        })
    }
}
