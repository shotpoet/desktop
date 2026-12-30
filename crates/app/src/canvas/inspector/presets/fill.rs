//! 方括号占位与填写结果都是本地行内标签，保存、生成时只发送对应文字

use super::*;
use regex::Regex;
use std::sync::LazyLock;

const PREFIX: &str = "preset-slot:";

pub(super) struct Slot {
    pub(super) field: Entity<InputState>,
    pub(super) item: Item,
    pub(super) anchor: Bounds<Pixels>,
    pub(super) content: InputContent,
}

pub(super) struct Item {
    pub(super) range: Range<usize>,
    pub(super) name: String,
    pub(super) value: String,
}

pub(in crate::canvas::inspector) fn is_slot(token: &InlineToken) -> bool {
    token.id().starts_with(PREFIX)
}

pub(in crate::canvas::inspector) fn same_content(a: &InputContent, b: &InputContent) -> bool {
    a.text() == b.text() && a.tokens().iter().filter(|s| !is_slot(s.token())).eq(b.tokens().iter().filter(|s| !is_slot(s.token())))
}

fn token(name: &str, text: &str) -> InlineToken {
    let mut label = text.chars().take(36).collect::<String>();
    if label.len() < text.len() {
        label.push('…');
    }
    InlineToken::new(format!("{PREFIX}{name}"), text.to_owned()).with_label(label)
}

pub(in crate::canvas::inspector) fn slots(mut content: InputContent) -> InputContent {
    static SLOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\[\]\n\r]{1,60})\]").unwrap());
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)^(?:(?:image|video|audio) )?[0-9]+$").unwrap());
    let text = content.text().clone();
    if !text.contains('[') {
        return content;
    }
    let original = content.clone();
    for capture in SLOT.captures_iter(&text) {
        let raw = capture.get(0).unwrap();
        let name = capture[1].trim();
        if name.is_empty()
            || capture[1].encode_utf16().count() > 60
            || REFERENCE.is_match(name)
            || raw.as_str().contains(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
            || content.tokens().iter().any(|span| span.range().start < raw.end() && span.range().end > raw.start())
        {
            continue;
        }
        let Ok(next) = content.with_token(raw.range(), token(name, raw.as_str())) else { return original };
        content = next;
    }
    content
}

pub(super) fn sync(editor: &Entity<TextareaState>, cx: &mut Context<Canvas>) {
    let input = editor.read(cx);
    if !input.value().contains('[') || input.is_composing() {
        return;
    }
    let next = slots(input.content());
    if next.tokens() != input.tokens() {
        editor.update(cx, |s, cx| {
            let _ = s.set_tokens(next, cx);
        });
    }
}

pub(super) fn items(content: &InputContent) -> Vec<Item> {
    content
        .tokens()
        .iter()
        .filter_map(|span| {
            let name = span.token().id().strip_prefix(PREFIX)?;
            let text = span.token().text();
            let blank = text.strip_prefix('[').and_then(|text| text.strip_suffix(']')).is_some_and(|s| s.trim() == name);
            Some(Item { range: span.range(), name: name.to_owned(), value: if blank { String::new() } else { text.to_string() } })
        })
        .collect()
}

impl Canvas {
    pub(in crate::canvas) fn click_preset_slot(&mut self, event: &InlineTokenClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !is_slot(event.token()) {
            return;
        }
        let Some((editor, _)) = self.preset_input(cx) else { return };
        if let Some(item) = items(&editor.read(cx).content()).into_iter().find(|item| item.range == event.range()) {
            self.open_slot(item, window, cx);
            if let Some(Session { stage: Stage::Fill(slot), .. }) = &mut self.inspector.presets.session {
                slot.anchor = event.bounds();
            }
        }
    }

    pub(super) fn tab_slot(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((editor, _)) = self.preset_input(cx) else { return false };
        let input = editor.read(cx);
        let next = items(&input.content())
            .into_iter()
            .filter(|item| item.value.is_empty())
            .min_by_key(|item| (item.range.start < input.cursor(), item.range.start));
        if let Some(item) = next {
            self.open_slot(item, window, cx);
            return true;
        }
        false
    }

    pub(super) fn open_slot(&mut self, item: Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some((editor, video)) = self.preset_input(cx) else { return };
        let input = editor.read(cx);
        if input.is_composing() {
            return;
        }
        let anchor = input.cursor_layout().map(|(rect, _)| rect).unwrap_or_default();
        let content = input.content();
        let field = cx.new(|cx| InputState::new(window, cx).validate(|text, _| text.encode_utf16().count() <= 200));
        field.update(cx, |state, cx| {
            state.set_value(item.value.clone(), window, cx);
            state.focus(window, cx);
            state.select_all(window, cx);
        });
        let end = item.range.end;
        editor.update(cx, |s, cx| s.set_selections(vec![(end..end, false)], cx));
        self.inspector.presets.session = Some(Session::new(self, editor, video, Stage::Fill(Slot { field, item, anchor, content }), cx));
        cx.notify();
    }

    pub(super) fn fill_slot(&mut self, step: Option<bool>, reset: bool, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(session) = self.inspector.presets.session.as_ref().filter(|s| s.valid(self, cx)) else { return };
        let Stage::Fill(slot) = &session.stage else { return };
        let editor = session.editor.clone();
        if slot.field.read(cx).is_composing() || editor.read(cx).content() != slot.content {
            return;
        }
        let value = slot.field.read(cx).value();
        let next = if reset { "" } else { value.trim() };
        let item = &slot.item;
        let start = item.range.start;
        if item.value != next {
            let original = format!("[{}]", item.name);
            let token = token(&item.name, if next.is_empty() { &original } else { next });
            let ok = editor.update(cx, |s, cx| s.replace_range_with_token(item.range.clone(), token, window, cx).is_ok());
            if !ok {
                return;
            }
        }
        self.inspector.presets.session = None;
        if let Some(back) = step {
            let mut all = items(&editor.read(cx).content()).into_iter();
            let next = if back {
                all.rfind(|item| item.range.start < start)
            } else {
                all.filter(|item| item.range.start != start && item.value.is_empty())
                    .min_by_key(|item| (item.range.start < start, item.range.start))
            };
            if let Some(item) = next {
                self.open_slot(item, window, cx);
                return;
            }
        }
        if focus {
            editor.update(cx, |s, cx| s.focus(window, cx));
        }
        cx.notify();
    }
}
