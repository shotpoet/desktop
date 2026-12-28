//! 分镜表内逐步撤销，画布只合并同一编辑会话的连续保存

use super::*;

impl Command {
    pub(super) fn record_inverse(&self, mut inverse: Self, direction: Direction, stack: &mut Vec<Self>) {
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
