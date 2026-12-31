//! 提示词里写明的比例、分辨率与时长套用到生成参数，手写的图片编号在输入框下方提示改用引用

use super::*;
use regex::{Captures, Regex};
use std::sync::LazyLock;

/// 提示词里写明的参数，比例按出现顺序排列，其余取最后一处
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Hints {
    ratios: Vec<String>,
    resolution: Option<String>,
    duration: Option<i64>,
}

fn word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

// 逐处匹配，`fits` 按前后的文字判断是否成立，不成立时从下一个字符重新匹配
fn scan<'t>(pattern: &Regex, text: &'t str, fits: impl Fn(&Captures, &str, &str) -> bool) -> Vec<Captures<'t>> {
    let mut found = Vec::new();
    let mut at = 0;
    while let Some(capture) = pattern.captures_at(text, at) {
        let range = capture.get(0).unwrap().range();
        if fits(&capture, &text[..range.start], &text[range.end..]) {
            at = range.end;
            found.push(capture);
        } else {
            at = range.start + text[range.start..].chars().next().map_or(1, char::len_utf8);
        }
    }
    found
}

impl Hints {
    pub(super) fn of(prompt: &Value) -> Self {
        static RATIO: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"([0-9]{1,2}(?:\.[0-9])?)\s*[:：∶]\s*([0-9]{1,2}(?:\.[0-9])?)").unwrap());
        static RESOLUTION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)(?:([124])\s?k|(480|540|720|768|1080|1440)\s?p)").unwrap());
        static DURATION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)([0-9]{1,2})[\s-]?(?:seconds?|secs?|s|秒)").unwrap());
        let text: String = array(prompt).iter().filter_map(Value::as_str).collect();
        let digit = |c: char| c.is_ascii_digit() || matches!(c, ':' | '.' | '：');
        let unit = |_: &Captures, before: &str, after: &str| !before.ends_with(|c| word(c) || c == '.') && !after.starts_with(word);
        let number = |capture: &Captures, i: usize| capture[i].parse::<f64>().unwrap_or_default();
        Self {
            ratios: scan(&RATIO, &text, |_, before, after| !before.ends_with(digit) && !after.starts_with(digit))
                .iter()
                .map(|capture| (number(capture, 1), number(capture, 2)))
                .filter(|(w, h)| *w > 0. && *h > 0.)
                .map(|(w, h)| format!("{w}:{h}"))
                .collect(),
            resolution: scan(&RESOLUTION, &text, unit).last().map(|capture| match capture.get(1) {
                Some(n) => format!("{}K", n.as_str()),
                None => format!("{}p", &capture[2]),
            }),
            duration: scan(&DURATION, &text, unit).last().and_then(|capture| capture[1].parse().ok()),
        }
    }
}

/// 提示词文字里第一处手写的图片编号，紧跟量词、单位或常用词的不算
fn typed_number(prompt: &Value) -> Option<String> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)(?:参考|參考)?[图圖][片像]?[^\S\n]*(?:([0-9]{1,2})|([一二三四五六七八九十]))",
            r"|第[^\S\n]*(?:[0-9]{1,2}|[一二三四五六七八九十])[^\S\n]*[张張幅][^\S\n]*(?:参考|參考)?[图圖]",
            r"|(?-u:\b)(?:image|img|picture|reference|ref)[^\S\n]*([0-9]{1,2})",
        ))
        .unwrap()
    });
    const COUNTERS: &str = "张張幅个個倍秒帧幀比";
    const WORDS: &str = "致样樣模起张張幅个個些般直定次维維视視官周宫宮分角侧側边邊半共比倍秒";
    let fits = |capture: &Captures, _: &str, after: &str| {
        let mut rest = after.chars();
        let next = rest.next();
        let decimal = next == Some('.') && rest.next().is_some_and(|c| c.is_ascii_digit());
        if capture.get(1).is_some() {
            let counted = after.trim_start_matches(|c: char| c != '\n' && c.is_whitespace()).starts_with(|c| COUNTERS.contains(c));
            !(decimal || counted || next.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '：' | '%')))
        } else if capture.get(2).is_some() {
            !next.is_some_and(|c| WORDS.contains(c))
        } else if capture.get(3).is_some() {
            !(decimal || next.is_some_and(|c| word(c) || matches!(c, ':' | '%')))
        } else {
            true
        }
    };
    array(prompt).iter().filter_map(Value::as_str).find_map(|text| scan(&NUMBER, text, fits).first().map(|capture| capture[0].to_owned()))
}

/// 有参考图时手写的编号不指向参考图，首尾帧不能引用，不提示
pub(super) fn typed_reference(value: &Value) -> Option<String> {
    let counts = params::counts(&value["inputs"]);
    if counts.references == 0 || counts.end_frame {
        return None;
    }
    typed_number(&value["draft"]["prompt"]).map(|text| t_with("composer.mention.typedNumber", &[("text", text)]))
}

impl Canvas {
    /// 写明的参数有变化时套用一次，当前型号不支持的不动。写法不变时不再套用，手动改过的选择得以保留
    pub(super) fn sync_hints(&mut self, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_ref() else { return };
        let draft = &edit.value["draft"];
        if !matches!(string(&draft["kind"]), "image" | "video")
            || draft["audio"].is_object()
            || draft["videoEdit"].is_object()
            || edit.composing(cx)
        {
            return;
        }
        let hints = Hints::of(&draft["prompt"]);
        if hints == edit.hints {
            return;
        }
        let Some(model) = self.store.read(cx).model(string(&draft["model"])) else { return };
        let caps = model.capabilities_of(Some(params::mode(draft, &edit.value["inputs"])));
        let mut value = edit.value.clone();
        if !self.previewing(edit, &edit.value, cx)
            && let Some(resolution) = hints.resolution.as_ref().filter(|r| caps.resolutions.contains(r))
        {
            value["draft"]["resolution"] = json!(resolution);
        }
        let resolution = string(&value["draft"]["resolution"]).to_owned();
        let ratios = caps.ratios_by_resolution.get(&resolution).unwrap_or(&caps.ratios);
        if let Some(ratio) = hints.ratios.iter().rfind(|r| ratios.contains(r)) {
            value["draft"]["ratio"] = json!(ratio);
        }
        let durations = caps.duration_by_resolution.get(&resolution).unwrap_or(&caps.durations);
        if draft["kind"] == "video"
            && let Some(duration) = hints.duration.filter(|n| durations.contains(n))
        {
            value["draft"]["duration"] = json!(duration);
        }
        let changed = value != edit.value;
        if changed {
            self.normalize_draft(&mut value, cx);
            self.store.update(cx, |store, _| store.remember_choice(&value["draft"]));
        }
        let Some(edit) = self.inspector.active.as_mut() else { return };
        edit.hints = hints;
        if changed {
            edit.value = value;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Hints, typed_number};
    use serde_json::json;

    #[test]
    fn hints_skip_longer_numbers() {
        let read = |text: &str| Hints::of(&json!([text]));
        let hints = read("画面 9:16，4K 质感，先 5s 后 10 秒钟，最后 16 ： 9.0");
        assert_eq!((hints.ratios, hints.resolution, hints.duration), (vec!["9:16".into(), "16:9".into()], Some("4K".into()), Some(10)));
        assert_eq!(read("12:30:45 拍到 1080px，115s，v2k，0:9"), Hints::default());
        assert_eq!(read("shot in 720P, 8-second clip").resolution.as_deref(), Some("720p"));
    }

    #[test]
    fn typed_numbers_skip_counts() {
        let read = |text: &str| typed_number(&json!([text]));
        for (text, found) in [
            ("把图一换成夜景", "图一"),
            ("参考图 3 的光线", "参考图 3"),
            ("用第 2 张图", "第 2 张图"),
            ("参考Image 2的构图", "Image 2"),
            ("图片 2 张，图 2", "图 2"),
        ] {
            assert_eq!(read(text).as_deref(), Some(found));
        }
        for text in ["图片 2 张", "图片 4K", "图片 16:9", "与参考图一致", "参考图五官", "image 2.5", "preimage 2", "ref 12px"]
        {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
