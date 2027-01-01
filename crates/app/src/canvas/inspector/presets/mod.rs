//! 画布草稿和标注编辑器共用预设。预设按工作区读取，填空只保留在本地输入框

use super::*;
use crate::canvas::media::Scope;
use gpui_kit::component::input::{InlineToken, InlineTokenClickEvent};
use std::ops::Range;
use std::sync::Arc;

mod aliases;
mod catalog;
mod fill;
mod view;

pub(super) use fill::{is_slot, same_content, slots};

#[derive(Default)]
pub(super) struct State {
    session: Option<Session>,
    dismissed: Option<(EntityId, usize)>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize)]
struct Preset {
    key: String,
    name: String,
    text: String,
}

#[derive(Clone, PartialEq)]
enum Choice {
    Saved(Arc<Preset>),
    Builtin(Preset),
    Save,
    Manage,
}

struct Session {
    editor: Entity<TextareaState>,
    focus: FocusHandle,
    video: bool,
    scope: Option<Scope>,
    aliases: HashMap<String, (String, Value)>,
    stage: Stage,
    request: Option<Arc<()>>,
    saved: Vec<Arc<Preset>>,
    error: Option<String>,
    writing: bool,
    scroll: ScrollHandle,
}

enum Stage {
    Pick { start: usize, query: String, active: usize, choices: Vec<Choice> },
    Fill(fill::Slot),
    List,
    Form(Form),
    Delete(Arc<Preset>),
}

struct Form {
    original: Option<Arc<Preset>>,
    name: Entity<InputState>,
    text: Entity<TextareaState>,
    initial: (SharedString, SharedString),
    back: bool,
    conflict: bool,
}

impl Form {
    fn dirty(&self, cx: &App) -> bool {
        let name = self.name.read(cx);
        let text = self.text.read(cx);
        name.is_composing() || text.is_composing() || name.value() != self.initial.0 || text.value() != self.initial.1
    }

    fn ready(&self, cx: &App) -> bool {
        let name = self.name.read(cx);
        let text = self.text.read(cx);
        !name.is_composing()
            && !text.is_composing()
            && !name.value().trim().is_empty()
            && !text.value().trim().is_empty()
            && text.value().encode_utf16().count() <= 8000
    }
}

pub(super) fn available(draft: &Value) -> bool {
    matches!(draft["kind"].as_str(), Some("image" | "video")) && !draft["audio"].is_object() && !draft["videoEdit"].is_object()
}

// 只识别行首、空白或中文标点之后的斜杠。引用与输入法组字各自处理自己的按键
fn trigger(input: &TextareaState) -> Option<(Range<usize>, String)> {
    if input.is_composing() || !input.selected_range().is_empty() || input.selections().len() != 1 {
        return None;
    }
    let value = input.value();
    let before = value.get(..input.cursor())?;
    let (start, slash) = before.rmatch_indices(['/', '／']).next()?;
    if let Some((at, symbol)) = before.rmatch_indices(['@', '＠']).next() {
        let after = &before[at + symbol.len()..];
        if !after.contains(char::is_whitespace)
            && after.encode_utf16().count() <= 40
            && !input.tokens().iter().any(|span| span.range().contains(&at))
        {
            return None;
        }
    }
    let query = &before[start + slash.len()..];
    if before[..start].chars().next_back().is_some_and(|c| !c.is_whitespace() && !"，。、；：！？」』）".contains(c))
        || query.encode_utf16().count() > 40
        || query.contains(char::is_whitespace)
        || input.tokens().iter().any(|span| span.range().end > start && span.range().start < before.len())
    {
        return None;
    }
    Some((start..before.len(), query.to_lowercase()))
}

impl Session {
    fn new(canvas: &Canvas, editor: Entity<TextareaState>, video: bool, stage: Stage, cx: &App) -> Self {
        Self {
            editor,
            focus: cx.focus_handle(),
            video,
            scope: canvas.can_import(cx).then(|| Scope::new(canvas, cx)),
            aliases: if matches!(stage, Stage::List) { canvas.preset_sources() } else { HashMap::new() },
            stage,
            request: None,
            saved: Vec::new(),
            error: None,
            writing: false,
            scroll: ScrollHandle::new(),
        }
    }

    fn valid(&self, canvas: &Canvas, cx: &App) -> bool {
        if !self.scope.as_ref().map_or(canvas.guest, |scope| scope.current(canvas, cx)) {
            return false;
        }
        // 画布等待其他写入结束时，保留预设表单供离开确认和取消后继续编辑
        if canvas.closing && !matches!(self.stage, Stage::Form(_)) {
            return false;
        }
        match self.stage {
            Stage::Pick { .. } | Stage::Fill(_) => {
                canvas.preset_input(cx).is_some_and(|(editor, video)| editor == self.editor && video == self.video)
            }
            Stage::Form(_) | Stage::List | Stage::Delete(_) => self.scope.is_some(),
        }
    }

    fn pick(&mut self, start: usize, query: String, cx: &App) {
        let matches = |preset: &Preset| {
            query.is_empty() || preset.name.to_lowercase().contains(&query) || preset.text.to_lowercase().contains(&query)
        };
        let mut choices: Vec<_> = self.saved.iter().filter(|p| matches(p)).cloned().map(Choice::Saved).collect();
        let builtins: &[&str] =
            if self.video { &["pushIn", "pullBack", "orbit", "tracking", "crane", "pan"] } else { &["angles", "turnaround"] };
        for key in builtins {
            let preset = Preset {
                key: key.to_string(),
                name: t(&format!("composer.presets.items.{key}.name")),
                text: t(&format!("composer.presets.items.{key}.text")),
            };
            if matches(&preset) {
                choices.push(Choice::Builtin(preset));
            }
        }
        if query.is_empty() && self.scope.is_some() {
            if array(&prompt::parts(&self.editor.read(cx).content()))
                .iter()
                .filter_map(Value::as_str)
                .collect::<String>()
                .trim()
                .chars()
                .count()
                > 1
            {
                choices.push(Choice::Save);
            }
            choices.push(Choice::Manage);
        }
        self.scroll.scroll_to_item(0);
        self.stage = Stage::Pick { start, query, active: 0, choices };
    }
}

impl Canvas {
    /// 把选中文本节点的正文存为预设提示词
    pub(in crate::canvas) fn save_text_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let session = Session::new(self, edit.editor.clone(), false, Stage::List, cx);
        if session.scope.is_none() {
            return;
        }
        self.inspector.presets.session = Some(session);
        self.preset_form(None, false, window, cx);
    }

    fn preset_input(&self, cx: &App) -> Option<(Entity<TextareaState>, bool)> {
        if self.closing || self.denied || self.read_only || self.client(cx).workspace_gone() || self.cut.full() {
            return None;
        }
        if self.studio.active() {
            return self.marked_preset_input(cx);
        }
        let edit = self.inspector.active.as_ref()?;
        let node = self.node(&edit.key)?;
        let draft = &edit.value["draft"];
        (self.panel.is_none()
            && self.inspector.menu.is_none()
            && self.selected == [edit.key.as_str()]
            && edit.matches(node)
            && self.accepts_inputs(node)
            && edit.save_error.is_none()
            && edit.rename.is_none()
            && !self.enhancing(edit.editor.entity_id())
            && available(draft))
        .then(|| (edit.editor.clone(), draft["kind"] == "video"))
    }

    pub(in crate::canvas) fn watch_presets(&mut self, input: &Entity<TextareaState>, window: &mut Window, cx: &mut Context<Self>) {
        cx.subscribe_in(input, window, |this, input, event: &InputEvent, window, cx| {
            let focused = input.read(cx).focus_handle(cx).is_focused(window);
            let state = &mut this.inspector.presets;
            if matches!(event, InputEvent::Blur) && !focused {
                if state.session.as_ref().is_some_and(|s| s.editor == *input && matches!(s.stage, Stage::Pick { .. })) {
                    state.session = None;
                    cx.notify();
                }
                state.dismissed = None;
            } else if matches!(event, InputEvent::Change)
                && !input.read(cx).is_composing()
                && let Some((editor, video)) = this.preset_input(cx).filter(|(editor, _)| editor == input)
            {
                fill::sync(&editor, cx);
                if focused && !this.preset_dialog_open() {
                    this.update_presets(editor, video, cx);
                }
            }
        })
        .detach();
    }

    fn update_presets(&mut self, editor: Entity<TextareaState>, video: bool, cx: &mut Context<Self>) {
        let Some((range, query)) = trigger(editor.read(cx)) else {
            self.inspector.presets.session = None;
            self.inspector.presets.dismissed = None;
            cx.notify();
            return;
        };
        let mut session = self.inspector.presets.session.take();
        if self.inspector.presets.dismissed == Some((editor.entity_id(), range.start)) {
            return;
        }
        self.inspector.presets.dismissed = None;
        let start = range.start;
        let refresh =
            session.as_ref().is_none_or(|s| !s.valid(self, cx) || !matches!(s.stage, Stage::Pick { start: at, .. } if start == at));
        if refresh {
            session = Some(Session::new(self, editor, video, Stage::List, cx));
        }
        if let Some(s) = &mut session {
            s.pick(start, query, cx);
        }
        self.inspector.presets.session = session;
        if refresh {
            self.load_presets(cx);
        }
        cx.notify();
    }

    pub(super) fn preset_picker_active(&self, cx: &App) -> bool {
        self.inspector
            .presets
            .session
            .as_ref()
            .is_some_and(|s| matches!(&s.stage, Stage::Pick { choices, .. } if !choices.is_empty()) && trigger(s.editor.read(cx)).is_some())
    }

    pub(in crate::canvas) fn preset_dialog_open(&self) -> bool {
        self.inspector.presets.session.as_ref().is_some_and(|s| !matches!(s.stage, Stage::Pick { .. }))
    }

    pub(in crate::canvas) fn preset_writing(&self) -> bool {
        self.inspector.presets.session.as_ref().is_some_and(|s| s.writing)
    }

    pub(in crate::canvas) fn block_preset_exit(&self, cx: &mut App) -> bool {
        if self.preset_writing() {
            toast::show(cx, t("canvasGeneration.saving"), false);
            return true;
        }
        false
    }

    pub(in crate::canvas) fn preset_warning(&self, cx: &App) -> Option<String> {
        let Stage::Form(form) = &self.inspector.presets.session.as_ref()?.stage else { return None };
        form.dirty(cx).then(|| t_with("canvasCuts.other", &[("name", t("composer.presets.title"))]))
    }

    pub(in crate::canvas) fn collect_preset_text(&self, notes: &mut crate::canvas::guest::Notes, cx: &App) {
        if let Some(Session { stage: Stage::Form(form), .. }) = &self.inspector.presets.session
            && form.dirty(cx)
        {
            notes.add("composer.presets.name", &form.name.read(cx).value());
            notes.add("composer.presets.text", &form.text.read(cx).value());
        }
    }

    pub(in crate::canvas) fn confirm_preset_discard(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(warning) = self.preset_warning(cx) else { return false };
        let Some(Session { stage: Stage::Form(form), .. }) = &self.inspector.presets.session else { return false };
        let id = form.name.entity_id();
        let canvas = cx.weak_entity();
        let discard = t("canvas.composer.discard");
        let on_ok: crate::ui::WindowCallback = std::rc::Rc::new(move |window, cx| {
            let _ = canvas.update(cx, |this, cx| {
                if let Some(Session { stage: Stage::Form(form), writing: false, .. }) = &this.inspector.presets.session
                    && form.name.entity_id() == id
                {
                    this.cancel_close();
                    this.finish_dismiss_preset(window, cx);
                }
            });
        });
        self.show_close_prompt(discard.clone(), warning, discard, on_ok, cx);
        true
    }

    fn dismiss_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing || self.close_guard.confirming(cx) || self.block_preset_exit(cx) || self.confirm_preset_discard(cx) {
            return;
        }
        // 返回列表时弹窗保持打开
        let back = self
            .inspector
            .presets
            .session
            .as_ref()
            .is_some_and(|session| matches!(&session.stage, Stage::Form(Form { back: true, .. }) | Stage::Delete(_)));
        if back { self.finish_dismiss_preset(window, cx) } else { crate::ui::dialog::leave_in(window, cx, Self::finish_dismiss_preset) }
    }

    fn finish_dismiss_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.preset_input(cx).map(|(editor, _)| editor);
        let Some(session) = self.inspector.presets.session.as_mut() else { return };
        if let Stage::Pick { start, .. } = &session.stage {
            self.inspector.presets.dismissed = Some((session.editor.entity_id(), *start));
        } else if matches!(&session.stage, Stage::Form(Form { back: true, .. }) | Stage::Delete(_)) {
            session.stage = Stage::List;
            session.error = None;
            session.focus.focus(window, cx);
            self.load_presets(cx);
            cx.notify();
            return;
        } else if target.as_ref() == Some(&session.editor) {
            session.editor.update(cx, |state, cx| state.focus(window, cx));
        } else {
            self.focus.focus(window, cx);
        }
        self.inspector.presets.session = None;
        cx.notify();
    }

    pub(in crate::canvas) fn preset_key(&mut self, key: &str, shift: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.inspector.presets.session.is_none() && (key != "tab" || shift || self.prompt_picker_active(cx)) {
            return false;
        }
        let Some(session) = &self.inspector.presets.session else {
            let Some((editor, _)) = self.preset_input(cx) else { return false };
            let input = editor.read(cx);
            return !input.is_composing() && input.focus_handle(cx).is_focused(window) && self.tab_slot(window, cx);
        };
        if !session.valid(self, cx) {
            return false;
        }
        match &session.stage {
            Stage::Fill(slot) => {
                if slot.field.read(cx).is_composing() {
                    return false;
                }
                match key {
                    "escape" => self.dismiss_preset(window, cx),
                    "enter" => self.fill_slot(None, false, true, window, cx),
                    "tab" => self.fill_slot(Some(shift), false, true, window, cx),
                    _ => return false,
                }
            }
            Stage::Pick { active, choices, start, query } => {
                let input = session.editor.read(cx);
                if !input.focus_handle(cx).is_focused(window) || trigger(input).is_none_or(|(r, q)| r.start != *start || q != *query) {
                    return false;
                }
                let count = choices.len();
                match key {
                    "escape" => self.dismiss_preset(window, cx),
                    "up" | "down" if count > 0 => {
                        let next = (*active + if key == "up" { count - 1 } else { 1 }) % count;
                        if let Some(session) = &mut self.inspector.presets.session
                            && let Stage::Pick { active, .. } = &mut session.stage
                        {
                            *active = next;
                            session.scroll.scroll_to_item(next);
                        }
                        cx.notify();
                    }
                    "enter" | "tab" if count > 0 => self.choose_preset(choices[*active].clone(), window, cx),
                    _ => return false,
                }
            }
            stage => {
                if let Stage::Form(form) = stage {
                    if form.name.read(cx).is_composing() || form.text.read(cx).is_composing() {
                        return false;
                    }
                    if key == "enter" && form.name.read(cx).focus_handle(cx).is_focused(window) {
                        self.write_preset(window, cx);
                        return true;
                    }
                }
                if key != "escape" {
                    return false;
                }
                self.dismiss_preset(window, cx);
            }
        }
        true
    }

    fn choose_preset(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.inspector.presets.session.as_ref().filter(|s| s.valid(self, cx)) else { return };
        let Stage::Pick { start, query, choices, .. } = &session.stage else { return };
        if !choices.contains(&choice) {
            return;
        }
        let editor = session.editor.clone();
        let Some((range, _)) = trigger(editor.read(cx)).filter(|(range, q)| range.start == *start && *q == *query) else { return };
        let text = match &choice {
            Choice::Saved(item) => item.text.as_str(),
            Choice::Builtin(item) => item.text.as_str(),
            Choice::Manage | Choice::Save if session.scope.is_some() => "",
            _ => return,
        };
        let start = range.start;
        let end = self.insert_preset_text(range, text, &editor, window, cx);
        fill::sync(&editor, cx);
        if text.is_empty() {
            if let Some(session) = &mut self.inspector.presets.session {
                session.stage = Stage::List;
                session.scroll = ScrollHandle::new();
            }
            if matches!(choice, Choice::Save) {
                self.preset_form(None, false, window, cx);
            } else if let Some(session) = &self.inspector.presets.session {
                session.focus.focus(window, cx);
            }
        } else {
            self.inspector.presets.session = None;
            if let Some(slot) =
                fill::items(&editor.read(cx).content()).into_iter().find(|item| item.range.start >= start && item.range.end <= end)
            {
                self.open_slot(slot, window, cx);
            }
        }
        cx.notify();
    }
}
