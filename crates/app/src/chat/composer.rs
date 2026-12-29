//! 输入框：多行文字（带 @ 引用的内联标记）、技能、本机文件、模型选择、发送、停止与排队

use std::collections::HashSet;
use std::sync::Arc;

mod drafts;

use gpui_kit::base::StyledExt as _;
use gpui_kit::component::Sizable as _;
use gpui_kit::component::input::{InlineToken, InputContent, InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use shotpoet_core::agent::{MessageInput, ProjectPatch, TextContent};
use shotpoet_core::api::models::Kind;

use super::{
    visuals::{self, ProjectMention, mention_key, to_mention},
    widgets::{Tip, alpha, backdrop, popup, thumb},
};
use crate::{
    i18n::{t, t_with},
    store::{
        AppStore, StoreEvent,
        chat::{AttachError, Attached, Conversation, Draft, FileKind, check_attachment},
    },
    theme::{Palette, ThemeExt, Typography},
    ui::{icon, switch},
};

/// 要求修改的结果卡：输入框上方显示它的胶囊，发送时随消息带上卡的标识
#[derive(Clone)]
pub struct ResultsRef {
    pub key: String,
    pub label: String,
    pub icon: &'static str,
}

pub enum ComposerEvent {
    /// 移除了要求修改的结果卡
    ResultsRemoved,
    /// 带着结果卡的引用发出了消息
    ResultsSent,
}

impl EventEmitter<ComposerEvent> for Composer {}

/// @ 面板：`start` 为 @ 在文字里的字节位置，`query` 为其后输入的文字
struct Picker {
    start: usize,
    query: String,
    highlight: usize,
    /// 进入资源库的某个分类（`image` 或 `video`）后为缩略图网格
    view: Option<&'static str>,
}

pub struct Composer {
    store: Entity<AppStore>,
    drafts: drafts::Drafts,
    editor: Entity<TextareaState>,
    attachments: Vec<Attached>,
    skill: Option<String>,
    results: Option<ResultsRef>,
    placeholder: String,
    next_file: u64,
    model_open: bool,
    model_kind: Kind,
    skills_open: bool,
    picker: Option<Picker>,
    /// Agent 工作时可以停止
    stoppable: bool,
    queueable: bool,
    _subscriptions: Vec<Subscription>,
}

impl Composer {
    pub fn new(store: Entity<AppStore>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = t("agent.composer.placeholder");
        let editor = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10));
        editor.update(cx, |editor, _| editor.set_editor_paddings(Edges::all(px(0.))));
        let weak = cx.entity().downgrade();

        let mut subscriptions = vec![
            cx.subscribe_in(&editor, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::Change => this.on_change(window, cx),
                InputEvent::PressEnter { secondary: true, .. } => this.send(window, cx),
                _ => {}
            }),
            cx.subscribe_in(&store, window, |this, _, event: &StoreEvent, window, cx| match event {
                StoreEvent::ConversationChanged(selection) => this.switch_draft((**selection).clone(), window, cx),
                StoreEvent::FirstConversation(key) => this.first_conversation(key, window, cx),
                StoreEvent::DiscardConversation(key) => this.drafts.discard(key),
                StoreEvent::SendFailed(key, draft) => this.keep_failed(key.clone(), (**draft).clone(), window, cx),
                StoreEvent::Restore(content) => this.restore_content((**content).clone(), window, cx),
                _ => {}
            }),
            cx.observe(&store, |_, _, cx| cx.notify()),
        ];

        // 引用面板与几个快捷键在文字输入处理之前拦截：上下键、回车、Tab、Esc、⌥↩、空输入框里的「/」
        subscriptions.push(cx.intercept_keystrokes(move |event, window, app| {
            let Some(this) = weak.upgrade() else { return };
            let handled = this.update(app, |this, cx| this.on_keystroke(&event.keystroke, window, cx));

            if handled {
                app.stop_propagation();
            }
        }));

        store.update(cx, |store, cx| store.load_skills(cx));

        Self {
            drafts: drafts::Drafts::new(store.read(cx).conversation()),
            store,
            editor,
            attachments: Vec::new(),
            skill: None,
            results: None,
            placeholder,
            next_file: 0,
            model_open: false,
            model_kind: Kind::Image,
            skills_open: false,
            picker: None,
            stoppable: false,
            queueable: false,
            _subscriptions: subscriptions,
        }
    }

    pub fn set_placeholder(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.placeholder != text {
            self.placeholder = text;
            let _ = window;
            cx.notify();
        }
    }

    pub fn set_results(&mut self, results: Option<ResultsRef>, cx: &mut Context<Self>) {
        self.results = results;
        cx.notify();
    }

    /// Agent 工作时：没有内容的发送按钮换成停止按钮，有内容时可以排队
    pub fn set_running(&mut self, running: bool, cx: &mut Context<Self>) {
        if self.stoppable != running {
            self.stoppable = running;
            self.queueable = running;
            cx.notify();
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.clone();

        window.defer(cx, move |window, cx| {
            editor.update(cx, |editor, cx| {
                editor.focus(window, cx);
                let end = editor.value().len();
                editor.set_cursor_position(offset_position(editor.value().as_ref(), end), window, cx);
            });
        });
    }

    /// 放进开场提示等文字并聚焦
    pub fn fill(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.set_value(text.to_owned(), window, cx));
        self.focus(window, cx);
    }

    fn snapshot(&self, cx: &App) -> Draft {
        let editor = self.editor.read(cx);
        let tokens =
            editor.tokens().iter().map(|span| (span.range(), span.token().id().to_string(), span.token().label().to_string())).collect();

        Draft {
            text: editor.value().to_string(),
            tokens,
            files: self.attachments.clone(),
            skill: self.skill.clone(),
            selection: self.store.read(cx).selection.clone(),
        }
    }

    fn apply(&mut self, draft: Draft, window: &mut Window, cx: &mut Context<Self>) {
        let mut content = InputContent::new(draft.text.clone());

        for (range, id, label) in &draft.tokens {
            if let Ok(next) = content
                .clone()
                .with_token(range.clone(), InlineToken::new(id.clone(), draft.text[range.clone()].to_owned()).with_label(label.clone()))
            {
                content = next;
            }
        }

        self.editor.update(cx, |editor, cx| editor.set_value(content, window, cx));
        self.attachments = draft.files;
        self.skill = draft.skill;
        self.store.update(cx, |store, cx| {
            store.selection = draft.selection;
            if let Some(board) = &store.board {
                store.selection.prune(board);
            }
            cx.notify();
        });
        cx.notify();
    }

    /// 文字里的引用排在工作台的勾选之前，同一对象只传一次
    fn message(&self, draft: &Draft, cx: &mut Context<Self>) -> Option<MessageInput> {
        let mut seen = HashSet::new();
        let mentions = draft
            .tokens
            .iter()
            .map(|(_, id, _)| id)
            .chain(&draft.selection.picked)
            .filter(|id| seen.insert(*id))
            .map(|id| to_mention(id))
            .collect();
        let input = MessageInput {
            text: draft.text.trim().to_owned(),
            mentions,
            scope: if draft.selection.scoped { "mentions".into() } else { String::new() },
            skill: draft.skill.clone().unwrap_or_default(),
            results: self.results.as_ref().map(|results| results.key.clone()).unwrap_or_default(),
            ..MessageInput::default()
        };
        let issue = if draft.selection.changed { Some(t("agentSelection.removed")) } else { self.store.read(cx).mention_issue(&input) };
        if let Some(issue) = issue {
            self.store.update(cx, |store, cx| store.chat_toast(issue, false, cx));
            return None;
        }
        Some(input)
    }

    fn ready(&self, cx: &App) -> bool {
        !self.editor.read(cx).value().trim().is_empty() || !self.attachments.is_empty() || self.skill.is_some()
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) {
            return;
        }

        let draft = self.snapshot(cx);
        let Some(input) = self.message(&draft, cx) else { return };
        let had_results = self.results.is_some();

        self.clear(window, cx);
        self.store.update(cx, |store, cx| {
            store.selection = Default::default();
            store.deliver(input, Some(draft), cx);
        });

        if had_results {
            cx.emit(ComposerEvent::ResultsSent);
        }
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |editor, cx| editor.set_value(String::new(), window, cx));
        self.attachments.clear();
        self.skill = None;
        self.picker = None;
        cx.notify();
    }

    /// 回退到一条用户消息之前，它的内容放回输入框（输入框里已有内容时接在后面）
    fn restore_content(&mut self, content: TextContent, window: &mut Window, cx: &mut Context<Self>) {
        let mut current = self.snapshot(cx);
        let mut text = current.text.clone();
        let mut tokens = current.tokens.clone();

        if !text.is_empty() {
            text.push('\n');
        }

        let visuals = self.store.read(cx);
        let body = content.text;
        let mut found: Vec<(std::ops::Range<usize>, String, String)> = Vec::new();

        // 文字里的 @ 名称换回引用，找不到的引用与附件接在末尾
        let mut refs: Vec<(String, String)> = content
            .mentions
            .iter()
            .map(|mention| {
                let key = mention_key(mention);
                let name = visuals::visual(visuals, &key).name;

                (key, name)
            })
            .collect();
        refs.sort_by_key(|(_, name)| std::cmp::Reverse(name.len()));

        for (key, name) in &refs {
            let token = format!("@{name}");
            if let Some(at) = body.find(&token) {
                found.push((at..at + token.len(), key.clone(), name.clone()));
            }
        }
        found.sort_by_key(|(range, ..)| range.start);
        found.dedup_by(|b, a| b.0.start < a.0.end);

        let offset = text.len();
        text.push_str(&body);
        for (range, key, name) in found {
            tokens.push((range.start + offset..range.end + offset, key, name));
        }

        current.selection.scoped |= content.scope.as_deref() == Some("mentions");
        let mut remaining = Vec::new();
        for mention in &content.mentions {
            let key = mention_key(mention);
            if tokens.iter().skip(current.tokens.len()).any(|(_, id, _)| *id == key) {
                continue;
            }
            if mention.asset.is_some() || mention.shot.is_some() {
                if !current.selection.contains(&key) {
                    current.selection.picked.push(key);
                }
            } else {
                remaining.push(key);
            }
        }
        for key in remaining.into_iter().chain(content.files.iter().map(|file| format!("file:{file}"))) {
            let name = visuals::visual(visuals, &key).name;
            let token = format!("@{name}");

            text.push(' ');
            let start = text.len();
            text.push_str(&token);
            tokens.push((start..text.len(), key, name));
        }

        self.apply(Draft { text, tokens, ..current }, window, cx);
        self.focus(window, cx);
    }

    // ---------- 键盘 ----------

    fn editor_focused(&self, window: &Window, cx: &App) -> bool {
        self.editor.read(cx).focus_handle(cx).is_focused(window)
    }

    fn on_keystroke(&mut self, keystroke: &Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.editor_focused(window, cx) || self.store.read(cx).agent_exit_pending() {
            return false;
        }

        let key = keystroke.key.as_str();
        let plain = !keystroke.modifiers.platform && !keystroke.modifiers.control && !keystroke.modifiers.alt;

        if self.picker.is_some() && plain {
            match key {
                "up" => return self.move_highlight(-1, cx),
                "down" => return self.move_highlight(1, cx),
                "enter" | "tab" => return self.choose_highlighted(window, cx),
                "escape" => {
                    self.picker = None;
                    cx.notify();
                    return true;
                }
                _ => {}
            }
        }

        if key == "enter" && keystroke.modifiers.alt && self.queueable {
            self.enqueue(window, cx);
            return true;
        }

        if key == "escape" && plain && self.stoppable && !self.skills_open {
            self.store.update(cx, |store, cx| store.stop(cx));
            return true;
        }

        // 输入框为空时输入「/」打开技能菜单
        if key == "/"
            && plain
            && self.editor.read(cx).value().trim().is_empty()
            && self.store.read(cx).chat.skills.as_ref().is_some_and(|skills| !skills.is_empty())
        {
            self.skills_open = true;
            cx.notify();
            return true;
        }

        false
    }

    fn enqueue(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_send(cx) || self.results.is_some() {
            return;
        }

        let Some(session) = self.store.read(cx).session.as_ref().map(|session| session.key.clone()) else { return };
        let draft = self.snapshot(cx);
        let Some(input) = self.message(&draft, cx) else { return };

        self.clear(window, cx);
        self.store.update(cx, |store, cx| {
            store.selection = Default::default();
            store.enqueue(&session, input, draft, cx);
        });
    }

    // ---------- @ 引用 ----------

    fn on_change(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.read(cx);
        let value = editor.value().to_string();
        let cursor = editor.cursor().min(value.len());
        let inside_token = editor.tokens().iter().any(|span| span.range().start < cursor && cursor <= span.range().end);

        // 光标前最近的 @：与光标之间没有空白，且 @ 前是开头或空白
        let before = &value[..cursor];
        let picker = before.rfind('@').filter(|_| !inside_token).and_then(|at| {
            let query = &before[at + 1..];
            let lead_ok = at == 0 || before[..at].chars().last().is_some_and(char::is_whitespace);
            let covered = editor.tokens().iter().any(|span| span.range().contains(&at));

            (lead_ok && !covered && !query.contains(char::is_whitespace)).then(|| (at, query.to_owned()))
        });

        self.picker = match picker {
            Some((start, query)) => {
                let highlight = self.picker.as_ref().filter(|picker| picker.query == query).map_or(0, |picker| picker.highlight);

                Some(Picker { start, query, highlight, view: self.picker.as_ref().and_then(|picker| picker.view) })
            }
            None => None,
        };

        if self.picker.is_some() {
            self.store.update(cx, |store, cx| store.chat_load_library(cx));
        }
        cx.notify();
    }

    /// 资源库里的图片与视频：作为 `file:<文件名>` 引用
    fn library_items(&self, query: &str, cx: &App) -> Vec<ProjectMention> {
        use shotpoet_core::api::library::MediaKind;

        self.store
            .read(cx)
            .chat
            .library
            .iter()
            .filter(|upload| matches!(upload.output.kind, MediaKind::Image | MediaKind::Video) && upload.output.deleted_at.is_none())
            .filter(|upload| {
                query.is_empty()
                    || [upload.display_name(), &upload.output.title, &upload.output.id, &upload.title]
                        .iter()
                        .any(|value| value.to_lowercase().contains(query))
            })
            .map(|upload| {
                let video = matches!(upload.output.kind, MediaKind::Video);

                ProjectMention {
                    mention: format!("file:{}", upload.output.id),
                    name: upload.display_name().to_owned(),
                    image: upload.output.image.clone().or_else(|| (!video).then(|| upload.output.file.clone()).flatten()),
                    icon: if video { "type-video" } else { "type-image" },
                    group: if video { "video" } else { "image" },
                }
            })
            .collect()
    }

    /// 面板里可以选用的项：根层为项目对象，搜索时另有匹配的资源库图片与视频；进入分类后只有该分类的内容
    fn picker_items(&self, cx: &App) -> Vec<ProjectMention> {
        let Some(picker) = self.picker.as_ref() else { return Vec::new() };
        let query = picker.query.to_lowercase();
        let matches = |item: &ProjectMention| query.is_empty() || item.name.to_lowercase().contains(&query);

        if let Some(view) = picker.view {
            return self.library_items(&query, cx).into_iter().filter(|item| item.group == view).collect();
        }

        let mut items: Vec<ProjectMention> =
            visuals::project_mentions(self.store.read(cx)).into_iter().filter(|item| matches(item)).collect();

        if !query.is_empty() {
            items.extend(self.library_items(&query, cx).into_iter().take(8));
        }

        items
    }

    fn move_highlight(&mut self, delta: i64, cx: &mut Context<Self>) -> bool {
        let count = self.picker_items(cx).len();

        if let Some(picker) = self.picker.as_mut().filter(|_| count > 0) {
            picker.highlight = (picker.highlight as i64 + delta).rem_euclid(count as i64) as usize;
            cx.notify();
        }

        true
    }

    fn choose_highlighted(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let items = self.picker_items(cx);
        let index = self.picker.as_ref().map_or(0, |picker| picker.highlight);

        match items.get(index).cloned() {
            Some(item) => {
                self.choose(item, window, cx);
                true
            }
            None => false,
        }
    }

    /// 选用一个项目对象：@ 与其后的文字换成一个引用标记
    fn choose(&mut self, item: ProjectMention, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.picker.take() else { return };
        let cursor = self.editor.read(cx).cursor();
        let token = InlineToken::new(item.mention.clone(), format!("@{}", item.name)).with_label(item.name.clone());

        self.editor.update(cx, |editor, cx| {
            if editor.replace_range_with_token(picker.start..cursor, token, window, cx).is_ok() {
                editor.insert(" ", window, cx);
            }
        });
        cx.notify();
    }

    // ---------- 本机文件 ----------

    pub fn pick_files(&mut self, cx: &mut Context<Self>) {
        let Some(read) = self.begin_read(cx) else { return };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: None });

        cx.spawn(async move |this, cx| {
            let paths = picked.await.ok().and_then(Result::ok).flatten().unwrap_or_default();
            let files = shotpoet_core::spawn(async move {
                let mut files = Vec::new();

                for path in paths {
                    let name = path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default();

                    if let Ok(data) = tokio_read(&path).await {
                        files.push((name, data));
                    }
                }

                files
            })
            .await
            .unwrap_or_default();

            let _ = this.update(cx, |this, cx| this.finish_read(read, files, cx));
        })
        .detach();
    }

    pub fn add_files(&mut self, files: Vec<(String, Vec<u8>)>, cx: &mut Context<Self>) {
        if let Some(key) = self.current_conversation(cx) {
            self.attach_files(key, files, cx);
        }
    }

    fn attach_files(&mut self, key: Conversation, files: Vec<(String, Vec<u8>)>, cx: &mut Context<Self>) {
        let attachments = if self.drafts.bound.as_ref() == Some(&key) {
            &mut self.attachments
        } else {
            &mut self.drafts.saved.entry(key).or_default().files
        };
        let mut total: usize = attachments.iter().map(|file| file.data.len()).sum();
        let mut texts: usize = attachments.iter().filter(|file| file.kind == FileKind::Text).map(|file| file.data.len()).sum();

        for (name, data) in files {
            let kind = match check_attachment(&name, data.len(), total, texts) {
                Ok(kind) => kind,
                Err(AttachError::Unsupported) => {
                    self.store.update(cx, |store, cx| store.chat_toast(t("agent.composer.unsupported"), false, cx));
                    continue;
                }
                Err(AttachError::TooLarge { mb }) => {
                    self.store.update(cx, |store, cx| {
                        store.chat_toast(t_with("agent.composer.tooLarge", &[("size", mb.to_string())]), false, cx)
                    });
                    continue;
                }
            };

            total += data.len();
            if kind == FileKind::Text {
                texts += data.len();
            }

            self.next_file += 1;
            let image = (kind == FileKind::Image).then(|| crate::images::decode(data.clone(), None)).flatten();

            attachments.push(Attached { id: self.next_file, name, kind, data: Arc::new(data), image });
        }

        cx.notify();
    }

    // ---------- 模型 ----------

    fn save_models(&mut self, patch: ProjectPatch, cx: &mut Context<Self>) {
        self.store.update(cx, |store, cx| store.save_models(patch, cx));
    }

    fn model_button(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (image, video) = {
            let store = self.store.read(cx);
            let project = store
                .board
                .as_ref()
                .map(|board| (board.project.image_model.clone(), board.project.video_model.clone()))
                .unwrap_or_default();

            (picked(&project.0), picked(&project.1))
        };
        let auto = image.is_none() && video.is_none();
        let button = div().id("model").flex_none().cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
            this.model_open = !this.model_open;
            this.store.update(cx, |store, cx| store.chat_load_models(cx));
            cx.notify();
        }));

        if auto {
            button
                .h(px(36.))
                .pl(px(8.))
                .pr(px(12.))
                .flex()
                .items_center()
                .gap(px(8.))
                .rounded_full()
                .t_body()
                .text_color(p.primary)
                .hover(|s| s.bg(p.surface_hover))
                .when(self.model_open, |s| s.bg(p.surface_hover))
                .child(icon("cube", 20, p.primary))
                .child(t("agent.composer.auto"))
                .into_any_element()
        } else {
            let names = self
                .store
                .read(cx)
                .chat
                .models
                .iter()
                .filter(|model| Some(&model.id) == image.as_ref() || Some(&model.id) == video.as_ref())
                .map(|model| model.name.clone())
                .collect::<Vec<_>>()
                .join(" · ");

            button
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(alpha(p.accent, if self.model_open { 0.16 } else { 0.08 }))
                .hover(|s| s.bg(alpha(p.accent, 0.16)))
                .child(icon("cube", 20, p.accent))
                .tip(names)
                .into_any_element()
        }
    }

    fn model_popup(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let store = self.store.read(cx);
        let (image, video) =
            store.board.as_ref().map(|board| (picked(&board.project.image_model), picked(&board.project.video_model))).unwrap_or_default();
        let auto = image.is_none() && video.is_none();
        let kind = self.model_kind;
        let defaults = |kind: Kind| {
            shotpoet_core::api::models::default_model(&store.chat.models, kind).map(|model| model.id.clone()).unwrap_or_default()
        };
        let value = if auto {
            Some(defaults(kind))
        } else if kind == Kind::Image {
            image.clone()
        } else {
            video.clone()
        };
        let models: Vec<(String, String)> =
            store.chat.models.iter().filter(|model| model.kind == kind).map(|model| (model.id.clone(), model.name.clone())).collect();
        let (default_image, default_video) = (defaults(Kind::Image), defaults(Kind::Video));

        let tab = |id: &'static str, label: String, target: Kind| {
            let active = kind == target;

            div()
                .id(id)
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded_full()
                .t_body()
                .cursor_pointer()
                .text_color(if active { p.primary } else { p.secondary })
                .when(active, |s| s.bg(p.surface_hover))
                .child(label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.model_kind = target;
                    cx.notify();
                }))
        };

        popup(p)
            .w(px(400.))
            .h(px(528.))
            .p(px(0.))
            .child(
                div()
                    .h_flex()
                    .items_center()
                    .px(px(16.))
                    .h(px(52.))
                    .flex_none()
                    .child(div().h_flex().gap(px(4.)).flex_1().child(tab("model-image", t("common.image"), Kind::Image)).child(tab(
                        "model-video",
                        t("common.video"),
                        Kind::Video,
                    )))
                    .child(
                        div()
                            .id("model-auto")
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .cursor_pointer()
                            .t_body()
                            .text_color(p.secondary)
                            .child(t("agent.composer.auto"))
                            .child(
                                div()
                                    .w(px(32.))
                                    .h(px(20.))
                                    .rounded_full()
                                    .p(px(2.))
                                    .flex()
                                    .bg(if auto { p.accent } else { p.border })
                                    .when(auto, |s| s.justify_end())
                                    .child(div().size(px(16.)).rounded_full().bg(p.surface)),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let patch = if auto {
                                    ProjectPatch {
                                        image_model: Some(default_image.clone()),
                                        video_model: Some(default_video.clone()),
                                        ..ProjectPatch::default()
                                    }
                                } else {
                                    ProjectPatch {
                                        image_model: Some("auto".into()),
                                        video_model: Some("auto".into()),
                                        ..ProjectPatch::default()
                                    }
                                };
                                this.save_models(patch, cx);
                            })),
                    ),
            )
            .child(div().id("model-list").v_flex().flex_1().min_h_0().px(px(8.)).pb(px(8.)).overflow_y_scroll().children(
                models.into_iter().map(|(id, name)| {
                    let selected = value.as_deref() == Some(id.as_str());
                    let pick = id.clone();
                    let id_for_icon = id.clone();

                    div()
                        .id(SharedString::from(format!("model-{id}")))
                        .h(px(36.))
                        .flex_none()
                        .h_flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(8.))
                        .rounded(px(12.))
                        .t_body()
                        .text_color(if auto { p.disabled } else { p.primary })
                        .when(selected, |s| s.bg(p.surface_hover))
                        .when(!auto, |s| s.cursor_pointer().hover(|s| s.bg(p.surface_hover)))
                        .child(super::widgets::model_icon(
                            self.store.read(cx),
                            &id_for_icon,
                            if kind == Kind::Video { "video" } else { "image" },
                            20.,
                            p,
                        ))
                        .child(div().flex_1().min_w_0().truncate().child(name))
                        .when(selected, |s| s.child(icon("check", 16, p.accent)))
                        .when(!auto, |s| {
                            s.on_click(cx.listener(move |this, _, _, cx| {
                                let patch = if kind == Kind::Image {
                                    ProjectPatch { image_model: Some(pick.clone()), ..ProjectPatch::default() }
                                } else {
                                    ProjectPatch { video_model: Some(pick.clone()), ..ProjectPatch::default() }
                                };
                                this.save_models(patch, cx);
                                this.model_open = false;
                                cx.notify();
                            }))
                        })
                }),
            ))
    }

    // ---------- 渲染 ----------

    fn pill(
        &self,
        id: impl Into<ElementId>,
        name: String,
        visual: Option<(Option<Arc<Image>>, &'static str)>,
        remove: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let label = t_with("agent.composer.remove", &[("name", name.clone())]);

        div()
            .id(id)
            .h(px(24.))
            .max_w_full()
            .h_flex()
            .items_center()
            .gap(px(4.))
            .rounded_full()
            .bg(alpha(p.accent, 0.08))
            .pr(px(2.))
            .pl(px(4.))
            .t_caption()
            .text_color(p.accent)
            .when_some(visual, |s, (image, fallback)| {
                s.child(match image {
                    Some(image) => {
                        img(ImageSource::Image(image)).size(px(16.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
                    }
                    None => icon(fallback, 16, p.accent).into_any_element(),
                })
            })
            .child(div().min_w_0().truncate().child(name))
            .child(
                div()
                    .id("remove")
                    .size(px(20.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .cursor_pointer()
                    .hover(|s| s.bg(alpha(p.accent, 0.16)))
                    .child(icon("close", 12, p.accent))
                    .tip(label)
                    .on_click(cx.listener(move |this, _, _, cx| remove(this, cx))),
            )
    }

    fn picker_popup(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.picker_items(cx);
        let picker = self.picker.as_ref();
        let highlight = picker.map_or(0, |picker| picker.highlight);
        let view = picker.and_then(|picker| picker.view);
        let browsing = picker.is_some_and(|picker| picker.query.is_empty());
        let library = self.library_items("", cx);
        let (images, videos) =
            (library.iter().filter(|item| item.group == "image").count(), library.iter().filter(|item| item.group == "video").count());
        let store = self.store.read(cx);
        let rows: Vec<_> = items.iter().map(|item| (item.clone(), item.image.as_deref().and_then(|path| store.image(path)))).collect();
        let project_count = rows.iter().filter(|(item, _)| !item.mention.starts_with("file:")).count();
        let first_library = rows.iter().position(|(item, _)| item.mention.starts_with("file:"));
        let header = |label: String, count: usize| {
            div()
                .px(px(8.))
                .py(px(4.))
                .t_caption()
                .text_color(p.tertiary)
                .h_flex()
                .gap(px(6.))
                .child(label)
                .child(div().text_color(p.disabled).child(count.to_string()))
        };
        let choose = |this: &mut Self, item: ProjectMention, window: &mut Window, cx: &mut Context<Self>| {
            this.picker = Some(Picker {
                start: this.picker.as_ref().map_or(0, |picker| picker.start),
                query: String::new(),
                highlight: 0,
                view: None,
            });
            this.choose(item, window, cx);
        };

        if let Some(view) = view {
            return popup(p)
                .w(px(320.))
                .max_h(px(360.))
                .child(
                    div()
                        .id("picker-back")
                        .h(px(32.))
                        .h_flex()
                        .items_center()
                        .gap(px(4.))
                        .px(px(4.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .t_body_strong()
                        .text_color(p.primary)
                        .hover(|s| s.bg(p.surface_hover))
                        .child(icon("chevron-left", 20, p.secondary))
                        .child(t(if view == "video" { "common.video" } else { "common.image" }))
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(picker) = this.picker.as_mut() {
                                picker.view = None;
                                picker.highlight = 0;
                            }
                            cx.notify();
                        })),
                )
                .child(div().id("picker-grid").min_h_0().overflow_y_scroll().p(px(4.)).h_flex().flex_wrap().gap(px(4.)).children(
                    rows.into_iter().map(|(item, image)| {
                        let name = item.name.clone();
                        let pick = item.clone();

                        div()
                            .id(SharedString::from(format!("grid-{}", item.mention)))
                            .size(px(68.))
                            .flex_none()
                            .rounded(px(8.))
                            .overflow_hidden()
                            .cursor_pointer()
                            .child(thumb(image, px(68.), px(68.), 8., item.icon, p))
                            .tip(name)
                            .on_click(cx.listener(move |this, _, window, cx| choose(this, pick.clone(), window, cx)))
                    }),
                ))
                .into_any_element();
        }

        popup(p)
            .w(px(320.))
            .max_h(px(360.))
            .child(header(t("agent.composer.thisProject"), project_count))
            .child(
                div()
                    .id("picker-list")
                    .v_flex()
                    .min_h_0()
                    .overflow_y_scroll()
                    .when(rows.is_empty() && !browsing, |s| {
                        s.child(div().px(px(8.)).py(px(8.)).t_body().text_color(p.tertiary).child(t("agent.composer.noProject")))
                    })
                    .children(rows.into_iter().enumerate().flat_map(|(index, (item, image))| {
                        let pick = item.clone();
                        let row = div()
                            .id(SharedString::from(format!("mention-{}", item.mention)))
                            .h(px(36.))
                            .flex_none()
                            .h_flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(8.))
                            .rounded(px(12.))
                            .t_body()
                            .text_color(p.primary)
                            .cursor_pointer()
                            .when(index == highlight, |s| s.bg(p.surface_hover))
                            .hover(|s| s.bg(p.surface_hover))
                            .child(thumb(image, px(24.), px(24.), 8., item.icon, p))
                            .child(div().flex_1().min_w_0().truncate().child(item.name.clone()))
                            .on_click(cx.listener(move |this, _, window, cx| choose(this, pick.clone(), window, cx)))
                            .into_any_element();

                        match first_library {
                            Some(first) if first == index => {
                                vec![header(t("composer.mention.library"), 0).mt(px(8.)).into_any_element(), row]
                            }
                            _ => vec![row],
                        }
                    }))
                    .when(browsing, |list| {
                        list.child(div().h(px(8.)).flex_none()).children(
                            [("image", images, "common.image", "type-image"), ("video", videos, "common.video", "type-video")]
                                .into_iter()
                                .map(|(group, count, label, name)| {
                                    div()
                                        .id(SharedString::from(format!("picker-category-{group}")))
                                        .h(px(36.))
                                        .flex_none()
                                        .h_flex()
                                        .items_center()
                                        .gap(px(8.))
                                        .px(px(8.))
                                        .rounded(px(12.))
                                        .t_body()
                                        .text_color(p.primary)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.surface_hover))
                                        .child(icon(name, 20, p.secondary))
                                        .child(div().flex_1().min_w_0().child(t(label)))
                                        .child(div().t_caption().text_color(p.tertiary).child(count.to_string()))
                                        .child(icon("chevron-right", 16, p.tertiary))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(picker) = this.picker.as_mut() {
                                                picker.view = Some(group);
                                                picker.highlight = 0;
                                            }
                                            cx.notify();
                                        }))
                                }),
                        )
                    }),
            )
            .into_any_element()
    }

    fn skills_popup(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let skills = self.store.read(cx).chat.skills.clone().unwrap_or_default();

        popup(p).w(px(288.)).max_h(px(360.)).child(
            div()
                .id("skills-list")
                .v_flex()
                .overflow_y_scroll()
                .when(skills.is_empty(), |s| {
                    s.child(div().px(px(8.)).py(px(8.)).t_body().text_color(p.tertiary).child(t("agent.composer.noSkills")))
                })
                .children(skills.into_iter().map(|skill| {
                    let selected = self.skill.as_deref() == Some(skill.key.as_str());
                    let key = skill.key.clone();

                    div()
                        .id(SharedString::from(format!("skill-{}", skill.key)))
                        .flex_none()
                        .h_flex()
                        .items_start()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .cursor_pointer()
                        .hover(|s| s.bg(p.surface_hover))
                        .child(div().mt(px(1.)).child(icon("skill", 20, p.secondary)))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .v_flex()
                                .child(div().t_body().text_color(p.primary).truncate().child(skill.name.clone()))
                                .when(!skill.description.is_empty(), |s| {
                                    s.child(
                                        div().mt(px(2.)).t_caption().text_color(p.tertiary).line_clamp(2).child(skill.description.clone()),
                                    )
                                }),
                        )
                        .when(selected, |s| s.child(icon("check", 16, p.accent)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.skill = if this.skill.as_deref() == Some(key.as_str()) { None } else { Some(key.clone()) };
                            this.skills_open = false;
                            this.focus(window, cx);
                            cx.notify();
                        }))
                })),
        )
    }
}

fn picked(id: &str) -> Option<String> {
    (!id.is_empty() && id != "auto").then(|| id.to_owned())
}

/// 把字节位置换成编辑器的行列位置
fn offset_position(text: &str, offset: usize) -> gpui_kit::component::input::Position {
    let before = &text[..offset.min(text.len())];
    let line = before.matches('\n').count() as u32;
    let character = before.rsplit('\n').next().map_or(0, |last| last.encode_utf16().count()) as u32;

    gpui_kit::component::input::Position { line, character }
}

async fn tokio_read(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    std::fs::read(path)
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.current_conversation(cx).is_none() {
            return div().into_any_element();
        }
        let p = cx.theme();
        let ready = self.can_send(cx);
        let store = self.store.clone();
        let skill_name = self.skill.as_ref().map(|key| {
            let name = store.read(cx).skill_name(key);
            if name.is_empty() { key.clone() } else { name }
        });
        let tokens_store = store.clone();

        let mut pills: Vec<AnyElement> = Vec::new();

        if let Some(results) = self.results.clone() {
            pills.push(
                self.pill(
                    "pill-results",
                    results.label.clone(),
                    Some((None, results.icon)),
                    |this, cx| {
                        this.results = None;
                        cx.emit(ComposerEvent::ResultsRemoved);
                        cx.notify();
                    },
                    p,
                    cx,
                )
                .into_any_element(),
            );
        }

        if let Some(name) = skill_name {
            pills.push(
                self.pill(
                    "pill-skill",
                    name,
                    Some((None, "skill")),
                    |this, cx| {
                        this.skill = None;
                        cx.notify();
                    },
                    p,
                    cx,
                )
                .into_any_element(),
            );
        }

        let selection = store.read(cx).selection.clone();
        let scopable = !selection.picked.is_empty()
            || self.editor.read(cx).tokens().iter().any(|span| {
                let id = span.token().id();
                id.starts_with("asset:") || id.starts_with("shot:")
            });
        for key in selection.picked {
            let visual = visuals::visual(store.read(cx), &key);
            let image = visual.image.as_deref().and_then(|path| store.read(cx).image(path));
            pills.push(
                self.pill(
                    SharedString::from(format!("pill-{key}")),
                    visual.name,
                    Some((image, visual.icon)),
                    move |this, cx| {
                        this.store.update(cx, |store, cx| {
                            store.selection.remove(&key);
                            cx.notify();
                        });
                    },
                    p,
                    cx,
                )
                .into_any_element(),
            );
        }
        for file in self.attachments.clone() {
            let id = file.id;
            let fallback = if file.kind == FileKind::Audio {
                "music"
            } else if file.kind == FileKind::Video {
                "type-video"
            } else if file.kind == FileKind::Text {
                "terms"
            } else {
                "type-image"
            };

            pills.push(
                self.pill(
                    SharedString::from(format!("pill-file-{id}")),
                    file.name.clone(),
                    Some((file.image.clone(), fallback)),
                    move |this, cx| {
                        this.attachments.retain(|item| item.id != id);
                        cx.notify();
                    },
                    p,
                    cx,
                )
                .into_any_element(),
            );
        }

        let queue = {
            let state = self.store.read(cx);
            state.session.as_ref().and_then(|session| state.chat.queues.get(&session.key)).cloned().unwrap_or_default()
        };
        let session = self.store.read(cx).session.as_ref();
        let usage = session.map_or(0, |session| session.context);
        let session_key = session.map(|session| session.key.clone());
        let queueable = self.queueable && ready && self.results.is_none() && session_key.is_some();
        let stopping = !self.ready(cx) && self.stoppable && !self.reading();
        let paste_target = cx.entity().downgrade();
        let editor = Textarea::new(&self.editor)
            .appearance(false)
            .bordered(false)
            .small()
            .on_paste(move |item, _, cx| {
                let mut files: Vec<(String, Vec<u8>)> = Vec::new();

                for entry in item.entries() {
                    match entry {
                        ClipboardEntry::Image(image) => {
                            let extension = match image.format {
                                ImageFormat::Jpeg => "jpg",
                                ImageFormat::Webp => "webp",
                                _ => "png",
                            };
                            files.push((format!("image.{extension}"), image.bytes.clone()));
                        }
                        ClipboardEntry::ExternalPaths(paths) => {
                            for path in paths.paths() {
                                if let Ok(data) = std::fs::read(path) {
                                    files.push((path.file_name().map(|name| name.to_string_lossy().to_string()).unwrap_or_default(), data));
                                }
                            }
                        }
                        ClipboardEntry::String(_) => {}
                    }
                }

                if files.is_empty() {
                    return false;
                }

                let _ = paste_target.update(cx, |this, cx| this.add_files(files, cx));

                true
            })
            .token(move |context, _, cx| {
                let key = context.token().id().to_string();
                let p = cx.theme();
                let (visual, image) = {
                    let state = tokens_store.read(cx);
                    let visual = visuals::visual(state, &key);
                    let image = visual.image.as_deref().and_then(|path| state.image(path));

                    (visual, image)
                };

                div()
                    .h_flex()
                    .items_center()
                    .gap(px(2.))
                    .mx(px(2.))
                    .max_w(px(240.))
                    .child(match image {
                        Some(image) => {
                            img(ImageSource::Image(image)).size(px(16.)).rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element()
                        }
                        None => div()
                            .size(px(16.))
                            .flex_none()
                            .rounded(px(4.))
                            .bg(p.surface_hover)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(visual.icon, 12, p.secondary))
                            .into_any_element(),
                    })
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .rounded(px(4.))
                            .px(px(2.))
                            .bg(alpha(p.accent, 0.08))
                            .text_color(p.accent)
                            .child(context.token().label().to_string()),
                    )
            });

        div()
            .relative()
            .v_flex()
            .children(self.draft_notice(p, cx))
            .child(self.queue_tray(queue, session_key.clone(), p, cx))
            .child(
                div()
                    .id("composer")
                    .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                        let files = paths
                            .paths()
                            .iter()
                            .filter_map(|path| Some((path.file_name()?.to_string_lossy().to_string(), std::fs::read(path).ok()?)))
                            .collect();

                        this.add_files(files, cx);
                    }))
                    .v_flex()
                    .rounded(px(24.))
                    .bg(p.surface)
                    .shadow(p.popover())
                    .pt(px(16.))
                    .pr(px(8.))
                    .pb(px(8.))
                    .pl(px(16.))
                    .when(!pills.is_empty(), |s| {
                        s.child(
                            div()
                                .id("composer-references")
                                .max_h(px(108.))
                                .overflow_y_scroll()
                                .mb(px(8.))
                                .pr(px(8.))
                                .child(div().h_flex().flex_wrap().gap(px(4.)).children(pills)),
                        )
                    })
                    .when(selection.changed, |s| {
                        s.child(
                            div()
                                .h_flex()
                                .items_center()
                                .mb(px(8.))
                                .pr(px(8.))
                                .gap(px(8.))
                                .t_caption()
                                .text_color(p.secondary)
                                .child(div().flex_1().min_w_0().child(t("agentSelection.removed")))
                                .child(
                                    div()
                                        .id("confirm-references")
                                        .flex_none()
                                        .text_color(p.accent)
                                        .cursor_pointer()
                                        .child(t("agentSelection.confirm"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.store.update(cx, |store, cx| {
                                                store.selection.changed = false;
                                                cx.notify();
                                            })
                                        })),
                                ),
                        )
                    })
                    .when(scopable || selection.scoped, |s| {
                        let store = store.clone();
                        s.child(
                            div()
                                .h_flex()
                                .items_center()
                                .gap(px(8.))
                                .mb(px(8.))
                                .pr(px(8.))
                                .t_caption()
                                .text_color(p.secondary)
                                .child(switch::switch("limit-agent-scope", selection.scoped, window, cx, move |checked, _, cx| {
                                    store.update(cx, |store, cx| {
                                        store.selection.scoped = checked;
                                        cx.notify();
                                    });
                                }))
                                .child(div().min_w_0().child(t(if scopable { "agentSelection.scope" } else { "agentSelection.required" }))),
                        )
                    })
                    .child(
                        div()
                            .relative()
                            .pr(px(8.))
                            .mx(px(-8.))
                            .my(px(-2.))
                            .min_h(px(40.))
                            .t_body()
                            .text_color(p.primary)
                            .child(editor)
                            .when(self.editor.read(cx).value().is_empty(), |s| {
                                s.child(
                                    div()
                                        .absolute()
                                        .top(px(2.))
                                        .left(px(8.))
                                        .right(px(16.))
                                        .text_color(p.disabled)
                                        .child(self.placeholder.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .h_flex()
                            .items_center()
                            .gap(px(4.))
                            .mt(px(24.))
                            .ml(px(-8.))
                            .child(
                                div()
                                    .id("attach")
                                    .size(px(36.))
                                    .flex_none()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded_full()
                                    .cursor_pointer()
                                    .hover(|s| s.bg(p.surface_hover))
                                    .child(icon("plus", 20, p.primary))
                                    .tip(t("agent.composer.attach"))
                                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx))),
                            )
                            .child(self.model_button(p, cx))
                            .child(div().flex_1())
                            .when(queueable, |row| {
                                row.child(
                                    div()
                                        .id("queue")
                                        .size(px(36.))
                                        .flex_none()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded_full()
                                        .cursor_pointer()
                                        .hover(|s| s.bg(p.surface_hover))
                                        .child(icon("time", 20, p.primary))
                                        .tip(format!("{}  ⌥↩", t("agent.composer.queue")))
                                        .on_click(cx.listener(|this, _, window, cx| this.enqueue(window, cx))),
                                )
                            })
                            .children(super::context_usage(usage, p))
                            .child(self.send_button(ready, stopping, p, cx)),
                    ),
            )
            .when(self.skills_open, |root| {
                root.child(backdrop("skills-backdrop", {
                    let this = cx.entity();
                    move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.skills_open = false;
                            cx.notify();
                        })
                    }
                }))
                .child(deferred(div().absolute().bottom_full().left_0().mb(px(8.)).child(self.skills_popup(p, cx))).with_priority(2))
            })
            .when(self.model_open, |root| {
                root.child(backdrop("model-backdrop", {
                    let this = cx.entity();
                    move |_, cx| {
                        this.update(cx, |this, cx| {
                            this.model_open = false;
                            cx.notify();
                        })
                    }
                }))
                .child(deferred(div().absolute().bottom_full().left_0().mb(px(8.)).child(self.model_popup(p, cx))).with_priority(2))
            })
            .when(self.picker.is_some(), |root| {
                root.child(deferred(div().absolute().bottom_full().left_0().mb(px(8.)).child(self.picker_popup(p, cx))).with_priority(2))
            })
            .into_any_element()
    }
}

impl Composer {
    fn send_button(&self, ready: bool, stopping: bool, p: Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let steer = self.stoppable;
        let tip = if stopping {
            format!("{}  Esc", t("agent.chat.stop"))
        } else {
            format!("{}  ⌘↩", t(if steer { "agent.composer.steer" } else { "agent.composer.send" }))
        };
        let active = ready || stopping;
        let button = div().id("send").size(px(36.)).flex_none().flex().items_center().justify_center().rounded_full().bg(if active {
            p.primary
        } else {
            p.disabled
        });

        if active {
            button
                .cursor_pointer()
                .when(stopping, |s| s.child(div().size(px(12.)).rounded(px(3.)).bg(p.inverse)))
                .when(!stopping, |s| s.child(icon("arrow-up", 20, p.inverse)))
                .tip(tip)
                .on_click(cx.listener(
                    move |this, _, window, cx| {
                        if stopping { this.store.update(cx, |store, cx| store.stop(cx)) } else { this.send(window, cx) }
                    },
                ))
        } else {
            button.child(icon("arrow-up", 20, p.on_image)).tip(tip)
        }
    }

    /// 排队的消息：输入框上方 8 的列表，顶部为说明，各行悬停时右侧出现立即发送、编辑与移除
    fn queue_tray(
        &self,
        queue: Vec<crate::store::chat::Queued>,
        session: Option<String>,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let Some(session) = session.filter(|_| !queue.is_empty()) else { return div().into_any_element() };
        let action = |id: String, name: &'static str, tip: String| {
            div()
                .id(SharedString::from(id))
                .size(px(28.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(p.surface_hover))
                .child(icon(name, 16, p.tertiary))
                .tip(tip)
        };

        div()
            .v_flex()
            .mb(px(8.))
            .rounded(px(20.))
            .bg(p.surface)
            .shadow(p.popover())
            .p(px(4.))
            .child(div().px(px(12.)).pt(px(6.)).pb(px(4.)).t_caption().text_color(p.tertiary).child(t("agent.composer.queued")))
            .children(queue.into_iter().map(|item| {
                let label = if !item.input.text.is_empty() {
                    item.input.text.clone()
                } else if !item.draft.files.is_empty() {
                    item.draft.files.iter().map(|file| file.name.clone()).collect::<Vec<_>>().join(", ")
                } else {
                    item.draft.skill.clone().unwrap_or_default()
                };
                let id = item.id;
                let (send_session, edit_session, remove_session) = (session.clone(), session.clone(), session.clone());

                div()
                    .id(SharedString::from(format!("queued-{id}")))
                    .group("queued")
                    .h(px(36.))
                    .h_flex()
                    .items_center()
                    .gap(px(8.))
                    .rounded(px(12.))
                    .pr(px(4.))
                    .pl(px(12.))
                    .hover(|s| s.bg(p.alpha1))
                    .child(icon("time", 16, p.tertiary))
                    .child(div().flex_1().min_w_0().truncate().t_body().text_color(p.secondary).child(label))
                    .child(
                        div()
                            .h_flex()
                            .invisible()
                            .group_hover("queued", |s| s.visible())
                            .child(action(format!("queued-send-{id}"), "arrow-up", t("agent.composer.sendNow")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let session = send_session.clone();
                                    this.store.update(cx, |store, cx| store.send_queued_now(&session, id, cx));
                                },
                            )))
                            .child(action(format!("queued-edit-{id}"), "edit", t("agent.composer.edit")).on_click(cx.listener(
                                move |this, _, window, cx| {
                                    let session = edit_session.clone();
                                    let Some(item) = this.store.update(cx, |store, cx| store.dequeue(&session, id, cx)) else { return };
                                    let current = this.snapshot(cx);
                                    let mut draft = item.draft;

                                    // 内容接在输入框现有内容之后，技能沿用输入框里已选的
                                    if !current.text.is_empty() {
                                        let offset = current.text.len() + 1;
                                        draft.tokens = current
                                            .tokens
                                            .iter()
                                            .cloned()
                                            .chain(draft.tokens.iter().map(|(range, id, label)| {
                                                (range.start + offset..range.end + offset, id.clone(), label.clone())
                                            }))
                                            .collect();
                                        draft.text = format!("{}\n{}", current.text, draft.text);
                                    }
                                    draft.files = current.files.into_iter().chain(draft.files).collect();
                                    draft.skill = current.skill.or(draft.skill);
                                    draft.selection.merge(current.selection);
                                    this.apply(draft, window, cx);
                                    this.focus(window, cx);
                                },
                            )))
                            .child(action(format!("queued-remove-{id}"), "close", t("agent.composer.unqueue")).on_click(cx.listener(
                                move |this, _, _, cx| {
                                    let session = remove_session.clone();
                                    this.store.update(cx, |store, cx| store.dequeue(&session, id, cx));
                                },
                            ))),
                    )
            }))
            .into_any_element()
    }
}
