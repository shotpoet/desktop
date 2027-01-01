//! 剧本阶段的文档、分集、台词本、批注与版本历史

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{Episode, ScriptEpisodePatch, ScriptPatch, ScriptVersionDetail, ScriptVersionSummary, Shot};

use crate::i18n::{t, t_with};
use crate::stages::Stage;
use crate::store::{AppStore, script::failure_text};
use crate::theme::{Palette, ThemeExt, Typography};
use crate::ui::{button, icon};

mod dialogue;
mod doc;
mod editor;
mod export;
mod lines;
mod marks;
mod model;
mod notes;
mod review;
mod scale;
mod screen;
mod screenplay;
mod storyboard;

pub(crate) use doc::{BOLD, ITALIC};
pub(crate) use editor::{Editor, EditorEvent, Look, bind_keys, spoken};
pub(crate) use export::{append_screenplays, preview_body};
pub(crate) use lines::inline;
pub(crate) use model::Model;
use scale::{Excerpt, PageScale};
use screen::{Documents, Sheet};

/// 旧界面的 500 字重：原生字体渲染 500 时偏细，取 600 才与之等重
pub const MEDIUM: FontWeight = FontWeight(600.);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Story,
    Worldview,
    Storyboard,
    Screenplay,
    Dialogue,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Story, Tab::Worldview, Tab::Storyboard];

    fn key(self) -> &'static str {
        match self {
            Tab::Story => "agent.script.story",
            Tab::Worldview => "agent.script.worldview",
            Tab::Storyboard => "agent.script.storyboard",
            Tab::Screenplay => "agent.script.screenplay",
            Tab::Dialogue => "agent.script.dialogue",
        }
    }
}

/// 正在预览的历史版本：版本号与它的剧本内容
pub struct Preview {
    pub number: i64,
    pub body: String,
    pub worldview: String,
    pub episodes: Vec<Episode>,
    pub shots: Vec<Shot>,
}

impl Preview {
    fn from(detail: ScriptVersionDetail) -> Self {
        let document = detail.document.unwrap_or_default();
        let mut episodes: Vec<Episode> = detail
            .episodes
            .iter()
            .map(|item| Episode {
                key: item.key.clone(),
                number: item.number,
                title: item.title.clone(),
                synopsis: item.synopsis.clone(),
                screenplay: item.screenplay.clone(),
                ..Default::default()
            })
            .collect();
        let mut shots = Vec::new();

        // 快照里没有记下的集按集号补一个空标题的集
        for (number, list) in detail.shots.unwrap_or_default() {
            let number: i64 = number.parse().unwrap_or(0);
            let key = match episodes.iter().find(|item| item.number == number) {
                Some(episode) => episode.key.clone(),
                None => {
                    let key = format!("version-{number}");
                    episodes.push(Episode { key: key.clone(), number, ..Default::default() });
                    key
                }
            };

            for shot in list {
                shots.push(Shot {
                    key: shot.key,
                    episode: key.clone(),
                    number: shot.number,
                    name: shot.name,
                    seconds: shot.seconds,
                    prompt: shot.prompt,
                    assets: shot.assets,
                    ..Default::default()
                });
            }
        }

        Self { number: detail.number, body: document.body, worldview: document.worldview, episodes, shots }
    }
}

enum History {
    Closed,
    Loading,
    Open(Vec<ScriptVersionSummary>),
}

pub struct ScriptStage {
    store: Entity<AppStore>,
    story: Entity<Editor>,
    worldview: Entity<Editor>,
    screenplay: Entity<Editor>,
    docs: Documents,
    review: review::Review,
    scale: PageScale,
    excerpt: Excerpt,
    tab: Tab,
    scroll: ScrollHandle,
    preview: Option<Preview>,
    history: History,
    restoring: bool,
    saving: Option<Tab>,
    notice: Option<(String, u64)>,
    keep: Rc<Cell<Bounds<Pixels>>>,
    focus: FocusHandle,
    /// 项目切换时回到故事页签并关闭预览
    project: Option<String>,
    asking: Option<Ask>,
    note: Option<notes::Draft>,
}

/// 选中文字后弹出的「问 Agent」输入框：引用的文字、选区位置与输入内容
struct Ask {
    bounds: Bounds<Pixels>,
    input: Entity<TextareaState>,
}

/// 引用的文字至多这么多个字符，超出的截断
const MAX_QUOTE: usize = 500;

impl ScriptStage {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&store, |_, _, cx| cx.notify()).detach();
        editor::bind_keys(cx);

        let scroll = ScrollHandle::new();
        let keep: Rc<Cell<Bounds<Pixels>>> = Rc::default();
        let make = |key: &str, cx: &mut Context<Self>| {
            let placeholder = t(key);
            let scroll = scroll.clone();
            let keep = keep.clone();
            let editor = cx.new(|cx| {
                let mut editor = Editor::new(placeholder, scroll, cx);
                editor.keep = keep;
                editor
            });
            cx.subscribe_in(&editor, window, |this, source, event: &EditorEvent, window, cx| match event {
                EditorEvent::Finish => this.finish(window, cx),
                EditorEvent::Changed => cx.notify(),
                EditorEvent::Issue(issue, bounds) => {
                    if this.writable(cx)
                        && !this.editing(cx)
                        && this.saving.is_none()
                        && this.editor(this.tab).is_some_and(|active| active.entity_id() == source.entity_id())
                    {
                        this.ask(issue.quote.clone(), &issue.message, *bounds, window, cx);
                    }
                }
                EditorEvent::SceneShot(key) => this.open_scene_shot(key, cx),
            })
            .detach();
            editor
        };

        let story = make("agent.script.storyPlaceholder", cx);
        let worldview = make("agent.script.worldviewPlaceholder", cx);
        let screenplay = make("agent.script.screenplayPlaceholder", cx);

        Self {
            store,
            story,
            worldview,
            screenplay,
            docs: Documents::default(),
            review: review::Review::default(),
            scale: PageScale::NORMAL,
            excerpt: Excerpt::default(),
            tab: Tab::Story,
            scroll,
            preview: None,
            history: History::Closed,
            restoring: false,
            saving: None,
            notice: None,
            keep,
            focus: cx.focus_handle(),
            project: None,
            asking: None,
            note: None,
        }
    }

    fn editor(&self, tab: Tab) -> Option<&Entity<Editor>> {
        match tab {
            Tab::Story => Some(&self.story),
            Tab::Worldview => Some(&self.worldview),
            Tab::Screenplay => Some(&self.screenplay),
            Tab::Storyboard | Tab::Dialogue => None,
        }
    }

    fn editing(&self, cx: &App) -> bool {
        self.editor(self.tab).is_some_and(|editor| editor.read(cx).editable)
    }

    fn notify_failure(&mut self, text: String, cx: &mut Context<Self>) {
        let id = self.notice.as_ref().map_or(0, |(_, id)| *id) + 1;
        let delay = (text.chars().count() as u64 * 80).clamp(1600, 5000);
        self.notice = Some((text, id));
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(delay)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice.as_ref().is_some_and(|(_, current)| *current == id) {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 结束当前文档的编辑：内容有变化时保存为新版本
    fn finish(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let tab = self.tab;
        let Some(editor) = self.editor(tab).cloned() else { return };

        let (changed, markdown) = editor.update(cx, |editor, cx| {
            if !editor.editable {
                return (false, String::new());
            }
            editor.stop(cx);
            let changed = editor.changed();
            if !changed {
                editor.unsaved = false;
            }
            (changed, editor.markdown())
        });

        if !changed || !self.writable(cx) {
            return;
        }

        let project = self.project.clone();
        let base = Some(self.docs.base);
        let saved = editor.read(cx);
        let markdown = if tab == Tab::Screenplay {
            let plain = |value: &str| value.replace("\\[", "[").replace("\\]", "]");
            screenplay::restore_sections(&saved.loaded, &plain(&saved.initial), &plain(&markdown))
        } else {
            screenplay::restore_sections(&saved.loaded, &saved.initial, &markdown)
        };
        let patch = match tab {
            Tab::Worldview => ScriptPatch { worldview: Some(markdown.clone()), base, ..Default::default() },
            Tab::Screenplay => {
                let Some(key) = self.docs.episode.clone() else { return };
                if !self.store.read(cx).board.as_ref().is_some_and(|board| board.episodes.iter().any(|ep| ep.key == key)) {
                    self.notify_failure(t("agent.script.saveFailed"), cx);
                    return;
                }
                let item = ScriptEpisodePatch { key: Some(key), screenplay: Some(markdown.clone()), ..Default::default() };
                ScriptPatch { episodes: Some(vec![item]), base, ..Default::default() }
            }
            _ => ScriptPatch { body: Some(markdown.clone()), base, ..Default::default() },
        };
        self.saving = Some(tab);
        editor.update(cx, |editor, _| editor.unsaved = true);
        cx.notify();

        let task = self.store.update(cx, |store, cx| store.save_script(patch, cx));

        cx.spawn(async move |this, cx| {
            let result = task.await;

            let _ = this.update(cx, |this, cx| {
                if this.project != project || this.saving != Some(tab) {
                    return;
                }
                this.saving = None;

                match result {
                    Ok(_) => {
                        editor.update(cx, |editor, _| {
                            editor.loaded = markdown;
                            editor.unsaved = false;
                        });
                    }
                    Err(error) => this.notify_failure(failure_text(&error, "agent.script.saveFailed"), cx),
                }

                cx.notify();
            });
        })
        .detach();
    }

    /// 只读文档里选中的文字与选区位置：编辑、预览与故事板页签里不提供
    fn picked(&self, cx: &App) -> Option<(String, Bounds<Pixels>)> {
        if !self.writable(cx) || self.asking.is_some() || self.note.is_some() || self.saving.is_some() || self.docs.sheet.is_some() {
            return None;
        }

        let editor = self.editor(self.tab)?.read(cx);

        if editor.editable || editor.model.collapsed() {
            return None;
        }

        let text = editor.model.selected_text().trim().to_owned();
        let bounds = editor.selection_rect.get()?;

        (!text.is_empty()).then_some((text, bounds))
    }

    fn ask(&mut self, text: String, question: &str, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let quote: String =
            if text.chars().count() > MAX_QUOTE { format!("{}…", text.chars().take(MAX_QUOTE).collect::<String>()) } else { text };
        let input = cx.new(|cx| TextareaState::new(window, cx).placeholder(t("agent.workspace.askPlaceholder")));
        let mut seed = format!("{} ", t_with("agent.workspace.quote", &[("text", quote)]));
        if !question.is_empty() {
            seed.push_str(question);
            seed.push(' ');
        }

        input.update(cx, |state, cx| state.set_value(seed, window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { shift: false, .. } = event {
                if !this.writable(cx) || !this.asking.as_ref().is_some_and(|ask| ask.input.entity_id() == input.entity_id()) {
                    return;
                }
                let text = input.read(cx).value().to_string();
                this.asking = None;
                this.store.update(cx, |store, cx| store.send(text, cx));
                cx.notify();
                let _ = window;
            }
        })
        .detach();

        let handle = input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.asking = Some(Ask { bounds, input });
        cx.notify();
    }

    fn toggle_history(&mut self, cx: &mut Context<Self>) {
        if self.editing(cx) || self.saving.is_some() {
            return;
        }
        self.clear_script_popups();
        let project = self.project.clone();
        if !matches!(self.history, History::Closed) {
            self.history = History::Closed;
            cx.notify();
            return;
        }

        self.history = History::Loading;
        cx.notify();

        let task = self.store.update(cx, |store, cx| store.script_versions(cx));

        cx.spawn(async move |this, cx| {
            let result = task.await;

            let _ = this.update(cx, |this, cx| {
                if this.project != project || matches!(this.history, History::Closed) {
                    return;
                }

                match result {
                    Ok(list) => this.history = History::Open(list),
                    Err(error) => {
                        this.history = History::Open(Vec::new());
                        this.notify_failure(failure_text(&error, "agent.script.historyFailed"), cx);
                    }
                }

                cx.notify();
            });
        })
        .detach();
    }

    fn open_version(&mut self, number: i64, cx: &mut Context<Self>) {
        let project = self.project.clone();
        self.docs.preview_request = Some(number);
        self.history = History::Closed;
        cx.notify();

        let task = self.store.update(cx, |store, cx| store.script_version(number, cx));

        cx.spawn(async move |this, cx| {
            let result = task.await;

            let _ = this.update(cx, |this, cx| {
                if this.project != project || this.docs.preview_request != Some(number) || this.editing(cx) {
                    return;
                }
                this.docs.preview_request = None;
                match result {
                    Ok(detail) => {
                        this.clear_script_popups();
                        this.preview = Some(Preview::from(detail));
                        this.scroll.set_offset(point(px(0.), px(0.)));
                    }
                    Err(error) => this.notify_failure(failure_text(&error, "agent.script.loadVersionFailed"), cx),
                }

                cx.notify();
            });
        })
        .detach();
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        if self.restoring || !self.permitted(cx) {
            return;
        }
        let project = self.project.clone();
        let Some(number) = self.preview.as_ref().map(|preview| preview.number) else { return };

        self.restoring = true;
        cx.notify();

        let task = self.store.update(cx, |store, cx| store.restore_script(number, cx));

        cx.spawn(async move |this, cx| {
            let result = task.await;

            let _ = this.update(cx, |this, cx| {
                if this.project != project {
                    return;
                }
                this.restoring = false;

                match result {
                    Ok(_) => this.preview = None,
                    Err(error) => this.notify_failure(failure_text(&error, "agent.script.restoreFailed"), cx),
                }

                cx.notify();
            });
        })
        .detach();
    }

    fn back(&mut self, cx: &mut Context<Self>) {
        self.preview = None;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn select_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.editing(cx) || self.saving.is_some() || self.restoring {
            return;
        }

        self.clear_script_popups();
        self.docs.highlight = None;
        self.docs.jump = None;
        self.docs.preview_request = None;
        self.docs.initialized = true;
        self.tab = tab;
        self.history = History::Closed;
        self.scroll.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    fn download(&mut self, cx: &mut Context<Self>) {
        let Some(board) = self.store.read(cx).board.clone() else { return };
        self.download_markdown(&board.project.name, export::markdown(&board), cx);
    }

    fn download_markdown(&mut self, title: &str, markdown: String, cx: &mut Context<Self>) {
        let name = export::file_name(title);
        let directory = directories::UserDirs::new()
            .and_then(|dirs| dirs.download_dir().map(std::path::Path::to_path_buf))
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        let picked = cx.prompt_for_new_path(&directory, Some(&name));

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };

            if std::fs::write(&path, markdown).is_err() {
                let _ = this.update(cx, |this, cx| this.notify_failure(t("agent.script.saveFailed"), cx));
            }
        })
        .detach();
    }

    // ---------- 渲染 ----------

    fn head_button(id: &'static str, name: &'static str, label: String, disabled: bool, p: Palette) -> Stateful<Div> {
        div()
            .id(id)
            .size(px(36.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(10.))
            .when(disabled, |el| el.opacity(0.4))
            .when(!disabled, |el| el.cursor_pointer().hover(move |s| s.bg(p.alpha1)))
            .child(icon(name, 20, p.secondary))
            .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
    }

    /// 卡头右侧的操作：历史版本、下载；查看历史版本时为恢复与返回
    fn header(&mut self, p: Palette, version: i64, has_script: bool, cx: &mut Context<Self>) -> Div {
        if let Some(preview) = &self.preview {
            let number = preview.number;
            let restoring = self.restoring;

            div()
                .flex()
                .items_center()
                .gap_2()
                .mr_1()
                .child(div().t_body().text_color(p.secondary).child(t_with("agent.script.viewing", &[("number", number.to_string())])))
                .when(number != version && self.permitted(cx), |row| {
                    row.child(
                        div()
                            .id("script-restore")
                            .h(px(32.))
                            .px_4()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(10.))
                            .t_body()
                            .font_weight(MEDIUM)
                            .bg(if restoring { p.disabled } else { p.accent })
                            .text_color(p.inverse)
                            .when(!restoring, |el| {
                                el.cursor_pointer().hover(|s| s.opacity(0.92)).on_click(cx.listener(|this, _, _, cx| this.restore(cx)))
                            })
                            .child(t("agent.script.restore")),
                    )
                })
                .child(
                    div()
                        .id("script-back")
                        .h(px(32.))
                        .px_3()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(10.))
                        .t_body()
                        .font_weight(MEDIUM)
                        .text_color(p.secondary)
                        .when(restoring, |el| el.opacity(0.5))
                        .when(!restoring, |el| {
                            el.cursor_pointer()
                                .hover(move |s| s.bg(p.alpha1).text_color(p.primary))
                                .on_click(cx.listener(|this, _, _, cx| this.back(cx)))
                        })
                        .child(t("agent.script.back")),
                )
        } else {
            let open = !matches!(self.history, History::Closed);
            let busy = self.editing(cx) || self.saving.is_some();

            div()
                .flex()
                .items_center()
                .child(
                    Self::head_button("script-dialogue", "voice", t("agent.script.dialogue"), busy, p)
                        .when(self.tab == Tab::Dialogue, |el| el.bg(p.alpha1))
                        .when(!busy, |el| el.on_click(cx.listener(|this, _, _, cx| this.toggle_dialogue(cx)))),
                )
                .when(self.writable(cx), |el| el.child(self.notes_button(p, busy, cx)))
                .child(self.compare_button(p, busy, cx))
                .when(version > 0, |row| {
                    row.child(
                        Self::head_button("script-history", "history", t("agent.script.history"), busy, p)
                            .when(open, |el| el.bg(p.alpha1))
                            .when(!busy, |el| el.on_click(cx.listener(|this, _, _, cx| this.toggle_history(cx)))),
                    )
                })
                .child(
                    Self::head_button("script-download", "download", t("agent.script.download"), !has_script, p)
                        .when(has_script, |el| el.on_click(cx.listener(|this, _, _, cx| this.download(cx)))),
                )
        }
    }

    fn toolbar(&self, p: Palette, editor: &Entity<Editor>, cx: &mut Context<Self>) -> Div {
        let model = &editor.read(cx).model;

        struct Item {
            id: &'static str,
            icon: &'static str,
            label: &'static str,
            keys: &'static str,
            active: bool,
            enabled: bool,
            run: Box<dyn Fn(&mut model::Model)>,
        }

        let item = |id, icon, label, keys, active: bool, enabled: bool, run: Box<dyn Fn(&mut model::Model)>| Item {
            id,
            icon,
            label,
            keys,
            active,
            enabled,
            run,
        };
        let mac = cfg!(target_os = "macos");
        let _ = mac;

        let groups: Vec<Vec<Item>> = vec![
            vec![
                item(
                    "heading1",
                    "format-h1",
                    "agent.script.format.heading1",
                    "⌘⌥1",
                    model.heading_active(1),
                    true,
                    Box::new(|m| m.toggle_heading(1)),
                ),
                item(
                    "heading2",
                    "format-h2",
                    "agent.script.format.heading2",
                    "⌘⌥2",
                    model.heading_active(2),
                    true,
                    Box::new(|m| m.toggle_heading(2)),
                ),
                item(
                    "heading3",
                    "format-h3",
                    "agent.script.format.heading3",
                    "⌘⌥3",
                    model.heading_active(3),
                    true,
                    Box::new(|m| m.toggle_heading(3)),
                ),
            ],
            vec![
                item(
                    "bold",
                    "format-bold",
                    "agent.script.format.bold",
                    "⌘B",
                    model.mark_active(doc::BOLD),
                    true,
                    Box::new(|m| m.toggle_mark(doc::BOLD)),
                ),
                item(
                    "italic",
                    "format-italic",
                    "agent.script.format.italic",
                    "⌘I",
                    model.mark_active(doc::ITALIC),
                    true,
                    Box::new(|m| m.toggle_mark(doc::ITALIC)),
                ),
                item(
                    "strike",
                    "format-strike",
                    "agent.script.format.strike",
                    "⌘⇧S",
                    model.mark_active(doc::STRIKE),
                    true,
                    Box::new(|m| m.toggle_mark(doc::STRIKE)),
                ),
            ],
            vec![
                item(
                    "bulletList",
                    "format-bullet",
                    "agent.script.format.bulletList",
                    "⌘⇧8",
                    model.list_active(false),
                    true,
                    Box::new(|m| m.toggle_list(false)),
                ),
                item(
                    "orderedList",
                    "format-ordered",
                    "agent.script.format.orderedList",
                    "⌘⇧7",
                    model.list_active(true),
                    true,
                    Box::new(|m| m.toggle_list(true)),
                ),
                item(
                    "quote",
                    "format-quote",
                    "agent.script.format.quote",
                    "⌘⇧B",
                    model.quote_active(),
                    true,
                    Box::new(|m| m.toggle_quote()),
                ),
            ],
            vec![
                item(
                    "undo",
                    "undo",
                    "agent.script.format.undo",
                    "⌘Z",
                    false,
                    model.can_undo(),
                    Box::new(|m| {
                        m.undo();
                    }),
                ),
                item(
                    "redo",
                    "redo",
                    "agent.script.format.redo",
                    "⌘⇧Z",
                    false,
                    model.can_redo(),
                    Box::new(|m| {
                        m.redo();
                    }),
                ),
            ],
        ];

        let keep = self.keep.clone();
        let mut bar = div()
            .flex()
            .items_center()
            .gap(px(2.))
            .ml_auto()
            .flex_none()
            .mt(px(-2.))
            .child(canvas(move |bounds, _, _| keep.set(bounds), |_, _, _, _| {}).absolute().size_full());

        for (index, group) in groups.into_iter().enumerate() {
            if index > 0 {
                bar = bar.child(div().mx_1().w(px(1.)).h(px(16.)).bg(p.alpha2));
            }

            for entry in group {
                let editor = editor.clone();
                let label = t(entry.label);
                let tip = format!("{label}  {}", entry.keys);
                let Item { id, icon: name, active, enabled, run, .. } = entry;
                let color = if !enabled {
                    p.disabled
                } else if active {
                    p.accent
                } else {
                    p.secondary
                };

                bar = bar.child(
                    div()
                        .id(SharedString::from(format!("format-{id}")))
                        .size(px(24.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(8.))
                        .when(enabled, |el| el.cursor_pointer().hover(move |s| s.bg(p.alpha1)))
                        .child(icon(name, 16, color))
                        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                        .on_mouse_down(MouseButton::Left, |_, window, cx| {
                            window.prevent_default();
                            cx.stop_propagation();
                        })
                        .when(enabled, |el| {
                            el.on_click(move |_, window, cx| {
                                editor.update(cx, |editor, cx| {
                                    editor.apply(|m| run(m), cx);
                                    window.focus(editor.focus_handle(), cx);
                                });
                            })
                        }),
                );
            }
        }

        bar.relative()
    }

    fn skeleton(&self, p: Palette) -> Div {
        let scale = self.scale;
        scale.page().v_flex().gap(scale.px(8.)).children(["w-full", "w-[74%]", "w-[90%]", "w-[53%]"].iter().enumerate().map(
            |(index, width)| {
                let fraction = match *width {
                    "w-full" => 1.,
                    "w-[74%]" => 0.74,
                    "w-[90%]" => 0.9,
                    _ => 0.53,
                };

                div().h(scale.px(16.)).w(relative(fraction)).rounded(scale.px(8.)).bg(p.surface_hover).with_animation(
                    ("script-skeleton", index),
                    Animation::new(Duration::from_secs(2)).repeat().with_easing(pulsating_between(0.5, 1.)),
                    |el, delta| el.opacity(delta),
                )
            },
        ))
    }

    fn history_menu(&self, p: Palette, version: i64, cx: &mut Context<Self>) -> Option<AnyElement> {
        if matches!(self.history, History::Closed) {
            return None;
        }

        let mut list = div().id("script-history-list").v_flex().gap(px(1.)).max_h(px(320.)).overflow_y_scroll();

        match &self.history {
            History::Open(versions) => {
                for item in versions {
                    let number = item.number;
                    let author = t(&format!("agent.script.author.{}", item.author));
                    let time = super::version_time(&item.created_at).unwrap_or_else(|| item.created_at.clone());
                    let line = t_with("agent.script.versionLine", &[("number", number.to_string()), ("author", author), ("time", time)]);

                    list = list.child(
                        div()
                            .id(("script-version", number as usize))
                            .h(px(36.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_2()
                            .px_2()
                            .rounded(px(12.))
                            .t_body()
                            .text_color(p.primary)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.surface_hover))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_version(number, cx)))
                            .child(div().flex_1().min_w_0().truncate().child(line))
                            .when(number == version, |row| {
                                row.child(div().flex_none().t_caption().text_color(p.tertiary).child(t("agent.script.current")))
                            }),
                    );
                }
            }
            _ => {
                list = list
                    .child(div().h(px(36.)).flex().items_center().px_2().t_body().text_color(p.tertiary).child(t("agent.script.loading")))
            }
        }

        Some(
            deferred(
                div()
                    .absolute()
                    .top(px(52.))
                    .right(px(88.))
                    .w(px(288.))
                    .p_2()
                    .rounded(px(20.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .occlude()
                    .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                        this.history = History::Closed;
                        cx.notify();
                    }))
                    .child(list),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn notice(&self, p: Palette) -> Option<AnyElement> {
        let (text, _) = self.notice.as_ref()?;

        Some(
            deferred(
                div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center().child(
                    div()
                        .min_h(px(40.))
                        .max_w(relative(0.9))
                        .px_4()
                        .py(px(10.))
                        .rounded(px(12.))
                        .bg(p.surface)
                        .shadow(p.popover())
                        .t_body()
                        .text_color(p.primary)
                        .child(text.clone()),
                ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }
}

impl Focusable for ScriptStage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for ScriptStage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = cx.theme();
        let (board, key, writing) = {
            let store = self.store.read(cx);
            (store.board.clone(), store.project.clone(), store.writing_script())
        };

        if self.project != key {
            self.project = key;
            self.tab = Tab::Story;
            self.preview = None;
            self.history = History::Closed;
            self.restoring = false;
            self.saving = None;
            self.notice = None;
            self.docs = Documents::default();
            self.review = review::Review::default();
            self.clear_script_popups();
            self.scroll.set_offset(point(px(0.), px(0.)));
            for editor in [&self.story, &self.worldview, &self.screenplay] {
                editor.update(cx, |editor, cx| {
                    if editor.editable {
                        editor.stop(cx);
                    }
                    editor.load("", cx);
                });
            }
        }

        let radius = px(20.);
        let ring = vec![BoxShadow {
            color: if p.dark { gpui_kit::rgba(0xF1EEE714).into() } else { gpui_kit::rgba(0x0000004D).into() },
            offset: point(px(0.), px(0.)),
            blur_radius: if p.dark { px(0.) } else { px(1.) },
            spread_radius: if p.dark { px(1.) } else { px(0.) },
            inset: false,
        }];

        let Some(board) = board.filter(|board| self.project.as_ref() == Some(&board.project.key)) else {
            return div()
                .w_full()
                .max_w(px(Stage::Script.width()))
                .h_full()
                .rounded(radius)
                .bg(p.background)
                .shadow(ring)
                .flex()
                .items_center()
                .justify_center()
                .t_body()
                .text_color(p.tertiary)
                .child(t("agent.script.loading"))
                .into_any_element();
        };

        let version = board.project.script_version;
        let has_script = board.script.as_ref().is_some_and(|s| !s.body.trim().is_empty() || !s.worldview.trim().is_empty())
            || board.episodes.iter().any(|item| !item.screenplay.trim().is_empty());
        let mut episodes = self.preview.as_ref().map_or_else(|| board.episodes.clone(), |preview| preview.episodes.clone());
        episodes.sort_by_key(|item| item.number);
        self.sync_document(&board, &episodes, cx);
        let episode = episodes.iter().find(|item| self.docs.episode.as_ref() == Some(&item.key));
        let editing = self.editing(cx);
        let preview = self.preview.is_some();
        let current = self.editor(self.tab).cloned();
        let empty = current.as_ref().is_some_and(|editor| editor.read(cx).loaded.trim().is_empty());
        let hint = (current.is_some() && !editing && self.writable(cx) && self.tab != Tab::Screenplay)
            .then(|| div().mt(px(2.)).ml_auto().t_caption().text_color(p.disabled).truncate().child(t("agent.script.placeholder")));
        let analysis = match self.tab {
            Tab::Dialogue => screenplay::analyze(&episodes),
            Tab::Screenplay => screenplay::analyze(episode),
            _ => Default::default(),
        };
        self.sync_review(&board, &analysis, cx);
        let scale = self.scale;
        let mut excerpt = Excerpt::default();
        let content: AnyElement = match self.tab {
            Tab::Dialogue => self.dialogue_body(&episodes, &analysis, &mut excerpt, p, cx).into_any_element(),
            Tab::Screenplay if episode.is_none() => {
                scale.page().child(scale.body().text_color(p.tertiary).child(t("agent.script.noEpisodes"))).into_any_element()
            }
            Tab::Storyboard => {
                let (episodes, shots) = match &self.preview {
                    Some(preview) => (preview.episodes.clone(), preview.shots.clone()),
                    None => (board.episodes.clone(), board.shots.clone()),
                };

                storyboard::view(&episodes, &shots, &board.assets, scale, &mut excerpt, p).into_any_element()
            }
            _ if writing && empty && !preview && !editing => self.skeleton(p).into_any_element(),
            _ => {
                let editor = current.clone().unwrap();
                let saving = self.saving == Some(self.tab);

                scale.page().w_full().when(saving, |el| el.opacity(0.5)).when(saving, |el| el.occlude()).child(editor).into_any_element()
            }
        };

        self.excerpt = excerpt;
        let toolbar = if editing { current.as_ref().map(|editor| self.toolbar(p, editor, cx)) } else { None };
        let tabs = if self.tab == Tab::Dialogue {
            self.dialogue_header(&analysis, p, cx)
        } else {
            let row = div()
                .h(px(51.))
                .w_full()
                .h_flex()
                .items_start()
                .gap_4()
                .pt_6()
                .child(self.tabs(&episodes, p, editing, cx))
                .children(toolbar)
                .children(hint);
            div()
                .v_flex()
                .child(row)
                .when(self.tab == Tab::Screenplay && !editing, |el| {
                    el.children(episode.map(|episode| self.episode_header(episode, &analysis, p, cx)))
                })
                .when(self.tab != Tab::Screenplay, |el| {
                    el.children(self.review_nav(p, cx).map(|row| row.py(px(8.)).border_t_1().border_color(p.alpha2)))
                })
        };
        let body = div().v_flex().size_full().child(div().px(px(48.)).flex_none().border_b_1().border_color(p.alpha2).child(tabs)).child(
            div()
                .id("script-scroll")
                .min_h_0()
                .flex_1()
                .overflow_y_scroll()
                .track_scroll(&self.scroll)
                .vertical_scrollbar(&self.scroll)
                .child(div().px(scale.px(48.)).child(content)),
        );

        let pill = self.selection_pill(p, cx);
        let notes = self.notes_popup(&board, p, cx);
        let note = self.note_popup(p, cx);
        let controls = self.screen_popup(&analysis, p, cx);
        let composer = self.asking.as_ref().map(|ask| {
            let position = point(ask.bounds.center().x - px(180.), ask.bounds.bottom() + px(8.));

            deferred(
                anchored().position(position).anchor(Anchor::TopLeft).snap_to_window_with_margin(px(16.)).child(
                    div()
                        .w(px(360.))
                        .p_2()
                        .rounded(px(20.))
                        .bg(p.surface)
                        .shadow(p.popover())
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.asking = None;
                            cx.notify();
                        }))
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                this.asking = None;
                                cx.stop_propagation();
                                cx.notify();
                            }
                        }))
                        .child(Textarea::new(&ask.input).h(px(96.))),
                ),
            )
            .with_priority(2)
            .into_any_element()
        });

        let history = self.history_menu(p, version, cx);
        let notice = self.notice(p);
        let header = self.header(p, version, has_script, cx);

        div()
            .id("script-card")
            .relative()
            .track_focus(&self.focus)
            .size_full()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && (this.note.is_some() || this.docs.sheet.is_some() || this.asking.is_some()) {
                    this.clear_script_popups();
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                if event.keystroke.key == "escape"
                    && crate::workspace::card::Fullscreen::get(cx)
                    && !this.editing(cx)
                    && matches!(this.history, History::Closed)
                {
                    crate::workspace::card::Fullscreen::set(false, cx);
                    cx.stop_propagation();
                }
            }))
            .child(
                crate::workspace::card::CardShell::new(Stage::Script, t(Stage::Script.label_key()))
                    .actions([header.into_any_element()])
                    .scroll(false)
                    .body(body),
            )
            .children(history)
            .children(controls)
            .children(pill)
            .children(composer)
            .children(notes)
            .children(note)
            .children(notice)
            .into_any_element()
    }
}
