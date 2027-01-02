//! 同一主窗口中的专业剪辑工作区

mod browser;
mod chrome;
mod form;
mod input;
mod library;
mod project;
mod projects;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use crate::chat::widgets::Tip as _;
use crate::i18n::{Language, language, t, t_with};
use crate::stages::editing::widgets::inset_ring;
use crate::store::AppStore;
use crate::theme::{ThemeExt, Typography};
use crate::ui::{button, icon, toast, wash::Wash as _};
pub(crate) use browser::ProjectBrowser;
use gpui_kit::base::StyledExt as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_engine::studio::{self, Editor, Event};
use shotpoet_exporter::CancellationToken;

/// 在线素材目录的根公钥，私钥由发布素材的人员保管
const LIBRARY_ROOT: &str = "ENKw2NMjqtUdHRMj0inLLrTcEpKZW0deNRdRr7AQyiw=";

fn spinner(p: crate::theme::Palette) -> impl IntoElement {
    gpui_kit::component::spinner::Spinner::new()
        .icon(gpui_kit::component::Icon::default().path("icons/progress-ring.svg"))
        .color(p.accent.into())
}

pub(crate) struct Workspace {
    editor: Option<Rc<Editor>>,
    view: Option<Entity<Studio>>,
}
impl Global for Workspace {}

pub(crate) fn init(cx: &mut App) {
    cx.set_global(Workspace { editor: None, view: None });
}

pub(crate) fn active(cx: &App) -> Option<Entity<Studio>> {
    cx.global::<Workspace>().view.clone()
}

pub(crate) fn open(store: Entity<AppStore>, window: &mut Window, cx: &mut App) {
    if active(cx).is_some() {
        return;
    }
    // 空白方案第一次保存后有稳定标识，工作台和画布共用保存队列
    if store.read(cx).current_edit_ref().is_some_and(|edit| edit.key.is_empty()) {
        let handle = window.window_handle();
        store.update(cx, |store, cx| {
            store.ensure_canvas_edit(
                move |_, edit, cx| {
                    let store = cx.weak_entity();
                    cx.defer(move |cx| {
                        let Some(store) = store.upgrade() else { return };
                        if !edit.key.is_empty() && store.read(cx).cut_is_open(&edit.key) {
                            let _ = handle.update(cx, |_, window, cx| open(store, window, cx));
                        }
                    });
                },
                cx,
            )
        });
        return;
    }
    let Some(source) = project::Source::of(store.read(cx)) else { return };
    let path = project::current(&source.folder);
    launch(store, source, path, window, cx);
}

fn launch(store: Entity<AppStore>, source: project::Source, path: std::path::PathBuf, window: &mut Window, cx: &mut App) {
    if active(cx).is_some() || path.parent() != Some(source.folder.as_path()) || path.is_symlink() {
        return;
    }
    store.update(cx, |s, cx| {
        s.editing.playing = false;
        s.pause_preview(cx);
    });
    let view = cx.new(|cx| Studio::new(store, source, path, window, cx));
    cx.global_mut::<Workspace>().view = Some(view);
}

pub(crate) fn leave(cx: &mut App) -> bool {
    let Some(view) = active(cx) else {
        return true;
    };
    let can_close = view.update(cx, |studio, cx| studio.finish(cx));
    if can_close {
        cx.global_mut::<Workspace>().view = None;
    }
    can_close
}

/// 账号或工作区失效时撤下当前界面，保存失败的工程仍由编辑器持有
pub(crate) fn disconnect(cx: &mut App) {
    if let Some(studio) = active(cx) {
        if let Some(editor) = &studio.read(cx).editor {
            editor.cancel_export();
        }
        if !leave(cx) {
            cx.global_mut::<Workspace>().view = None;
        }
    }
}

/// 视图销毁、取消操作或工作区失效时，同时停止下载和本地复制
async fn transfer<T: Send + 'static, F: Future<Output = anyhow::Result<T>> + Send + 'static>(
    files: crate::store::MediaFiles,
    work: impl FnOnce(CancellationToken) -> F,
) -> Result<T, String> {
    let cancel = CancellationToken::new();
    let _guard = cancel.clone().drop_guard();
    let job = work(cancel.clone());
    shotpoet_core::spawn(async move {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => anyhow::bail!(t("studio.closed")),
            _ = files.revoked() => {
                cancel.cancel();
                anyhow::bail!(t("studio.closed"))
            }
            result = job => result,
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())
}

pub(crate) struct Studio {
    store: Entity<AppStore>,
    editor: Option<Rc<Editor>>,
    title: String,
    cut: Option<String>,
    path: std::path::PathBuf,
    error: Option<String>,
    focus: FocusHandle,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pressed: Option<MouseButton>,
    library: library::Library,
    projects: Option<projects::Picker>,
    listing: Option<Task<()>>,
    form: Option<Entity<form::ProjectForm>>,
    modifiers: Modifiers,
    image: Option<Arc<RenderImage>>,
    pump: Option<Task<()>>,
    loading: Option<Task<()>>,
    progress: String,
}

impl Studio {
    fn new(
        store: Entity<AppStore>,
        source: project::Source,
        path: std::path::PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&store, |this, _, cx| {
            this.sync_bar(cx);
            cx.notify();
        })
        .detach();
        cx.observe_global::<crate::theme::Theme>(|this, cx| {
            this.sync_bar(cx);
            cx.notify();
        })
        .detach();
        crate::theme::set_desk(true, cx);
        cx.on_release(|_, cx| crate::theme::set_desk(false, cx)).detach();
        cx.observe_window_activation(window, |this, window, _| {
            if !window.is_window_active() {
                this.modifiers(Modifiers::default());
                this.pressed = None;
            }
            this.send(Event::WindowActiveChanged(window.is_window_active()));
        })
        .detach();
        let mut view = Self {
            store,
            editor: None,
            title: String::new(),
            cut: source.cut.clone(),
            path,
            error: None,
            focus: cx.focus_handle(),
            bounds: Rc::default(),
            pressed: None,
            library: Default::default(),
            projects: None,
            listing: None,
            form: None,
            modifiers: Modifiers::default(),
            image: None,
            pump: None,
            loading: None,
            progress: String::new(),
        };
        view.start(source, window, cx);
        view
    }

    fn start(&mut self, source: project::Source, window: &mut Window, cx: &mut Context<Self>) {
        self.error = None;
        self.title = if self.path.is_symlink() {
            source.name.clone()
        } else {
            studio::describe(&self.path).map_or_else(|| source.name.clone(), |info| info.name)
        };
        window.focus(&self.focus, cx);
        let media = self.store.read(cx).media_files();
        let path = self.path.clone();
        self.progress = t("studio.preparing");
        let (progress, mut updates) = tokio::sync::watch::channel(self.progress.clone());
        self.loading = Some(cx.spawn_in(window, async move |this, cx| {
            let task = transfer(media, |cancel| source.prepare(path, cancel, progress));
            tokio::pin!(task);
            let result = loop {
                tokio::select! {
                    result = &mut task => break result,
                    update = updates.changed() => {
                        if update.is_err() {
                            break task.await;
                        }
                        let text = updates.borrow_and_update().clone();
                        let _ = this.update(cx, |this, cx| {
                            this.progress = text;
                            cx.notify();
                        });
                    }
                }
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(error) = result.and_then(|path| this.mount(&path, window, cx)) {
                    this.error = Some(error);
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn available(&self, store: &AppStore) -> bool {
        store.media_files().active()
            && match &self.cut {
                Some(cut) => store.cut_is_open(cut),
                None => self.path.parent() == Some(project::local_root(store).as_path()),
            }
    }

    fn source(&self, cx: &App) -> Option<project::Source> {
        let store = self.store.read(cx);
        if !self.available(store) {
            return None;
        }
        match &self.cut {
            Some(_) => project::Source::of(store).filter(|s| self.path.parent() == Some(s.folder.as_path())),
            None => Some(project::Source::local(store)),
        }
    }

    fn mount(&mut self, path: &std::path::Path, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if !self.available(self.store.read(cx)) {
            return Err(t("studio.closed"));
        }
        let editor = if let Some(current) = &cx.global::<Workspace>().editor {
            current.clone()
        } else {
            studio::set_words(chrome::word);
            let mut library = shotpoet_core::config::site();
            library.set_path("/studio-library");
            studio::set_library(library.as_str(), LIBRARY_ROOT);
            let root = shotpoet_core::paths::data_dir().join("studio");
            let created = Rc::new(studio::start(&root)?);
            cx.global_mut::<Workspace>().editor = Some(created.clone());
            created
        };
        let lang = match language() {
            Language::ZhCn => "zh-Hans",
            other => other.code(),
        };
        editor.open(path, lang, cx.theme().dark)?;
        if self.cut.is_some() && project::remember(path).is_err() {
            toast::error(cx, t("studio.rememberFailed"));
        }
        if cfg!(all(feature = "driver", debug_assertions)) && std::env::var_os("SHOTPOET_DRIVER_HIDDEN").is_some() {
            editor.silence();
        }
        editor.set_lead(crate::workspace::chrome::lead(window).into());
        self.bounds.set(Bounds::new(Point::default(), window.viewport_size()));
        self.editor = Some(editor);
        self.sync_bar(cx);
        window.focus(&self.focus, cx);
        self.pump = Some(cx.spawn_in(window, async move |this, cx| {
            let mut delay = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                let Ok(keep) = this.update_in(cx, |this, window, cx| this.tick(window, cx)) else { break };
                if let Some(ms) = keep {
                    delay = ms;
                } else {
                    break;
                }
            }
        }));
        Ok(())
    }

    fn tick(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<u64> {
        let editor = self.editor.clone()?;
        editor.tick();
        if let Some(action) = editor.take_action() {
            self.action(action, window, cx);
            self.editor.as_ref()?;
        }
        if let Some(text) = editor.take_copy() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
        let bounds = self.bounds.get();
        if bounds.size.width <= px(1.) || bounds.size.height <= px(1.) {
            return Some(20);
        }
        editor.resize(bounds.size.width.into(), bounds.size.height.into(), window.scale_factor());
        match editor.draw() {
            Ok(Some(frame)) => {
                if let Some(image) = image::RgbaImage::from_raw(frame.width, frame.height, frame.bytes) {
                    let image = Arc::new(RenderImage::new(smallvec::smallvec![image::Frame::new(image)]));
                    if let Some(old) = self.image.replace(image) {
                        let _ = window.drop_image(old);
                    }
                    cx.notify();
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.error = Some(error);
                cx.notify();
                return None;
            }
        }
        Some(if editor.busy() { 8 } else { 24 })
    }

    fn publish(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else {
            return;
        };
        let store = self.store.read(cx);
        if self.cut.is_none() || !self.available(store) {
            toast::error(cx, t("canvasCuts.review"));
            return;
        }
        let Some(edit) = store.current_edit_ref() else {
            return;
        };
        let key = edit.key.clone();
        if key.is_empty() {
            toast::error(cx, t("studio.saveFirst"));
            return;
        }
        let root = shotpoet_core::paths::data_dir().join("studio");
        match studio::Publication::capture(editor, &self.path, root) {
            Ok(snapshot) if snapshot.seconds > 0. => self.store.update(cx, |s, cx| s.publish_studio(key, snapshot, cx)),
            Ok(_) => toast::error(cx, t("editors.empty")),
            Err(message) => toast::error(cx, message),
        }
    }

    fn finish(&mut self, cx: &mut Context<Self>) -> bool {
        self.modifiers(Modifiers::default());
        self.pressed = None;
        if let Some(editor) = &self.editor {
            if editor.exporting() {
                toast::error(cx, t("studio.wait"));
                return false;
            }
            if let Err(error) = editor.close() {
                toast::error(cx, error);
                return false;
            }
        }
        self.editor = None;
        self.pump = None;
        self.loading = None;
        self.library = Default::default();
        self.listing = None;
        self.projects = None;
        self.form = None;
        if let Some(image) = self.image.take() {
            cx.drop_image(image, None);
        }
        true
    }

    /// 编辑器画面出现前的顶栏，返回按钮与标题的位置同编辑器
    fn loading_bar(&self, window: &Window, cx: &App) -> impl IntoElement + use<> {
        let p = cx.theme();
        let bar = gpui_kit::component::TitleBar::new()
            .h(px(64.))
            .pl(crate::workspace::chrome::lead(window))
            .border_color(gpui::transparent_black())
            .bg(p.background)
            .on_close_window(|_, window, cx| crate::root::Root::close_window(window, cx))
            .child(
                div()
                    .id("studio-back")
                    .size(px(40.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(12.))
                    .bg(p.surface)
                    .shadow(vec![inset_ring(p.border)])
                    .cursor_pointer()
                    .wash(p.surface_hover)
                    .tip(t("studio.back"))
                    .child(icon("chevron-left", 20, p.primary))
                    .on_click(|_, _, cx| {
                        leave(cx);
                    }),
            );
        let title = div().absolute().top_0().left_0().h(px(64.)).w_full().flex().items_center().justify_center().child(
            div()
                .max_w(relative(0.5))
                .truncate()
                .t_title()
                .font_weight(FontWeight::SEMIBOLD)
                .child(t_with("desktop.cut.heading", &[("name", self.title.clone())])),
        );

        div().relative().w_full().flex_none().child(bar).child(title)
    }
}

impl Render for Studio {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        if let Some(editor) = &self.editor
            && self.error.is_none()
        {
            editor.set_window_buttons(chrome::window_buttons(window));
            editor.set_lead(crate::workspace::chrome::lead(window).into());
            return div()
                .relative()
                .size_full()
                .v_flex()
                .bg(p.background)
                .text_color(p.primary)
                .t_body()
                .child(self.surface(window, cx))
                .when(self.library.visible, |d| d.child(self.library_panel(window, cx)))
                .when_some(self.projects.as_ref(), |d, entries| d.child(self.projects_panel(entries, window, cx)))
                .children(self.form.clone())
                .into_any_element();
        }
        let body = if let Some(error) = &self.error {
            div()
                .v_flex()
                .items_center()
                .justify_center()
                .gap_3()
                .flex_1()
                .px_6()
                .child(t("studio.failed"))
                .child(div().text_color(p.secondary).child(error.clone()))
                .child(button::outline("studio-other-project", t("studio.projects")).on_click(cx.listener(|this, _, window, cx| {
                    this.open_projects(window, cx);
                })))
                .when(self.editor.is_none(), |d| {
                    d.child(button::primary("studio-retry", t("studio.retry")).on_click(cx.listener(|this, _, window, cx| {
                        if let Some(source) = this.source(cx) {
                            this.start(source, window, cx)
                        }
                    })))
                })
                .into_any_element()
        } else {
            div()
                .flex_1()
                .h_flex()
                .gap_2()
                .items_center()
                .justify_center()
                .text_color(p.secondary)
                .child(spinner(p))
                .child(self.progress.clone())
                .into_any_element()
        };
        div()
            .relative()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if this.projects.is_some() {
                    this.picker_key(&e.keystroke.key, window, cx);
                    cx.stop_propagation();
                }
            }))
            .v_flex()
            .size_full()
            .bg(p.background)
            .text_color(p.primary)
            .t_body()
            .child(self.loading_bar(window, cx))
            .child(body)
            .when_some(self.projects.as_ref(), |d, entries| d.child(self.projects_panel(entries, window, cx)))
            .children(self.form.clone())
            .into_any_element()
    }
}
