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

pub(super) fn same_rows(old: &Value, next: &Value) -> bool {
    ["shots", "scenes", "characters"].into_iter().all(|group| {
        if !old[group].is_array() || !next[group].is_array() {
            return old.get(group) == next.get(group);
        }
        let a = array(&old[group]);
        let b = array(&next[group]);
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a["id"].is_string() && a["id"] == b["id"])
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

// 镜头或角色增删、换序时按完整脚本处理。行标识一致时分别合并单元格
fn merge_script(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool) -> bool {
    if base == remote || base == local || local == remote || !same_rows(base, local) || !same_rows(base, remote) {
        return merge(base, local, remote, theirs);
    }
    let groups = ["shots", "characters", "scenes"];
    let mut conflict = merge_cells(base, local, remote, theirs, &groups);
    for group in groups {
        for (i, row) in array(&remote[group]).iter().enumerate() {
            conflict |= merge_cells(&mut base[group][i], &mut local[group][i], row, theirs, &[]);
        }
    }
    conflict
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

    fn combine(&mut self, remote: &Value, theirs: bool) -> bool {
        let (old, mine) = (&mut self.base, &mut self.value);
        let mut conflict = false;
        for field in ["name", "text"] {
            conflict |= merge(&mut old[field], &mut mine[field], &remote[field], theirs);
        }
        if self.kind == "script" && old["script"] != remote["script"] {
            conflict |= merge_script(&mut old["script"], &mut mine["script"], &remote["script"], theirs);
        }
        if matches!(self.kind.as_str(), "draft" | "generation") && (old["draft"] != remote["draft"] || old["inputs"] != remote["inputs"]) {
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
        } else if !matches!(self.kind.as_str(), "draft" | "generation") {
            self.value["inputs"] = remote["inputs"].clone();
            self.base["inputs"] = remote["inputs"].clone();
        }
        conflict
    }

    pub(super) fn reconcile(&mut self, remote: &Value, theirs: bool, window: &mut Window, cx: &mut Context<Canvas>) {
        let conflict = self.combine(remote, theirs);
        self.save_error = if conflict {
            Some(SaveError::Conflict)
        } else if self.dirty() && self.save_error == Some(SaveError::Failed) && !theirs {
            Some(SaveError::Failed)
        } else {
            None
        };
        let name = string(&self.value["name"]);
        if self.name.read(cx).value().as_ref() != name {
            self.name.update(cx, |s, cx| s.set_value(name.to_owned(), window, cx));
        }
        let prompt = display_prompt(&self.value);
        if self.editor.read(cx).content() != prompt {
            self.editor.update(cx, |s, cx| s.set_value(prompt, window, cx));
        }
        let audio = string(&self.value["draft"]["audio"][audio_key(&self.value)]);
        if self.audio_input.read(cx).value().as_ref() != audio {
            self.audio_input.update(cx, |s, cx| s.set_value(audio.to_owned(), window, cx));
        }
    }

    // 同一节点连续提交时，从后向前恢复各字段的编辑起点，保留输入框中的最新内容
    fn failed(&mut self, patch: &Value) {
        for (field, expected) in [("name", "expectName"), ("text", "expectText"), ("script", "expectScript")] {
            if let Some(value) = patch.get(expected) {
                self.base[field] = value.clone();
            }
        }
        if let Some(expected) = patch.get("expect") {
            self.base["inputs"] = expected["inputs"].clone();
            self.base["draft"] = expected["draft"].clone();
        }
        self.save_error = self.dirty().then_some(SaveError::Failed);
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

    pub(in crate::canvas) fn inspector_result(&mut self, id: EntityId, failed: Option<&Value>) {
        let inspector = &mut self.inspector;
        if let Some(edit) = inspector.active.iter_mut().chain(&mut inspector.held).find(|e| e.editor.entity_id() == id) {
            edit.saving = edit.saving.saturating_sub(1);
            if let Some(body) = failed {
                edit.failed(&body["nodes"][0]);
            }
        }
        inspector.held.retain(Edit::keep);
    }

    pub(super) fn resolve_edit(&mut self, mine: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = self.inspector.active.as_mut() else { return };
        let Some(node) = self.nodes.iter().find(|n| edit.matches(n)) else { return };
        let latest = fields(node);
        if !mine && edit.save_error != Some(SaveError::Conflict) {
            self.inspector.active = None;
            self.inspector.sheet = None;
        } else {
            edit.reconcile(&latest, !mine, window, cx);
            edit.base = latest;
            edit.save_error = None;
            if let Some(sheet) = &mut self.inspector.sheet {
                sheet.reconcile(&edit.value["script"], cx);
            }
            self.flush_inspector(cx);
        }
        cx.notify();
    }
}
