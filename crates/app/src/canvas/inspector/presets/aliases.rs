//! 展开预设时复用画布节点名称，方括号内的占位与已有的素材引用保持原样

use super::*;
use regex::Regex;
use std::sync::LazyLock;

#[derive(Default)]
struct Insert {
    text: String,
    tokens: Vec<(Range<usize>, InlineToken)>,
    value: Option<Value>,
}

impl Canvas {
    fn preset_insert(&self, text: &str, cx: &App) -> Option<Insert> {
        let session = self.inspector.presets.session.as_ref()?;
        if text.is_empty() || session.aliases.is_empty() || self.studio.active() {
            return None;
        }
        let mut names: Vec<_> = session.aliases.keys().filter(|name| text.contains(name.as_str())).collect();
        if names.is_empty() {
            return None;
        }
        names.sort_by_key(|name| std::cmp::Reverse(name.len()));
        let pattern = names.into_iter().map(|name| regex::escape(name)).collect::<Vec<_>>().join("|");
        let aliases = Regex::new(&format!("[@＠]?({pattern})")).ok()?;
        static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\p{Latin}\p{N}_]").unwrap());
        let word = |c: Option<char>| c.is_some_and(|c| WORD.is_match(c.encode_utf8(&mut [0; 4])));
        let current = self.preset_sources();
        let mut value = self.inspector.active.as_ref()?.value.clone();
        let mut insert = Insert::default();
        let mut offset = 0;
        let mut references = HashMap::new();
        for capture in aliases.captures_iter(text) {
            let hit = capture.get(0)?;
            let name = &capture[1];
            let before = &text[..hit.start()];
            if before.rfind('[') > before.rfind(']')
                || (word(before.chars().next_back()) && (word(name.chars().next()) || hit.len() != name.len()))
                || (word(name.chars().next_back()) && word(text[hit.end()..].chars().next()))
                || current.get(name) != session.aliases.get(name)
            {
                continue;
            }
            let part = if let Some(previous) = references.get(name) {
                previous
            } else {
                let (_, link) = current.get(name)?;
                let mut trial = value.clone();
                let Ok(part) = self.prompt_reference(&mut trial, link, link, name, cx) else { continue };
                value = trial;
                references.entry(name.to_owned()).or_insert(part)
            };
            let token = prompt::as_token(part);
            insert.text.push_str(&text[offset..hit.start()]);
            let start = insert.text.len();
            insert.text.push_str(token.text());
            insert.tokens.push((start..insert.text.len(), token));
            offset = hit.end();
        }
        if insert.tokens.is_empty() {
            return None;
        }
        insert.text.push_str(&text[offset..]);
        insert.value = Some(value);
        Some(insert)
    }

    pub(super) fn insert_preset_text(
        &mut self,
        range: Range<usize>,
        text: &str,
        editor: &Entity<TextareaState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> usize {
        let insert = self.preset_insert(text, cx).unwrap_or_else(|| Insert { text: text.to_owned(), ..Default::default() });
        let start = range.start;
        let end = start + insert.text.len();
        let linked = editor.update(cx, |input, cx| {
            input.set_selections(vec![(range, false)], cx);
            input.replace(insert.text, window, cx);
            cx.emit(InputEvent::Change);
            if insert.tokens.is_empty() {
                return None;
            }
            let mut content = input.content();
            for (r, token) in insert.tokens {
                content = content.with_token(start + r.start..start + r.end, token).ok()?;
            }
            input.set_tokens(content, cx).ok()?;
            insert.value
        });
        if let Some(mut value) = linked {
            value["draft"]["prompt"] = prompt::parts(&editor.read(cx).content());
            self.set_parameters(value, false, false, window, cx);
        }
        end
    }
}
