//! 侧栏剪辑工程。打开列表时只读清单，封面与时长在后台按需加载

mod cards;

use std::{collections::HashMap, path::PathBuf};

use gpui_kit::component::input::{Input, InputEvent, InputState};

use super::{projects::Entry, *};
use crate::{
    theme::Palette,
    ui::{
        icon,
        menu::{self, MenuEvent, MenuView},
        popup::{Align, CellMap, Place, Side},
        tooltip,
    },
    workspace::{
        chrome,
        layout::{Layout, SIDEBAR_WIDTH},
    },
};

struct Cover {
    audio_only: bool,
    jpeg: Option<Arc<Image>>,
    title: Option<String>,
    duration: Option<String>,
}

pub(crate) struct ProjectBrowser {
    store: Entity<AppStore>,
    folder: PathBuf,
    projects: Vec<Entry>,
    covers: HashMap<PathBuf, Cover>,
    loading: Option<Task<()>>,
    thumbnails: Option<Task<()>>,
    failed: bool,
    query: Entity<InputState>,
    by_name: bool,
    menu: Option<(String, Entity<MenuView>)>,
    cells: CellMap,
    form: Option<Entity<form::ProjectForm>>,
    selected: Option<PathBuf>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    editing: Option<Entity<Studio>>,
    returning: bool,
    writing: bool,
}

impl ProjectBrowser {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let query = cx.new(|cx| InputState::new(window, cx).placeholder(t("studio.search")));
        cx.subscribe_in(&query, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => {
                if !this.query.read(cx).value().is_empty() {
                    this.selected = None;
                }
                this.scroll.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some(project) = this.filtered(cx).first() {
                    this.open(this.projects[*project].path.clone(), window, cx);
                }
            }
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        })
        .detach();
        cx.observe_global::<Workspace>(|this, cx| {
            if active(cx).is_none()
                && let Some(view) = this.editing.take()
            {
                this.selected = Some(view.read(cx).path.clone());
                this.returning = true;
                this.reload(cx);
            }
        })
        .detach();
        Self {
            store,
            query,
            folder: PathBuf::new(),
            projects: Vec::new(),
            covers: HashMap::new(),
            loading: None,
            thumbnails: None,
            failed: false,
            by_name: false,
            menu: None,
            cells: CellMap::default(),
            form: None,
            selected: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            editing: None,
            returning: false,
            writing: false,
        }
    }

    pub fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.clear_search(window, cx);
        self.selected = None;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.reload(cx);
    }

    fn ready(&self, cx: &App) -> bool {
        let store = self.store.read(cx);
        self.folder == project::local_root(store) && store.media_files().active()
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        let folder = project::local_root(self.store.read(cx));
        if folder != self.folder {
            self.projects.clear();
            self.covers.clear();
            self.folder.clone_from(&folder);
            self.selected = None;
        }
        self.failed = false;
        self.menu = None;
        self.thumbnails = None;
        let read = cx.background_spawn(async move { projects::entries(&folder) });
        self.loading = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = None;
                this.failed = result.is_err();
                let projects = result.unwrap_or_default();
                let previous: HashMap<_, _> = this.projects.iter().map(|e| (&e.path, e.modified)).collect();
                let mut covers = HashMap::new();
                for entry in &projects {
                    if entry.available
                        && previous.get(&entry.path) == Some(&entry.modified)
                        && let Some(cover) = this.covers.remove(&entry.path)
                    {
                        covers.insert(entry.path.clone(), cover);
                    }
                }
                this.covers = covers;
                this.projects = projects;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn load_visible(&mut self, visible: &[usize], cx: &mut Context<Self>) {
        if self.loading.is_some() || self.thumbnails.is_some() || self.editing.is_some() {
            return;
        }
        let Some(entry) =
            visible.iter().filter_map(|&i| self.projects.get(i)).find(|entry| entry.available && !self.covers.contains_key(&entry.path))
        else {
            return;
        };
        let path = entry.path.clone();
        let work = cx.background_spawn(async move { (studio::preview(&path), path) });
        self.thumbnails = Some(cx.spawn(async move |this, cx| {
            let (preview, path) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.thumbnails = None;
                if let Some(preview) = preview {
                    this.covers.insert(path, Cover::from(preview));
                } else if let Some(entry) = this.projects.iter_mut().find(|entry| entry.path == path) {
                    entry.available = false;
                }
                cx.notify();
            });
        }));
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.query.read(cx).value().is_empty() {
            self.query.update(cx, |input, cx| input.set_value("", window, cx));
        }
    }

    fn filtered(&self, cx: &App) -> Vec<usize> {
        let query = self.query.read(cx).value().trim().to_lowercase();
        let mut entries: Vec<_> =
            (0..self.projects.len()).filter(|&i| query.is_empty() || self.projects[i].name.to_lowercase().contains(&query)).collect();
        if self.by_name {
            entries.sort_by_cached_key(|&i| self.projects[i].name.to_lowercase());
        }
        entries
    }

    fn open(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() || self.form.is_some() || self.writing {
            return;
        }
        if !self.ready(cx) || path.parent() != Some(self.folder.as_path()) {
            toast::error(cx, t("studio.closed"));
            return;
        }
        if !self.projects.iter().any(|entry| entry.path == path && entry.available)
            || path.is_symlink()
            || !path.join("concat.json").is_file()
            || !studio::has_document(&path)
        {
            toast::error(cx, t("studio.incomplete"));
            self.reload(cx);
            return;
        }
        self.launch(project::Source::local(self.store.read(cx)), path, window, cx);
    }

    fn launch(&mut self, source: project::Source, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.thumbnails = None;
        self.selected = Some(path.clone());
        launch(self.store.clone(), source, path, window, cx);
        self.editing = active(cx);
    }

    fn show_form(&mut self, path: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() || self.writing || self.editing.is_some() || self.loading.is_some() || !self.ready(cx) {
            return;
        }
        self.menu = None;
        let name = path.as_ref().and_then(|p| self.projects.iter().find(|e| &e.path == p).map(|e| e.name.clone()));
        let names = self.projects.iter().map(|e| e.name.clone()).collect();
        let form = cx.new(|cx| form::ProjectForm::new(names, name, window, cx));
        cx.subscribe_in(&form, window, move |this, _, decision: &form::Decision, window, cx| {
            this.form = None;
            window.focus(&this.focus, cx);
            cx.notify();
            if let form::Decision::Save(draft) = decision
                && this.ready(cx)
            {
                if let Some(path) = path.clone() {
                    this.rename(path, draft.name.clone(), cx);
                } else {
                    this.clear_search(window, cx);
                    let mut source = project::Source::local(this.store.read(cx));
                    source.configure(draft);
                    let target = source.folder.join(shotpoet_editor::new_key());
                    this.launch(source, target, window, cx);
                }
            }
        })
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn rename(&mut self, path: PathBuf, name: String, cx: &mut Context<Self>) {
        if path.parent() != Some(self.folder.as_path()) || path.is_symlink() {
            return;
        }
        self.writing = true;
        self.selected = Some(path.clone());
        let work = cx.background_spawn(async move { studio::rename_project(&path, &name) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.writing = false;
                if result.is_err() {
                    toast::error(cx, t("studio.renameFailed"));
                } else {
                    this.returning = true;
                }
                this.reload(cx);
            });
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, columns: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.form.is_some() || self.menu.is_some() {
            return;
        }
        let key = &event.keystroke;
        if key.modifiers.secondary(cx) && key.key.eq_ignore_ascii_case("n") {
            self.show_form(None, window, cx);
        } else if key.modifiers.secondary(cx) && key.key.eq_ignore_ascii_case("f") && !self.projects.is_empty() {
            self.query.update(cx, |input, cx| {
                input.focus(window, cx);
                input.select_all(window, cx);
            });
        } else if key.key == "escape" {
            self.clear_search(window, cx);
            self.selected = None;
            window.focus(&self.focus, cx);
        } else if self.query.read(cx).focus_handle(cx).is_focused(window) && key.key != "down" {
            return;
        } else {
            let entries = self.filtered(cx);
            if entries.is_empty() {
                return;
            }
            let selected = entries.iter().position(|&i| Some(&self.projects[i].path) == self.selected.as_ref());
            let index = selected.unwrap_or_default();
            let last = entries.len() - 1;
            match key.key.as_str() {
                "enter" if selected.is_some() => self.open(self.projects[entries[index]].path.clone(), window, cx),
                "f2" if selected.is_some() && self.projects[entries[index]].available => {
                    self.show_form(Some(self.projects[entries[index]].path.clone()), window, cx)
                }
                "left" | "right" | "up" | "down" | "home" | "end" => {
                    let next = match key.key.as_str() {
                        "home" => 0,
                        "end" => last,
                        _ if selected.is_none() => 0,
                        "left" => index.saturating_sub(1),
                        "right" => (index + 1).min(last),
                        "up" => index.saturating_sub(columns),
                        _ => (index + columns).min(last),
                    };
                    self.selected = Some(self.projects[entries[next]].path.clone());
                    window.focus(&self.focus, cx);
                    self.scroll.scroll_to_item(next / columns, ScrollStrategy::Nearest);
                }
                _ => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }
}
