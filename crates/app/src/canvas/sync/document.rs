//! 画布按改动的字段撤销，分镜表同一次编辑的连续保存合并成一步

use super::*;

impl Command {
    // 只核对单个节点的内容编辑及其撤销、重做，其他操作按各自的提交规则处理
    pub(super) fn edit_patch(&self, direction: Direction) -> Option<&Value> {
        let linked = matches!(self.on_success.as_deref(), Some(Completion::Link(_)));
        if !(linked || matches!(direction, Direction::Inspector(_) | Direction::Undo | Direction::Redo))
            || self.method != Method::PATCH
            || (!self.path.ends_with("/nodes") && self.cut_edit().is_none())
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

    /// 未指定节点时查找另存场景的新节点
    pub(in crate::canvas) fn saves_scene(&self, id: Option<&str>) -> bool {
        let scene = |node: &Value| node["scene"].is_object();
        match id {
            Some(id) => array(&self.body["nodes"]).iter().any(|node| key(node) == id && scene(node)),
            None => self.method == Method::POST && (scene(&self.body) || array(&self.body["nodes"]).iter().any(scene)),
        }
    }

    pub(super) fn edit_confirmed(patch: &Value, nodes: &[Value]) -> bool {
        let id = key(patch);
        let Some(node) = nodes.iter().find(|n| key(n) == id) else { return false };
        ["name", "text", "script", "draft", "inputs"].iter().all(|&field| {
            patch.get(field).is_none_or(|value| match field {
                "name" if node["cut"].is_object() => *value == node["cut"]["name"],
                "name" | "text" => value.as_str().is_some_and(|s| s == node[field].as_str().unwrap_or_default()),
                "inputs" => array(value) == array(&node[field]),
                _ => *value == node[field],
            })
        })
    }

    pub(super) fn draft_queued(&self, canvas: &Canvas) -> bool {
        self.path.ends_with("/nodes")
            && self.method == Method::PATCH
            && array(&self.body["nodes"])
                .iter()
                .any(|patch| (patch["draft"].is_object() || patch["inputs"].is_array()) && canvas.in_run(key(patch)))
    }

    /// 草稿发起生成后，参数、素材引用与跳过状态不再恢复，同一步里的其他草稿照常恢复。返回这一步是否已没有可以恢复的内容
    pub(super) fn skip_launched(&mut self, nodes: &[Value]) -> bool {
        if self.method != Method::PATCH || !self.path.ends_with("/nodes") {
            return false;
        }
        let Some(patches) = self.body["nodes"].as_array_mut() else { return false };
        let count = patches.len();
        patches.retain_mut(|patch| {
            let launched = nodes.iter().any(|node| key(node) == key(patch) && node["kind"] != "draft");
            let Some(fields) = patch.as_object_mut().filter(|_| launched) else { return true };
            let before = fields.len();
            fields.retain(|field, _| !matches!(field.as_str(), "draft" | "inputs" | "bypass" | "expect" | "expectBypass"));
            fields.len() == before || fields.len() > 1
        });
        if patches.len() == count {
            return false;
        }
        if let Some(Guard::Bypass(guard)) = self.guard.as_deref_mut() {
            guard.keep(&patches.iter().map(key).collect::<Vec<_>>());
            for patch in patches.iter_mut().filter_map(Value::as_object_mut) {
                patch.remove("expect");
                let current = patch["bypass"] != true;
                patch.insert("expectBypass".to_owned(), json!(current));
            }
        }
        patches.is_empty() && array(&self.body["frames"]).is_empty()
    }

    pub(super) fn prepare_history(&mut self, canvas: &Canvas, cx: &App) -> bool {
        let (output, retried) = match self.on_success.as_deref() {
            Some(Completion::Script { output, retried, .. }) => (output, retried),
            Some(Completion::Draft { retried }) => {
                let patch = &mut self.body["nodes"][0];
                return canvas
                    .node(key(patch))
                    .is_some_and(|node| inspector::restore_draft(patch, node, *retried, &canvas.store.read(cx).acct.models));
            }
            _ => return true,
        };
        let patch = &mut self.body["nodes"][0];
        let Some(node) = canvas.node(key(patch)) else { return false };
        if node["kind"] != "script" || node["output"].as_str().unwrap_or_default() != output {
            return false;
        }
        let current = &node["script"];
        if current == &patch["expectScript"] {
            return !*retried;
        }
        let Some(restored) = inspector::restored_script(&patch["expectScript"], &patch["script"], current) else { return false };
        if &restored == current {
            return false;
        }
        patch["script"] = restored;
        patch["expectScript"] = current.clone();
        true
    }

    fn join_removal(&mut self, other: &Self) -> bool {
        if self.path != other.path || !self.path.ends_with("/removals") {
            return false;
        }
        match (self.guard.as_deref_mut(), other.guard.as_deref()) {
            (Some(Guard::Removal(members)), Some(Guard::Removal(added))) => members.join(added),
            (None, None) => {}
            _ => return false,
        }
        if let Some(ids) = self.body["nodes"].as_array_mut() {
            ids.extend_from_slice(array(&other.body["nodes"]));
        }
        for field in ["nodes", "links"] {
            for (id, value) in other.body["expect"][field].as_object().into_iter().flatten() {
                self.body["expect"][field][id] = value.clone();
            }
        }
        true
    }

    fn record_inverse(&self, mut inverse: Self, direction: Direction, stack: &mut Vec<Self>) {
        if let Some(Completion::Script { session, output, .. }) = self.on_success.as_deref() {
            let saved = &self.body["nodes"][0];
            if matches!(direction, Direction::Inspector(_))
                && let Some(last) = stack.last_mut()
                && let Some(Completion::Script { session: previous, output: version, .. }) = last.on_success.as_deref()
                && std::sync::Arc::ptr_eq(session, previous)
                && version == output
                && last.path == self.path
                && key(&last.body["nodes"][0]) == key(saved)
                && inverse.body["nodes"][0]["script"] == saved["expectScript"]
                && last.body["nodes"][0]["expectScript"] == saved["expectScript"]
            {
                let first = &mut last.body["nodes"][0];
                if first["script"] == saved["script"] {
                    stack.pop();
                } else {
                    first["expectScript"] = saved["script"].clone();
                }
                return;
            }
            inverse.on_success = Some(Box::new(Completion::Script { session: session.clone(), output: output.clone(), retried: false }));
        } else if matches!(self.on_success.as_deref(), Some(Completion::Draft { .. } | Completion::Link(_))) {
            inverse.on_success = Some(Box::new(Completion::Draft { retried: false }));
        } else if direction == Direction::Normal
            && let Some(Completion::Uploaded(batch)) = self.on_success.as_deref()
        {
            // 同一批上传的文件逐个加入，撤销时一并移出
            let same = |step: &&mut Self| matches!(step.on_success.as_deref(), Some(Completion::Uploaded(id)) if id == batch);
            if stack.iter_mut().rev().find(same).is_some_and(|step| step.join_removal(&inverse)) {
                return;
            }
            inverse.on_success = Some(Box::new(Completion::Uploaded(*batch)));
        }
        push_history(stack, inverse);
    }
}

pub(super) fn push_history(stack: &mut Vec<Command>, command: Command) {
    stack.push(command);
    if stack.len() > 200 {
        stack.remove(0);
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
        let (command, inverse, direction) = match *pending {
            PendingHistory::Verify { command, inverse, direction } => (command, inverse, direction),
            PendingHistory::Resume => return self.run_next(cx),
            PendingHistory::RetryEdit { command, direction } => {
                // 发出请求后队友又编辑了节点。只在新版本上合并并重试一次
                let mut command = std::sync::Arc::unwrap_or_clone(command);
                if let Some(Completion::Script { retried, .. } | Completion::Draft { retried }) = command.on_success.as_deref_mut() {
                    *retried = true;
                }
                if !self.read_only && command.skip_launched(&self.nodes) {
                    self.writes.push_front(Queued::History { undo: direction == Direction::Undo });
                } else if !self.read_only && command.draft_queued(self) {
                    let stack = if direction == Direction::Undo { &mut self.undo } else { &mut self.redo };
                    stack.push(command);
                    self.cancel_pending_history();
                    self.cancel_close();
                    toast::error(cx, t("canvas.run.locked"));
                } else if !self.read_only && command.prepare_history(self, cx) {
                    self.writes.push_front(Queued::Write(command, direction));
                } else {
                    self.cancel_pending_history();
                    self.cancel_close();
                    toast::error(cx, t("canvas.history.conflict"));
                }
                return self.run_next(cx);
            }
        };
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

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn step(patch: Value) -> Command {
        Command::new(Method::PATCH, "/api/canvas/boards/b/nodes".to_owned(), json!({"nodes":[patch],"frames":[]}))
    }

    #[test]
    fn launched_drafts_are_skipped_without_losing_other_changes() {
        let nodes = [json!({"key":"made","kind":"generation"}), json!({"key":"open","kind":"draft"}), json!({"key":"text","kind":"text"})];
        let content = |id: &str| json!({"key":id,"draft":{"prompt":"a"},"inputs":[],"expect":{"draft":{"prompt":"b"},"inputs":[]}});
        assert!(step(content("made")).skip_launched(&nodes));
        assert!(step(json!({"key":"made","bypass":false,"expect":{}})).skip_launched(&nodes));

        // 同一步还改了名称时只恢复名称
        let mut renamed = content("made");
        renamed["name"] = json!("old");
        renamed["expectName"] = json!("new");
        let mut renamed = step(renamed);
        assert!(!renamed.skip_launched(&nodes));
        assert_eq!(renamed.body["nodes"], json!([{"key":"made","name":"old","expectName":"new"}]));

        // 仍是草稿、已被移出画布的节点和其他改动照常核对
        for patch in
            [content("open"), content("gone"), json!({"key":"text","text":"a","expectText":"b"}), json!({"key":"made","x":1,"y":2})]
        {
            let mut command = step(patch.clone());
            assert!(!command.skip_launched(&nodes));
            assert_eq!(command.body["nodes"], json!([patch]));
        }
    }

    #[test]
    fn partly_launched_selection_restores_the_remaining_drafts() {
        let draft =
            |id: &str, text: &str, skipped: bool| json!({"key":id,"kind":"draft","draft":{"prompt":[text]},"inputs":[],"bypass":skipped});
        let next = json!({"key":"next","kind":"draft","draft":{},"inputs":[{"node":"a","role":"ref","index":0},{"node":"b","role":"ref","index":0}]});
        let before = [draft("a", "a", false), draft("b", "b", false), next.clone()];
        let patch = |id: &str| json!({"key":id,"bypass":true,"expect":{"draft":{"prompt":[id]},"inputs":[]}});
        let undo = || {
            let body = json!({"nodes":[patch("a"),patch("b")],"frames":[]});
            Command::new(Method::PATCH, "/api/canvas/boards/b/nodes".to_owned(), body)
                .guarded(Guard::Bypass(inspector::Bypass::sample(&before, &["a", "b"])))
        };
        let matches = |command: &Command, nodes: &[Value]| {
            let Some(Guard::Bypass(guard)) = command.guard.as_deref() else { panic!("missing guard") };
            guard.matches(nodes)
        };

        // 甲已发起生成，乙的提示词也有改动
        let launched = json!({"key":"a","kind":"generation","inputs":[]});
        let nodes = [launched.clone(), draft("b", "edited", false), next.clone()];
        let mut command = undo();
        assert!(!matches(&command, &nodes));
        assert!(!command.skip_launched(&nodes));
        assert_eq!(command.body["nodes"], json!([{"key":"b","bypass":true,"expectBypass":false}]));
        assert!(matches(&command, &nodes));

        // 其余草稿的跳过状态已改变、已移出画布或随后也发起生成
        assert!(!matches(&command, &[launched.clone(), draft("b", "b", true)]));
        assert!(!matches(&command, std::slice::from_ref(&launched)));
        assert!(command.skip_launched(&[launched, json!({"key":"b","kind":"generation"})]));

        // 都没有发起生成时仍核对内容和两端的连接
        let mut command = undo();
        assert!(!command.skip_launched(&before) && matches(&command, &before));
        assert_eq!(command.body["nodes"], json!([patch("a"), patch("b")]));
        assert!(!matches(&command, &[draft("a", "a", false), draft("b", "edited", false), next]));
    }
}
