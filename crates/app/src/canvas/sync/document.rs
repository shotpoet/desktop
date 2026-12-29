//! 分镜表内逐步撤销，画布只合并同一编辑会话的连续保存

use super::*;

impl Command {
    // 只核对单个节点的内容编辑及其撤销、重做，其他操作按各自的提交规则处理
    pub(super) fn edit_patch(&self, direction: Direction) -> Option<&Value> {
        if !matches!(direction, Direction::Inspector(_) | Direction::Undo | Direction::Redo)
            || self.method != Method::PATCH
            || !self.path.ends_with("/nodes")
            || self.guard.is_some()
            || !array(&self.body["frames"]).is_empty()
        {
            return None;
        }
        let [patch] = array(&self.body["nodes"]) else { return None };
        let fields = patch.as_object()?;
        let content = ["name", "text", "script", "draft", "inputs"];
        (content.iter().any(|&f| fields.contains_key(f))
            && fields.keys().all(|f| f == "key" || f.starts_with("expect") || content.contains(&f.as_str())))
        .then_some(patch)
    }

    pub(super) fn edit_confirmed(patch: &Value, nodes: &[Value]) -> bool {
        let id = key(patch);
        let Some(node) = nodes.iter().find(|n| key(n) == id) else { return false };
        ["name", "text", "script", "draft", "inputs"].iter().all(|&field| {
            patch.get(field).is_none_or(|value| match field {
                "name" | "text" => value.as_str().is_some_and(|s| s == node[field].as_str().unwrap_or_default()),
                "inputs" => array(value) == array(&node[field]),
                _ => *value == node[field],
            })
        })
    }

    fn record_inverse(&self, mut inverse: Self, direction: Direction, stack: &mut Vec<Self>) {
        if matches!(direction, Direction::Inspector(_))
            && let Some(Completion::Script(session)) = self.on_success.as_deref()
        {
            let saved = &self.body["nodes"][0];
            if let Some(last) = stack.last_mut()
                && let Some(Completion::Script(previous)) = last.on_success.as_deref()
                && std::sync::Arc::ptr_eq(session, previous)
                && last.path == self.path
                && key(&last.body["nodes"][0]) == key(saved)
                && last.body["nodes"][0]["expectScript"] == saved["expectScript"]
                && inverse.body["nodes"][0]["script"] == saved["expectScript"]
            {
                let first = &mut last.body["nodes"][0];
                if first["script"] == saved["script"] {
                    stack.pop();
                } else {
                    first["expectScript"] = saved["script"].clone();
                }
                return;
            }
            inverse.on_success = self.on_success.clone();
        }
        stack.push(inverse);
        if stack.len() > 200 {
            stack.remove(0);
        }
    }
}

impl Canvas {
    pub(super) fn record_history(&mut self, command: &Command, inverse: Command, direction: Direction) {
        let stack = if direction == Direction::Undo { &mut self.redo } else { &mut self.undo };
        command.record_inverse(inverse, direction, stack);
        if !matches!(direction, Direction::Undo | Direction::Redo) {
            self.redo.clear();
        }
    }

    // 保存回执和首次核对都丢失时，等读到最新画布再确定撤销顺序
    pub(super) fn confirm_history(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_history.take() else { return };
        let PendingHistory { command, inverse, direction } = *pending;
        let saved = if command.move_attempt.is_some() {
            !self.auto && command.move_confirmed(&self.nodes, &self.frames).unwrap_or(false)
        } else {
            Command::edit_confirmed(&command.body["nodes"][0], &self.nodes)
        };
        if saved {
            self.record_history(&command, inverse, direction);
        } else {
            self.cancel_pending_history();
            if matches!(direction, Direction::Undo | Direction::Redo) {
                let stack = if direction == Direction::Undo { &mut self.undo } else { &mut self.redo };
                stack.push(std::sync::Arc::unwrap_or_clone(command));
            }
        }
        if !self.writes.is_empty() {
            self.run_next(cx);
        }
    }
}
