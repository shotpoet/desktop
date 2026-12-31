//! 多语言：语言包取自旧客户端的 `ui/src/locales/<语言>/<分区>.json`，文件名即键的第一段，
//! 如 `desktop.json` 中的 `login.title` 为 `desktop.login.title`；文案里的 `{name}` 由参数替换，
//! 值为 `{ "one": …, "other": … }` 等复数形式时按参数 `count` 选用；缺少的键用英文补齐，英文也没有时返回键本身

use std::{
    collections::HashMap,
    sync::{LazyLock, RwLock},
};

use chrono::{DateTime, Datelike, Local};
use serde_json::Value;

#[derive(rust_embed::RustEmbed)]
#[folder = "assets/locales"]
struct Locales;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Language {
    En,
    Es,
    ZhCn,
    ZhTw,
    Ja,
}

impl Language {
    pub const ALL: [Language; 5] = [Language::En, Language::Es, Language::ZhCn, Language::ZhTw, Language::Ja];

    pub fn code(self) -> &'static str {
        match self {
            Language::En => "en",
            Language::Es => "es",
            Language::ZhCn => "zh-CN",
            Language::ZhTw => "zh-TW",
            Language::Ja => "ja",
        }
    }

    /// 语言名称，以各自语言显示
    pub fn label(self) -> &'static str {
        match self {
            Language::En => "English",
            Language::Es => "Español",
            Language::ZhCn => "简体中文",
            Language::ZhTw => "繁體中文",
            Language::Ja => "日本語",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|language| language.code() == code)
    }

    /// 按系统的语言偏好选用，都不支持时为英文
    fn detect() -> Self {
        let Some(tag) = sys_locale::get_locales().next().or_else(sys_locale::get_locale) else { return Language::En };
        let tag = tag.to_lowercase().replace('_', "-");
        let mut parts = tag.split('-');
        let primary = parts.next().unwrap_or_default();
        let rest: Vec<&str> = parts.collect();

        match primary {
            "zh" if rest.iter().any(|part| ["tw", "hk", "mo", "hant"].contains(part)) => Language::ZhTw,
            "zh" => Language::ZhCn,
            "ja" => Language::Ja,
            "es" => Language::Es,
            _ => Language::En,
        }
    }
}

#[derive(Clone, Debug)]
enum Entry {
    Text(String),
    Plural(HashMap<String, String>),
}

struct State {
    language: Language,
    messages: HashMap<Language, HashMap<String, Entry>>,
}

static STATE: LazyLock<RwLock<State>> = LazyLock::new(|| {
    let language = saved().unwrap_or_else(Language::detect);
    let mut messages = HashMap::new();
    messages.insert(Language::En, load(Language::En));

    if language != Language::En {
        messages.insert(language, load(language));
    }

    RwLock::new(State { language, messages })
});

fn preference_file() -> Option<std::path::PathBuf> {
    Some(shotpoet_core::paths::data_dir().join("language"))
}

fn saved() -> Option<Language> {
    #[cfg(debug_assertions)]
    if let Some(language) = std::env::var("SHOTPOET_LANG").ok().and_then(|code| Language::from_code(&code)) {
        return Some(language);
    }

    Language::from_code(std::fs::read_to_string(preference_file()?).ok()?.trim())
}

fn flatten(prefix: &str, value: &Value, into: &mut HashMap<String, Entry>) {
    match value {
        Value::String(text) => {
            into.insert(prefix.to_owned(), Entry::Text(text.clone()));
        }
        Value::Object(map) => {
            let rules = ["zero", "one", "two", "few", "many", "other"];
            let plural = map.get("other").is_some_and(Value::is_string) && map.keys().all(|key| rules.contains(&key.as_str()));

            if plural {
                let forms = map.iter().filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned()))).collect();
                into.insert(prefix.to_owned(), Entry::Plural(forms));
            } else {
                for (key, value) in map {
                    flatten(&format!("{prefix}.{key}"), value, into);
                }
            }
        }
        _ => {}
    }
}

fn load(language: Language) -> HashMap<String, Entry> {
    let mut entries = HashMap::new();
    let folder = format!("{}/", language.code());

    for name in Locales::iter().filter(|name| name.starts_with(&folder) && name.ends_with(".json")) {
        let Some(file) = Locales::get(&name) else { continue };
        let Ok(value) = serde_json::from_slice::<Value>(&file.data) else { continue };
        let section = name.trim_start_matches(&folder).trim_end_matches(".json");

        flatten(section, &value, &mut entries);
    }

    entries
}

/// 当前语言
pub fn language() -> Language {
    STATE.read().unwrap().language
}

/// 按界面语言排列本地月日与时分
pub fn local_short_time(local: DateTime<Local>) -> String {
    match language() {
        Language::ZhCn | Language::ZhTw | Language::Ja => local.format("%-m月%-d日 %H:%M").to_string(),
        Language::En => local.format("%b %-d, %I:%M %p").to_string(),
        Language::Es => {
            const MONTHS: [&str; 12] = ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"];

            format!("{} {}, {}", local.day(), MONTHS[local.month0() as usize], local.format("%H:%M"))
        }
    }
}

/// 切换语言并保存选择
pub fn set_language(language: Language) {
    let mut state = STATE.write().unwrap();

    state.messages.entry(language).or_insert_with(|| load(language));
    state.language = language;

    if let Some(file) = preference_file() {
        let _ = std::fs::create_dir_all(file.parent().unwrap_or(&file));
        let _ = std::fs::write(file, language.code());
    }
}

fn plural_form(language: Language, count: i64) -> &'static str {
    match language {
        Language::En | Language::Es if count == 1 => "one",
        _ => "other",
    }
}

fn pick(entry: Option<&Entry>, language: Language, count: i64) -> Option<String> {
    match entry? {
        Entry::Text(text) => Some(text.clone()),
        Entry::Plural(forms) => forms.get(plural_form(language, count)).or_else(|| forms.get("other")).cloned(),
    }
}

fn fill(text: String, params: &[(&str, String)]) -> String {
    if params.is_empty() {
        return text;
    }

    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();

    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let tail = &rest[start + 1..];

        match tail.find('}') {
            Some(end) if tail[..end].chars().all(|c| c.is_alphanumeric() || c == '_') => {
                let name = &tail[..end];

                match params.iter().find(|(key, _)| *key == name) {
                    Some((_, value)) => out.push_str(value),
                    None => {
                        out.push('{');
                        out.push_str(name);
                        out.push('}');
                    }
                }
                rest = &tail[end + 1..];
            }
            _ => {
                out.push('{');
                rest = tail;
            }
        }
    }

    out.push_str(rest);

    out
}

/// 取文案并替换参数：`t_with("agent.credits", &[("count", "3".into())])`
pub fn t_with(key: &str, params: &[(&str, String)]) -> String {
    let count = params.iter().find(|(name, _)| *name == "count").and_then(|(_, value)| value.parse::<i64>().ok()).unwrap_or(0);
    let state = STATE.read().unwrap();

    let text = pick(state.messages.get(&state.language).and_then(|messages| messages.get(key)), state.language, count)
        .or_else(|| pick(state.messages.get(&Language::En).and_then(|messages| messages.get(key)), Language::En, count))
        .unwrap_or_else(|| key.to_owned());

    fill(text, params)
}

/// 取文案
pub fn t(key: &str) -> String {
    t_with(key, &[])
}

/// 取文案，语言包里没有时用 `fallback`
pub fn t_or(key: &str, fallback: &str) -> String {
    let text = t(key);

    if text == key { fallback.to_owned() } else { text }
}

/// 服务端提示的匹配模式：键、固定片段、参数名
type ServerPattern = (String, Vec<String>, Vec<String>);

/// 服务端返回的英文提示按 `errors` 分区的英文原文匹配，`{name}` 处为可变部分，匹配后换成当前语言；对不上时原样返回
pub fn translate_server(message: &str) -> String {
    static PATTERNS: LazyLock<Vec<ServerPattern>> = LazyLock::new(|| {
        let state = STATE.read().unwrap();
        let Some(english) = state.messages.get(&Language::En) else { return Vec::new() };

        english
            .iter()
            .filter(|(key, _)| key.starts_with("errors."))
            .filter_map(|(key, entry)| match entry {
                Entry::Text(text) => {
                    // 把原文按 `{name}` 切成固定片段与参数名
                    let mut literals = vec![String::new()];
                    let mut names = Vec::new();
                    let mut rest = text.as_str();

                    while let Some(start) = rest.find('{') {
                        let tail = &rest[start + 1..];
                        let Some(end) = tail.find('}') else { break };

                        literals.last_mut()?.push_str(&rest[..start]);
                        names.push(tail[..end].to_owned());
                        literals.push(String::new());
                        rest = &tail[end + 1..];
                    }

                    literals.last_mut()?.push_str(rest);

                    Some((key.clone(), literals, names))
                }
                Entry::Plural(_) => None,
            })
            .collect()
    });

    'next: for (key, literals, names) in PATTERNS.iter() {
        let mut rest = message;

        let Some(after) = rest.strip_prefix(literals[0].as_str()) else { continue };
        rest = after;
        let mut values = Vec::new();

        for (index, name) in names.iter().enumerate() {
            let literal = &literals[index + 1];

            let end = if index + 1 == names.len() {
                if !rest.ends_with(literal.as_str()) || rest.len() < literal.len() {
                    continue 'next;
                }
                rest.len() - literal.len()
            } else {
                match rest.find(literal.as_str()) {
                    Some(end) if !literal.is_empty() => end,
                    _ => continue 'next,
                }
            };

            values.push((name.as_str(), translate_server(&rest[..end])));
            rest = &rest[end + literal.len()..];
        }

        if !rest.is_empty() {
            continue;
        }

        return t_with(key, &values.iter().map(|(name, value)| (*name, value.clone())).collect::<Vec<_>>());
    }

    message.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_params_plural_and_server_messages() {
        assert_eq!(t("desktop.login.title"), t_with("desktop.login.title", &[]));
        assert_ne!(t("desktop.login.title"), "desktop.login.title");
        assert_eq!(t("no.such.key"), "no.such.key");
        assert_eq!(fill("a {x} b {y} {z".into(), &[("x", "1".into()), ("y", "2".into())]), "a 1 b 2 {z");
        assert_eq!(plural_form(Language::En, 1), "one");
        assert_eq!(plural_form(Language::Ja, 1), "other");
    }
}
