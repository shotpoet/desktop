//! 编辑期间按字段合并协作者的改动。输入与提示词中的素材编号必须一起校验

use super::*;

fn merge(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool) -> bool {
    if base == remote {
        return false;
    }
    if local != base && local != remote && !theirs {
        return true;
    }
    *base = remote.clone();
    *local = remote.clone();
    false
}

const GROUPS: [&str; 3] = ["shots", "characters", "scenes"];

fn same_ids(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a["id"].is_string() && a["id"] == b["id"])
}

pub(super) fn same_rows(old: &Value, next: &Value) -> bool {
    GROUPS.iter().all(|&group| match (old[group].as_array(), next[group].as_array()) {
        (Some(a), Some(b)) => same_ids(a, b),
        _ => old.get(group) == next.get(group),
    })
}

fn merge_cells(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool, skip: &[&str]) -> bool {
    if !base.is_object() || !local.is_object() || !remote.is_object() {
        return merge(base, local, remote, theirs);
    }
    let old = base.as_object_mut().unwrap();
    let mine = local.as_object_mut().unwrap();
    let next = remote.as_object().unwrap();
    let keys: HashSet<_> = old.keys().chain(next.keys()).cloned().collect();
    let mut conflict = false;
    for k in keys {
        if skip.contains(&k.as_str()) || old.get(&k) == next.get(&k) {
            continue;
        }
        if !theirs && mine.get(&k) != old.get(&k) && mine.get(&k) != next.get(&k) {
            conflict = true;
        } else if let Some(value) = next.get(&k) {
            old.insert(k.clone(), value.clone());
            mine.insert(k, value.clone());
        } else {
            old.remove(&k);
            mine.remove(&k);
        }
    }
    conflict
}

// 一方插入行或调整顺序时，将另一方的单元格修改按行标识放回新位置
fn merge_reordered(base: &Value, local: &Value, remote: &Value) -> Option<Value> {
    let mut merged = local.clone();
    if merge_cells(&mut base.clone(), &mut merged, remote, false, &GROUPS) {
        return None;
    }
    for group in GROUPS {
        if base.get(group).is_none() && local.get(group).is_none() && remote.get(group).is_none() {
            continue;
        }
        let old = base[group].as_array()?;
        let mine = local[group].as_array()?;
        let next = remote[group].as_array()?;
        let (ordered, edits) = if same_ids(old, mine) {
            (next, mine)
        } else if same_ids(old, next) {
            (mine, next)
        } else {
            return None;
        };
        let mut rows = ordered.clone();
        let mut ids = HashMap::new();
        for (i, row) in ordered.iter().enumerate() {
            let id = row["id"].as_str()?;
            if id.is_empty() || ids.insert(id, i).is_some() {
                return None;
            }
        }
        // 删除角色会联动修改镜头引用，遇到删除、标识重复或同一单元格冲突时保留两份脚本
        for (before, edited) in old.iter().zip(edits) {
            let index = ids.remove(before["id"].as_str()?)?;
            if merge_cells(&mut before.clone(), &mut rows[index], edited, false, &[]) {
                return None;
            }
        }
        merged[group] = Value::Array(rows);
    }
    Some(merged)
}

fn merge_script(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool) -> bool {
    if base == remote || base == local || local == remote {
        return merge(base, local, remote, theirs);
    }
    if !same_rows(base, local) || !same_rows(base, remote) {
        if let Some(merged) = merge_reordered(base, local, remote) {
            *base = remote.clone();
            *local = merged;
            return false;
        }
        return merge(base, local, remote, theirs);
    }
    let mut conflict = merge_cells(base, local, remote, theirs, &GROUPS);
    for group in GROUPS {
        for (i, row) in array(&remote[group]).iter().enumerate() {
            conflict |= merge_cells(&mut base[group][i], &mut local[group][i], row, theirs, &[]);
        }
    }
    conflict
}

pub(super) fn update_history(stack: &mut Vec<Value>, previous: &Value, current: &Value) {
    for i in (0..stack.len()).rev() {
        if merge_script(&mut previous.clone(), &mut stack[i], current, false) {
            stack.drain(..=i);
            break;
        }
    }
    stack.dedup();
    if stack.last() == Some(current) {
        stack.pop();
    }
}

impl Edit {
    pub(super) fn matches(&self, node: &Value) -> bool {
        self.key == node["key"]
            && self.kind == node["kind"]
            && (self.version == version_key(node)
                || (self.version.is_empty() && matches!(self.kind.as_str(), "text" | "script") && array(&node["versions"]).is_empty()))
    }

    pub(super) fn keep(&self) -> bool {
        self.saving > 0 || self.modified() || self.dirty() || self.save_error.is_some()
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.name.read(cx).is_composing() || self.editor.read(cx).is_composing() || self.audio_input.read(cx).is_composing()
    }

    fn combine(kind: &str, old: &mut Value, mine: &mut Value, remote: &Value, theirs: bool) -> bool {
        let mut conflict = false;
        for field in ["name", "text"] {
            conflict |= merge(&mut old[field], &mut mine[field], &remote[field], theirs);
        }
        if kind == "script" && old["script"] != remote["script"] {
            conflict |= merge_script(&mut old["script"], &mut mine["script"], &remote["script"], theirs);
        }
        if matches!(kind, "draft" | "generation") && (old["draft"] != remote["draft"] || old["inputs"] != remote["inputs"]) {
            let same_inputs = old["inputs"] == mine["inputs"] && old["inputs"] == remote["inputs"];
            let same_model =
                ["kind", "model"].iter().all(|&k| old["draft"][k] == mine["draft"][k] && old["draft"][k] == remote["draft"][k]);
            if same_inputs && same_model && [remote, &*old, &*mine].iter().all(|v| v["draft"]["prompt"].is_array()) {
                conflict |= merge(&mut old["draft"]["prompt"], &mut mine["draft"]["prompt"], &remote["draft"]["prompt"], theirs);
                let mut next = remote["draft"].clone();
                next["prompt"] = Value::Null;
                let previous = old["draft"]["prompt"].take();
                let prompt = mine["draft"]["prompt"].take();
                conflict |= merge(&mut old["draft"], &mut mine["draft"], &next, theirs);
                old["draft"]["prompt"] = previous;
                mine["draft"]["prompt"] = prompt;
            } else if theirs
                || (mine["inputs"] == old["inputs"] && mine["draft"] == old["draft"])
                || (mine["inputs"] == remote["inputs"] && mine["draft"] == remote["draft"])
            {
                for field in ["draft", "inputs"] {
                    old[field] = remote[field].clone();
                    mine[field] = remote[field].clone();
                }
            } else {
                conflict = true;
            }
        } else if !matches!(kind, "draft" | "generation") {
            mine["inputs"] = remote["inputs"].clone();
            old["inputs"] = remote["inputs"].clone();
        }
        conflict
    }

    pub(super) fn submitted(&self, patch: &Value) -> Value {
        let mut submitted = self.base.clone();
        for field in ["name", "text", "script", "draft", "inputs"] {
            if let Some(value) = patch.get(field) {
                submitted[field] = value.clone();
            }
        }
        submitted
    }

    pub(super) fn reconcile(
        &mut self,
        remote: &Value,
        theirs: bool,
        sheet: Option<&mut script::Sheet>,
        window: &mut Window,
        cx: &mut Context<Canvas>,
    ) {
        if !theirs && self.sent.is_some() && self.save_error == Some(SaveError::Retrying) {
            return;
        }
        if let Some(sent) = self.sent.take() {
            // 回执丢失时先合并队友改动的其他单元格或参数，再核对已提交的字段
            let mut merged = self.submitted(&sent);
            Self::combine(&self.kind, &mut self.base.clone(), &mut merged, remote, false);
            for fields in [&["name"][..], &["text"], &["script"], &["draft", "inputs"]] {
                if sent.get(fields[0]).is_none() || fields.iter().all(|&k| remote[k] == self.base[k]) {
                    continue;
                }
                // 提交后改回原值也属于本地修改
                if fields.iter().all(|&k| remote[k] == merged[k]) || fields.iter().all(|&k| self.value[k] == self.base[k]) {
                    for &k in fields {
                        self.base[k] = sent[k].clone();
                    }
                }
            }
        }
        let previous =
            sheet.filter(|s| s.matches(self) && self.base["script"] != remote["script"]).map(|s| (s, self.value["script"].clone()));
        // 输入控件可能已经收到了按键，变更事件尚未写回编辑记录
        let sync_name = theirs || self.name.read(cx).value().as_ref() == string(&self.value["name"]);
        let sync_prompt = theirs || self.editor.read(cx).content() == display_prompt(&self.value);
        let sync_audio =
            theirs || self.audio_input.read(cx).value().as_ref() == string(&self.value["draft"]["audio"][audio_key(&self.value)]);
        let conflict = Self::combine(&self.kind, &mut self.base, &mut self.value, remote, theirs);
        if let Some((sheet, previous)) = previous {
            sheet.reconcile(&previous, &self.value["script"]);
        }
        self.save_error = if conflict {
            Some(SaveError::Conflict)
        } else if self.dirty() && matches!(self.save_error, Some(SaveError::Failed | SaveError::Retrying)) && !theirs {
            self.save_error
        } else {
            None
        };
        let name = string(&self.value["name"]);
        if sync_name && self.name.read(cx).value().as_ref() != name {
            self.name.update(cx, |s, cx| s.set_value(name.to_owned(), window, cx));
        }
        let prompt = display_prompt(&self.value);
        if sync_prompt && self.editor.read(cx).content() != prompt {
            self.editor.update(cx, |s, cx| s.set_value(prompt, window, cx));
        }
        let audio = string(&self.value["draft"]["audio"][audio_key(&self.value)]);
        if sync_audio && self.audio_input.read(cx).value().as_ref() != audio {
            self.audio_input.update(cx, |s, cx| s.set_value(audio.to_owned(), window, cx));
        }
    }

    // 同一节点连续提交时，从后向前恢复各字段的编辑起点，保留输入框中的最新内容
    fn failed(&mut self, patch: &Value, retry: bool) {
        for (field, expected) in [("name", "expectName"), ("text", "expectText"), ("script", "expectScript")] {
            if let Some(value) = patch.get(expected) {
                self.base[field] = value.clone();
            }
        }
        if let Some(expected) = patch.get("expect") {
            self.base["inputs"] = expected["inputs"].clone();
            self.base["draft"] = expected["draft"].clone();
        }
        self.save_error = (self.dirty() || self.sent.is_some()).then_some(if retry { SaveError::Retrying } else { SaveError::Failed });
    }
}

impl Canvas {
    // 请求发出后继续编辑的内容仍归原版本，切换版本时可另存
    pub(in crate::canvas) fn submitted_version(&mut self, id: EntityId, submitted: &Value) {
        let inspector = &mut self.inspector;
        if let Some(edit) = inspector.active.iter_mut().chain(&mut inspector.held).find(|edit| edit.editor.entity_id() == id)
            && edit.value["draft"] == submitted["draft"]
            && edit.value["inputs"] == submitted["inputs"]
        {
            edit.value["draft"] = edit.base["draft"].clone();
            edit.value["inputs"] = edit.base["inputs"].clone();
        }
        if inspector.active.as_ref().is_some_and(|edit| edit.editor.entity_id() == id && !edit.keep()) {
            inspector.active = None;
            inspector.menu = None;
        }
        inspector.held.retain(Edit::keep);
    }

    pub(in crate::canvas) fn inspector_result(&mut self, id: EntityId, failed: Option<(&Value, bool)>) {
        let inspector = &mut self.inspector;
        if let Some(edit) = inspector.active.iter_mut().chain(&mut inspector.held).find(|e| e.editor.entity_id() == id) {
            edit.saving = edit.saving.saturating_sub(1);
            if let Some((body, retry)) = failed {
                edit.failed(&body["nodes"][0], retry);
            } else {
                inspector.failures = 0;
            }
            if inspector.sheet.as_mut().is_some_and(|sheet| sheet.complete_close(edit, failed.is_some())) {
                inspector.sheet = None;
            }
        }
        inspector.held.retain(Edit::keep);
    }

    pub(in crate::canvas) fn retry_inspector(
        &mut self,
        error: &shotpoet_core::api::Error,
        sent: Option<(EntityId, &Value)>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(delay) = super::super::sync::save_retry_delay(error, self.inspector.failures) else { return false };
        if !self.inspector.active.iter().chain(&self.inspector.held).any(|edit| edit.saving > 0) {
            return false;
        }
        if let Some((id, patch)) = sent
            && !matches!(error, shotpoet_core::api::Error::RateLimited { .. })
            && let Some(edit) = self.inspector.active.iter_mut().chain(&mut self.inspector.held).find(|e| e.editor.entity_id() == id)
        {
            edit.sent = Some(patch.clone());
        }
        self.inspector.failures = self.inspector.failures.saturating_add(1);
        self.inspector.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            let _ = this.update(cx, |this, cx| {
                this.inspector.retry = None;
                if this.inspector.active.iter().chain(&this.inspector.held).any(|e| e.save_error == Some(SaveError::Retrying)) {
                    this.load(true, cx);
                }
            });
        }));
        true
    }

    /// 重试前先读取画布，核对版本并合并队友的修改。只重试带有期望值的节点编辑
    pub(in crate::canvas) fn resume_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only || self.failed || self.busy || self.loading || self.refresh_pending || self.inspector.retry.is_some() {
            return;
        }
        let inspector = &mut self.inspector;
        let mut pending = vec![];
        for edit in inspector.active.iter_mut().chain(&mut inspector.held) {
            if edit.save_error != Some(SaveError::Retrying)
                || inspector.inline == Some(edit.editor.entity_id())
                || edit.rename.is_some()
                || edit.saving > 0
                || edit.composing(cx)
                || edit.too_long()
            {
                continue;
            }
            let Some(node) = self.nodes.iter().find(|n| edit.matches(n)) else {
                edit.save_error = Some(SaveError::Failed);
                continue;
            };
            let sheet = inspector.sheet.as_mut().filter(|s| s.matches(edit));
            if sheet.as_ref().is_some_and(|s| s.composing(cx)) {
                continue;
            }
            let latest = fields(node);
            edit.save_error = None;
            edit.reconcile(&latest, false, sheet, window, cx);
            if edit.save_error.is_none() && edit.dirty() {
                pending.push(edit.begin_save());
            }
        }
        inspector.held.retain(Edit::keep);
        for (id, patch) in pending {
            self.send_edit(id, patch, cx);
        }
    }

    pub(super) fn resolve_edit(&mut self, mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_mut() else { return };
        let Some(node) = self.nodes.iter().find(|n| edit.matches(n)) else { return };
        let latest = fields(node);
        if mine && edit.save_error == Some(SaveError::Failed) {
            edit.save_error = Some(SaveError::Retrying);
            self.load(true, cx);
            return;
        }
        if !mine && edit.save_error != Some(SaveError::Conflict) {
            if let Some(sheet) = self.inspector.sheet.as_mut().filter(|s| s.matches(edit)) {
                sheet.reset_document();
                edit.value.clone_from(&edit.base);
                edit.reconcile(&latest, true, None, window, cx);
                self.focus.focus(window, cx);
            } else {
                self.inspector.active = None;
                self.inspector.sheet = None;
            }
        } else {
            edit.reconcile(&latest, !mine, self.inspector.sheet.as_mut(), window, cx);
            edit.base = latest;
            edit.save_error = None;
            self.flush_inspector(cx);
        }
        cx.notify();
    }
}
