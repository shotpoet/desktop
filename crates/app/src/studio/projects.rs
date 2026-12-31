//! 侧栏和各剪辑方案分别管理本机工程

use super::*;
use crate::ui::icon;
use gpui_kit::component::scroll::ScrollableElement as _;
use std::path::{Path, PathBuf};

pub(super) struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub spec: String,
    pub modified: chrono::DateTime<chrono::Local>,
    pub available: bool,
}

pub(super) fn entries(root: &Path) -> std::io::Result<Vec<Entry>> {
    let mut projects = Vec::new();
    let files = match std::fs::read_dir(root) {
        Ok(files) => files,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(projects),
        Err(e) => return Err(e),
    };
    for file in files {
        let file = file?;
        let path = file.path();
        if !file.file_type()?.is_dir() || file.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let has_doc = studio::has_document(&path);
        if !has_doc && !path.join("concat.json").is_file() {
            continue;
        }
        let entry = match studio::describe(&path) {
            Some(info) => {
                let fps = (info.fps * 100.).round() / 100.;
                let spec = format!("{} × {}  ·  {fps} fps", info.width, info.height);
                Entry { name: info.name, spec, modified: info.modified.into(), available: has_doc, path }
            }
            None => Entry {
                name: file.file_name().to_string_lossy().into_owned(),
                spec: String::new(),
                modified: file.metadata()?.modified().unwrap_or(std::time::UNIX_EPOCH).into(),
                available: false,
                path,
            },
        };
        projects.push(entry);
    }
    projects.sort_by(|a, b| b.modified.cmp(&a.modified).then(a.name.cmp(&b.name)));
    Ok(projects)
}

pub(super) struct Picker {
    entries: Vec<Entry>,
    selected: usize,
    scroll: ScrollHandle,
}

impl Studio {
    fn read_projects(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        ready: impl FnOnce(&mut Self, Vec<Entry>, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if self.listing.is_some() || self.library.visible || self.form.is_some() {
            return;
        }
        let Some(folder) = self.path.parent().map(Path::to_owned) else { return };
        if let Some(editor) = &self.editor {
            editor.snapshot();
        }
        let read = cx.background_spawn(async move { entries(&folder) });
        self.listing = Some(cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.listing = None;
                if !this.available(this.store.read(cx)) || this.library.visible {
                    return;
                }
                match result {
                    Ok(entries) => ready(this, entries, window, cx),
                    Err(_) => toast::error(cx, t("studio.loadFailed")),
                }
            });
        }));
    }

    pub(super) fn open_projects(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.read_projects(window, cx, |this, mut entries, window, cx| {
            entries.retain(|e| e.available);
            let selected = entries.iter().position(|e| e.path == this.path).unwrap_or_default();
            let scroll = ScrollHandle::new();
            scroll.scroll_to_item(selected);
            this.projects = Some(Picker { entries, selected, scroll });
            window.focus(&this.focus, cx);
            cx.notify();
        });
    }

    pub(super) fn picker_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.projects.as_mut() else { return };
        let last = picker.entries.len().saturating_sub(1);
        match key {
            "escape" => self.dismiss_projects(),
            _ if self.listing.is_some() => return,
            "enter" => {
                if let Some(entry) = picker.entries.get(picker.selected) {
                    let path = entry.path.clone();
                    self.switch_project(Some(path), window, cx);
                }
            }
            "home" | "end" | "up" | "down" => {
                picker.selected = match key {
                    "home" => 0,
                    "end" => last,
                    "up" => picker.selected.saturating_sub(1),
                    _ => (picker.selected + 1).min(last),
                };
                picker.scroll.scroll_to_item(picker.selected);
            }
            _ => return,
        }
        cx.notify();
    }

    fn create_local(&mut self, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        let names = entries.into_iter().map(|e| e.name).collect();
        let form = cx.new(|cx| form::ProjectForm::new(names, None, window, cx));
        cx.subscribe_in(&form, window, |this, _, event: &form::Decision, window, cx| {
            this.form = None;
            window.focus(&this.focus, cx);
            if let form::Decision::Save(draft) = event
                && let Some(mut source) = this.source(cx)
            {
                source.configure(draft);
                let path = source.folder.join(shotpoet_editor::new_key());
                this.replace_project(source, path, window, cx);
            }
            cx.notify();
        })
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn dismiss_projects(&mut self) {
        self.listing = None;
        self.projects = None;
    }

    pub(super) fn switch_project(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if self.listing.is_some() {
            return;
        }
        if let Some(path) = path {
            if path == self.path && self.editor.is_some() {
                self.dismiss_projects();
                cx.notify();
                return;
            }
            if path.parent() != self.path.parent() {
                toast::error(cx, t("studio.failed"));
                return;
            }
            if let Some(picker) = &mut self.projects
                && let Some(index) = picker.entries.iter().position(|entry| entry.path == path)
            {
                picker.selected = index;
            }
            let read = cx.background_spawn(async move { (studio::can_open(&path), path) });
            self.listing = Some(cx.spawn_in(window, async move |this, cx| {
                let (valid, path) = read.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.listing = None;
                    if !valid {
                        if let Some(entry) = this.projects.as_mut().and_then(|p| p.entries.iter_mut().find(|e| e.path == path)) {
                            entry.available = false;
                        } else {
                            toast::error(cx, t("studio.incomplete"));
                        }
                    } else if let Some(source) = this.source(cx) {
                        this.replace_project(source, path, window, cx);
                    } else {
                        toast::error(cx, t("studio.closed"));
                    }
                    cx.notify();
                });
            }));
            cx.notify();
        } else if self.cut.is_none() {
            if let Some(picker) = self.projects.take() {
                self.create_local(picker.entries, window, cx);
            } else {
                self.read_projects(window, cx, Self::create_local);
            }
        } else if let Some(mut source) = self.source(cx) {
            let next = self.projects.as_ref().map_or(0, |p| p.entries.len()) + 1;
            source.name = format!("{} · {next}", source.name);
            let path = source.folder.join(shotpoet_editor::new_key());
            self.replace_project(source, path, window, cx);
        } else {
            toast::error(cx, t("studio.closed"));
        }
    }

    fn replace_project(&mut self, source: project::Source, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.finish(cx) {
            self.path = path;
            self.start(source, window, cx);
        }
    }

    pub(super) fn projects_panel(&self, picker: &Picker, window: &Window, cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let entries = &picker.entries;
        let mut list = div().id("local-projects").flex_1().min_h_0().overflow_y_scroll().track_scroll(&picker.scroll).px_4();
        for (index, entry) in entries.iter().enumerate() {
            let path = entry.path.clone();
            let current = path == self.path;
            let checking = picker.selected == index && self.listing.is_some();
            let detail = if entry.available {
                format!("{}  ·  {}", entry.spec, entry.modified.format("%Y-%m-%d %H:%M"))
            } else {
                t("studio.damaged")
            };
            list = list.child(
                div()
                    .id(("studio-project", index))
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .h(px(64.))
                    .px_3()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(picker.selected == index, |d| d.bg(p.alpha2))
                    .hover(move |s| s.bg(p.surface_hover))
                    .child(icon("layers", 20, p.secondary))
                    .child(
                        div().v_flex().gap_1().min_w_0().flex_1().child(div().t_body_strong().truncate().child(entry.name.clone())).child(
                            div().t_caption().truncate().text_color(if entry.available { p.secondary } else { p.warning }).child(detail),
                        ),
                    )
                    .when(current && !checking, |d| d.child(icon("check", 18, p.accent)))
                    .when(checking, |d| d.child(spinner(p)))
                    .on_click(cx.listener(move |this, _, window, cx| this.switch_project(Some(path.clone()), window, cx))),
            );
        }
        let panel = div()
            .v_flex()
            .occlude()
            .w(px(500.))
            .h(px((entries.len().clamp(1, 5) * 64) as f32 + if self.cut.is_some() { 180. } else { 124. }))
            .rounded(px(18.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow(p.dialog())
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .p_5()
                    .child(div().t_heading().child(t("studio.projects")))
                    .when(self.cut.is_some(), |d| d.child(div().t_body().text_color(p.secondary).child(t("studio.projectHint")))),
            )
            .child(list.vertical_scrollbar(&picker.scroll))
            .child(
                div()
                    .h_flex()
                    .justify_end()
                    .gap_2()
                    .p_4()
                    .child(button::outline("studio-projects-close", t("common.cancel")).small().on_click(cx.listener(|this, _, _, cx| {
                        this.dismiss_projects();
                        cx.notify();
                    })))
                    .child(
                        button::primary("studio-project-new", t(if self.cut.is_some() { "studio.new" } else { "studio.newProject" }))
                            .small()
                            .icon("plus")
                            .disabled(self.listing.is_some())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.switch_project(None, window, cx);
                            })),
                    ),
            );
        let close = cx.weak_entity();
        crate::ui::dialog::modal(window, p, panel, move |window, cx| {
            let _ = close.update(cx, |this, cx| {
                this.dismiss_projects();
                window.focus(&this.focus, cx);
                cx.notify();
            });
        })
    }
}
