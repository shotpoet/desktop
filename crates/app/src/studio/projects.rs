//! 侧栏和各剪辑方案分别管理本机工程

use super::*;
use crate::ui::icon;
use std::path::{Path, PathBuf};

pub(super) struct Entry {
    path: PathBuf,
    name: String,
    detail: String,
}

fn entries(root: &Path) -> Vec<Entry> {
    let mut projects = Vec::new();
    for file in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let path = file.path();
        if !file.file_type().is_ok_and(|kind| kind.is_dir()) || !path.join("concat.json").is_file() || !studio::has_document(&path) {
            continue;
        }
        let Some((name, w, h)) = studio::describe(&path) else { continue };
        let modified = path.join("concat.json").metadata().and_then(|info| info.modified()).unwrap_or(std::time::UNIX_EPOCH);
        let date = chrono::DateTime::<chrono::Local>::from(modified);
        let detail = format!("{w} × {h}  ·  {}", date.format("%Y-%m-%d %H:%M"));
        projects.push((std::cmp::Reverse(modified), Entry { path, name, detail }));
    }
    projects.sort_by_key(|(modified, _)| *modified);
    projects.into_iter().map(|(_, entry)| entry).collect()
}

impl Studio {
    pub(super) fn open_projects(&mut self, cx: &mut Context<Self>) {
        if self.library.visible || self.projects.is_some() {
            return;
        }
        let Some(root) = self.path.parent() else { return };
        if let Some(editor) = &self.editor {
            editor.snapshot();
        }
        self.projects = Some(entries(root));
        cx.notify();
    }

    pub(super) fn switch_project(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut source) = self.source(cx) else {
            toast::error(cx, t("studio.closed"));
            return;
        };
        let target = match path {
            Some(path) if path == self.path && self.editor.is_some() => {
                self.projects = None;
                cx.notify();
                return;
            }
            Some(path) if path.parent() == Some(source.folder.as_path()) && !path.is_symlink() && path.join("concat.json").is_file() => {
                path
            }
            Some(_) => {
                toast::error(cx, t("studio.failed"));
                return;
            }
            None => {
                let next = self.projects.as_ref().map_or_else(|| entries(&source.folder).len(), Vec::len) + 1;
                source.name =
                    if self.cut.is_none() { format!("{} {next}", t("nav.editing")) } else { format!("{} · {next}", source.name) };
                source.folder.join(shotpoet_editor::new_key())
            }
        };
        if self.finish(cx) {
            self.path = target;
            self.start(source, window, cx);
        }
    }

    pub(super) fn projects_panel(&self, entries: &[Entry], cx: &Context<Self>) -> AnyElement {
        let p = cx.theme();
        let mut list = div().id("local-projects").flex_1().min_h_0().overflow_y_scroll().px_4();
        for (index, entry) in entries.iter().enumerate() {
            let path = entry.path.clone();
            let current = path == self.path;
            list = list.child(
                div()
                    .id(("studio-project", index))
                    .h_flex()
                    .items_center()
                    .gap_3()
                    .p_3()
                    .rounded(px(10.))
                    .cursor_pointer()
                    .when(current, |d| d.bg(p.alpha2))
                    .hover(move |s| s.bg(p.surface_hover))
                    .child(icon("layers", 20, p.secondary))
                    .child(
                        div()
                            .v_flex()
                            .gap_1()
                            .min_w_0()
                            .flex_1()
                            .child(div().t_body_strong().truncate().child(entry.name.clone()))
                            .child(div().t_caption().text_color(p.secondary).child(entry.detail.clone())),
                    )
                    .when(current, |d| d.child(icon("check", 18, p.accent)))
                    .on_click(cx.listener(move |this, _, window, cx| this.switch_project(Some(path.clone()), window, cx))),
            );
        }
        let panel = div()
            .v_flex()
            .occlude()
            .w(px(500.))
            .h(px(410.))
            .rounded(px(18.))
            .border_1()
            .border_color(p.border)
            .bg(p.surface)
            .shadow(p.popover())
            .child(
                div()
                    .v_flex()
                    .gap_2()
                    .p_5()
                    .child(div().t_heading().child(t("studio.projects")))
                    .when(self.cut.is_some(), |d| d.child(div().t_body().text_color(p.secondary).child(t("studio.projectHint")))),
            )
            .child(list)
            .child(
                div()
                    .h_flex()
                    .justify_end()
                    .gap_2()
                    .p_4()
                    .child(button::outline("studio-projects-close", t("common.cancel")).small().on_click(cx.listener(|this, _, _, cx| {
                        this.projects = None;
                        cx.notify();
                    })))
                    .child(
                        button::primary("studio-project-new", t(if self.cut.is_some() { "studio.new" } else { "studio.newProject" }))
                            .small()
                            .icon("plus")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.switch_project(None, window, cx);
                            })),
                    ),
            );
        div().absolute().inset_0().occlude().flex().items_center().justify_center().bg(p.overlay_image).child(panel).into_any_element()
    }
}
