//! 带标注、开启样片预览或带优化记录的草稿从 `/api/generations` 单独发起，提交的字段与产品端输入框一致

use super::*;
use std::borrow::Cow;

pub(super) const PREVIEW: &str = "480p";

/// 样片开关与优化记录不写入画布，只属于节点当前的版本
#[derive(Default)]
pub(super) struct Extra {
    version: String,
    preview: bool,
    pub(super) enhancement: Option<String>,
}

/// 请求中的参考文件，提示词里的引用与标注据此核对
#[derive(Default)]
pub(super) struct Files {
    pub refs: Vec<String>,
    pub videos: usize,
    pub audios: usize,
    pub end_frame: bool,
}

fn has_text(prompt: &Value) -> bool {
    array(prompt).iter().any(|part| !string(part).trim().is_empty())
}

fn push(prompt: &mut Vec<Value>, text: &str) {
    if let Some(Value::String(last)) = prompt.last_mut() {
        last.push_str(text);
    } else {
        prompt.push(json!(text));
    }
}

// 每行内的连续空白合并为一个空格，换行保留
fn collapse(text: &str) -> String {
    let mut result = String::new();
    for c in text.chars() {
        if c == '\n' || !c.is_whitespace() {
            result.push(c);
        } else if !result.ends_with(' ') {
            result.push(' ');
        }
    }
    result
}

/// 草稿的提示词写成请求的提示词：文本输入换成文字，没有插入位置的排在最前；引用超出文件数量或标注不在参考图上时换成空格
pub(super) fn request_prompt(parts: &Value, texts: &[String], files: &Files) -> Vec<Value> {
    let mut placed = HashSet::new();
    let mut prompt = Vec::new();
    for part in array(parts) {
        let within = |field: &str, count: usize| part[field].as_u64().is_some_and(|n| n > 0 && n as usize <= count);
        if let Some(text) = part.as_str() {
            push(&mut prompt, &collapse(text));
        } else if within("text", texts.len()) {
            let index = part["text"].as_u64().unwrap_or_default() as usize - 1;
            placed.insert(index);
            push(&mut prompt, &texts[index]);
        } else if within("ref", files.refs.len())
            || within("video", files.videos)
            || within("audio", files.audios)
            || (part["region"].is_object() && !files.end_frame && files.refs.iter().any(|url| part["image"] == **url))
        {
            prompt.push(part.clone());
        } else {
            push(&mut prompt, " ");
        }
    }
    let last = prompt.len().saturating_sub(1);
    for index in 0..prompt.len() {
        let follows = index > 0 && !prompt[index - 1].is_string();
        let Value::String(text) = &mut prompt[index] else { continue };
        let mut next = text.as_str();
        if index == 0 {
            next = next.trim_start();
        } else if follows {
            next = next.trim_start_matches(|c: char| c != '\n' && c.is_whitespace());
        }
        if index == last {
            next = next.trim_end();
        }
        *text = next.to_owned();
    }
    prompt.retain(|part| part != "");
    let lead: Vec<_> = texts
        .iter()
        .enumerate()
        .filter(|(index, text)| !placed.contains(index) && !text.is_empty())
        .map(|(_, text)| text.as_str())
        .collect();
    if !lead.is_empty() {
        let mut lead = lead.join("\n\n");
        match prompt.first_mut() {
            None => prompt.push(json!(lead.trim_end())),
            Some(Value::String(first)) => first.insert_str(0, &format!("{lead}\n\n")),
            Some(_) => {
                lead.push_str("\n\n");
                prompt.insert(0, json!(lead));
            }
        }
    }
    prompt
}

impl Canvas {
    fn extra(&self, edit: &Edit) -> Option<&Extra> {
        self.inspector.extras.get(&edit.key).filter(|extra| extra.version == edit.version)
    }

    fn extra_mut(&mut self) -> Option<&mut Extra> {
        let edit = self.inspector.active.as_ref()?;
        let extra = self.inspector.extras.entry(edit.key.clone()).or_default();
        if extra.version != edit.version {
            *extra = Extra { version: edit.version.clone(), ..Extra::default() };
        }
        Some(extra)
    }

    pub(super) fn preview_offered(&self, value: &Value, cx: &App) -> bool {
        let draft = &value["draft"];
        draft["kind"] == "video"
            && draft["videoEdit"].is_null()
            && self
                .store
                .read(cx)
                .model(string(&draft["model"]))
                .is_some_and(|model| model.capabilities_of(Some(params::mode(draft, &value["inputs"]))).draft)
    }

    pub(super) fn previewing(&self, edit: &Edit, value: &Value, cx: &App) -> bool {
        self.extra(edit).is_some_and(|extra| extra.preview) && value["draft"]["resolution"] == PREVIEW && self.preview_offered(value, cx)
    }

    pub(super) fn set_preview(&mut self, on: bool) {
        if let Some(extra) = self.extra_mut() {
            extra.preview = on;
        }
    }

    pub(super) fn enhancement(&self, edit: &Edit) -> Option<&str> {
        self.extra(edit)?.enhancement.as_deref()
    }

    pub(super) fn set_enhancement(&mut self, record: Option<String>) {
        if let Some(extra) = self.extra_mut() {
            extra.enhancement = record.filter(|id| !id.is_empty());
        }
    }

    // 提示词清空后，之后输入的内容不再计入此前的优化记录
    pub(super) fn forget_enhancement(&mut self) {
        if self.inspector.active.as_ref().is_some_and(|edit| !has_text(&edit.value["draft"]["prompt"])) {
            self.set_enhancement(None);
        }
    }

    pub(super) fn discard_extra(&mut self) {
        if let Some(edit) = &self.inspector.active {
            self.inspector.extras.remove(&edit.key);
        }
    }

    pub(super) fn sends_directly(&self, edit: &Edit, value: &Value, cx: &App) -> bool {
        let draft = &value["draft"];
        matches!(string(&draft["kind"]), "image" | "video")
            && draft["videoEdit"].is_null()
            && (self.previewing(edit, value, cx)
                || self.enhancement(edit).is_some()
                || (edit.kind == "draft" && array(&draft["prompt"]).iter().any(|part| part["mark"].is_number())))
    }

    /// 单独发起的草稿先按型号修正规格，界面报价与提交的内容一致
    pub(super) fn sending_fields<'a>(&self, edit: &'a Edit, cx: &App) -> Cow<'a, Value> {
        let value = self.launch_fields(edit);
        if edit.kind != "draft"
            || !self.sends_directly(edit, &value, cx)
            || self.store.read(cx).model(string(&value["draft"]["model"])).is_none()
        {
            return value;
        }
        let mut next = value.into_owned();
        self.normalize_draft(&mut next, cx);
        Cow::Owned(next)
    }
}

#[cfg(test)]
mod tests {
    use super::{Files, request_prompt};
    use serde_json::{Value, json};

    #[test]
    fn request_prompt_keeps_attached_parts() {
        let files = Files { refs: vec!["/api/files/a.png".into()], ..Files::default() };
        let mark = json!({"mark":1,"image":"/api/files/a.png","region":{"x":0.1,"y":0.1,"width":0.2,"height":0.2}});
        let loose = json!({"mark":2,"image":"/api/files/b.png","region":{"x":0.1,"y":0.1,"width":0.2,"height":0.2}});
        let texts = ["开场".to_owned(), "正文".to_owned()];
        assert_eq!(
            request_prompt(
                &json!(["  把", mark, "  换成  红色 ", loose, {"text":2,"name":"t"}, {"ref":2}, {"ref":1,"name":"a"}, " \n结尾 "]),
                &texts,
                &files
            ),
            vec![json!("开场\n\n把"), mark.clone(), json!("换成 红色  正文 "), json!({"ref":1,"name":"a"}), json!("\n结尾")]
        );
        assert_eq!(request_prompt(&json!([mark]), &[], &Files { end_frame: true, ..files }), Vec::<Value>::new());
        assert_eq!(request_prompt(&json!([]), &["开场\n".to_owned()], &Files::default()), vec![json!("开场")]);
    }
}
