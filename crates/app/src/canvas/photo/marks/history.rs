use super::*;

pub(super) struct Step {
    pub(super) marks: Vec<Mark>,
    // 旧提示词只用于定位缺失的标注引用，文字和素材引用沿用当前输入
    pub(super) positions: Rc<Value>,
}

pub(super) fn restore(items: &mut Vec<Value>, positions: &[Value], next: &[Mark]) {
    let mut at = 0;
    for (i, part) in positions.iter().enumerate() {
        if part.is_string() {
            continue;
        }
        if let Some(offset) = items[at..].iter().position(|p| p == part) {
            at += offset + 1;
            continue;
        }
        let Some(id) = mark_id(part) else { continue };
        if !next.iter().any(|m| m.id == id) || items.iter().any(|p| mark_id(p) == Some(id)) {
            continue;
        }
        let left = positions[..i].last().and_then(Value::as_str).unwrap_or_default();
        let right = positions.get(i + 1).and_then(Value::as_str).unwrap_or_default();
        let trailing = i + 2 == positions.len() && right == " ";
        let pad = trailing || (i == 0 || left.ends_with(char::is_whitespace)) && right.starts_with(' ');
        let current = items.get(at).and_then(Value::as_str);
        let text = current.unwrap_or_default();
        // 删除引用后两段文字会合并。左侧改过时先按右侧原文定位
        let suffix = if pad { &right[1..] } else { right };
        let split = if text.starts_with(left) {
            left.len()
        } else if !suffix.is_empty()
            && let Some(before) = text.strip_suffix(suffix)
        {
            before.len()
        } else {
            text.char_indices().nth(left.chars().count()).map_or(text.len(), |(at, _)| at)
        };
        let (before, after) = text.split_at(split);
        let mut parts = Vec::new();
        if !before.is_empty() {
            parts.push(json!(before));
        }
        parts.push(part.clone());
        let next_at = at + parts.len();
        if pad && !after.starts_with(right) {
            parts.push(json!(format!(" {after}")));
        } else if !after.is_empty() {
            parts.push(json!(after));
        }
        items.splice(at..at + usize::from(current.is_some()), parts);
        at = next_at;
    }
}
