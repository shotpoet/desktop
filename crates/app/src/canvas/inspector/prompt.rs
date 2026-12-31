//! 提示词中的参考文件、文本插入点与图片标注使用不可拆分的行内引用

use gpui_kit::component::input::{InlineToken, InputContent};
use serde_json::{Value, json};

use super::{array, string};
use crate::i18n::t_with;

pub(in crate::canvas) fn as_token(part: &Value) -> InlineToken {
    let label = if !string(&part["name"]).is_empty() {
        string(&part["name"]).to_owned()
    } else if !part["ref"].is_null() {
        t_with("composer.mention.image", &[("index", part["ref"].to_string())])
    } else if !part["video"].is_null() {
        t_with("composer.mention.video", &[("index", part["video"].to_string())])
    } else if !part["audio"].is_null() {
        t_with("composer.referenceAudio", &[("index", part["audio"].to_string())])
    } else {
        format!("#{}", part.get("text").unwrap_or(&part["mark"]))
    };
    let label: String = label.chars().filter(|c| !c.is_control()).take(40).collect();
    InlineToken::new(part.to_string(), format!("@{label}"))
}

pub(in crate::canvas) fn content(parts: &Value) -> InputContent {
    let mut text = String::new();
    let mut tokens = Vec::new();
    for part in array(parts) {
        if let Some(s) = part.as_str() {
            text.push_str(s);
        } else if part.is_object() {
            let token = as_token(part);
            let start = text.len();
            text.push_str(token.label());
            tokens.push((start..text.len(), token));
        }
    }
    let mut content = InputContent::new(text);
    for (range, token) in tokens {
        content = content.with_token(range, token).expect("token boundaries built from UTF-8 labels");
    }
    content
}

pub(in crate::canvas) fn with_slots(parts: &Value) -> InputContent {
    super::presets::slots(content(parts))
}

pub(in crate::canvas) fn parts(content: &InputContent) -> Value {
    let text = content.text().to_string();
    let mut parts = Vec::new();
    let mut start = 0;
    for span in content.tokens() {
        let range = span.range();
        if super::presets::is_slot(span.token()) {
            continue;
        }
        if range.start > start {
            parts.push(json!(&text[start..range.start]));
        }
        if let Ok(value) = serde_json::from_str::<Value>(span.token().id().as_ref())
            && value.is_object()
            && ["ref", "video", "audio", "text", "mark"].iter().any(|&key| value[key].as_u64().is_some())
        {
            parts.push(value);
        } else {
            parts.push(json!(&text[range.clone()]));
        }
        start = range.end;
    }
    if start < text.len() {
        parts.push(json!(&text[start..]));
    }
    Value::Array(parts)
}

/// 同类输入各自编号，首帧排在参考图前面，尾帧不编号
fn order(inputs: &[Value], field: &str) -> Vec<usize> {
    let roles: &[&str] = match field {
        "ref" => &["start", "ref"],
        "video" => &["video"],
        "audio" => &["audio"],
        "text" => &["prompt"],
        _ => &[],
    };
    roles.iter().flat_map(|role| inputs.iter().enumerate().filter_map(move |(i, input)| (input["role"] == **role).then_some(i))).collect()
}

/// 第 `number` 个同类输入在输入列表中的位置
pub(super) fn position(inputs: &[Value], field: &str, number: u64) -> Option<usize> {
    order(inputs, field).get((number as usize).checked_sub(1)?).copied()
}

pub(super) fn mention(inputs: &[Value], index: usize, name: &str) -> Option<Value> {
    for field in ["ref", "video", "audio", "text"] {
        if let Some(position) = order(inputs, field).iter().position(|&i| i == index) {
            return Some(json!({(field):position+1,"name":name}));
        }
    }
    None
}

/// 删除输入或切换首尾帧时同步调整提示词的序号
pub(in crate::canvas) fn remap(parts: &mut Value, before: &[Value], after: &[Value]) {
    remap_inputs(parts, before, after, false);
}

/// 复制与模板保留输入角色，同一结果的首帧和参考图分别编号
pub(in crate::canvas) fn remap_copied(parts: &mut Value, before: &[Value], after: &[Value]) {
    remap_inputs(parts, before, after, true);
}

fn remap_inputs(parts: &mut Value, before: &[Value], after: &[Value], same_role: bool) {
    let Some(parts) = parts.as_array_mut() else { return };
    for field in ["ref", "video", "audio", "text"] {
        let old = order(before, field);
        let new = order(after, field);
        parts.retain_mut(|part| {
            let Some(n) = part[field].as_u64() else { return true };
            let Some(&index) = old.get((n as usize).wrapping_sub(1)) else { return false };
            let source = &before[index];
            let Some(position) = new.iter().position(|&j| {
                let target = &after[j];
                target["node"] == source["node"] && target["index"] == source["index"] && (!same_role || target["role"] == source["role"])
            }) else {
                return false;
            };
            part[field] = json!(position + 1);
            true
        });
    }
}
