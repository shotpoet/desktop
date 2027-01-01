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
    let mut ids = HashSet::new();
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| a["id"] == b["id"] && a["id"].as_str().is_some_and(|id| !id.is_empty() && ids.insert(id)))
}

// 同一分镜的出场角色逐项勾选。保留服务端的顺序，再追加本地新选的角色
fn merge_cast(base: &Value, local: &Value, remote: &Value) -> Option<Value> {
    let (old, mine, next) = (base.as_array()?, local.as_array()?, remote.as_array()?);
    for list in [old, mine, next] {
        let mut ids = HashSet::new();
        if !list.iter().all(|v| v.as_str().is_some_and(|id| !id.is_empty() && ids.insert(id))) {
            return None;
        }
    }
    let retained = next.iter().filter(|id| !old.contains(id) || mine.contains(id));
    let added = mine.iter().filter(|id| !old.contains(id) && !next.contains(id));
    Some(Value::Array(retained.chain(added).cloned().collect()))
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
        let concurrent = mine.get(&k) != old.get(&k) && mine.get(&k) != next.get(&k);
        if concurrent
            && k == "characters"
            && let (Some(before), Some(selected), Some(current)) = (old.get(&k), mine.get(&k), next.get(&k))
            && let Some(merged) = merge_cast(before, selected, current)
        {
            old.insert(k.clone(), current.clone());
            mine.insert(k, merged);
        } else if concurrent && !theirs {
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

fn row_positions(rows: &[Value]) -> Option<HashMap<&str, usize>> {
    let mut positions = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        let id = row["id"].as_str()?;
        if id.is_empty() || positions.insert(id, index).is_some() {
            return None;
        }
    }
    Some(positions)
}

// 只合并互不重叠的排序操作。两边都恰好排完同一段原始行时，后面的行不影响这段顺序
fn merge_order(old: &[usize], mine: &mut [usize], next: &[usize]) -> Option<()> {
    let mut start = 0;
    let mut last = 0;
    for (i, &index) in old.iter().enumerate() {
        last = last.max(mine[i]).max(next[i]);
        if last > index {
            continue;
        }
        if mine[start..=i] == old[start..=i] {
            mine[start..=i].copy_from_slice(&next[start..=i]);
        } else if next[start..=i] != old[start..=i] && mine[start..=i] != next[start..=i] {
            return None;
        }
        start = i + 1;
    }
    Some(())
}

fn merge_rows(
    old: &[Value],
    mine: &[Value],
    next: &[Value],
    removed: &mut HashSet<String>,
    theirs: bool,
) -> Option<(Vec<Value>, Vec<Value>, bool)> {
    let original = row_positions(old)?;
    let local = row_positions(mine)?;
    let remote = row_positions(next)?;
    let mut shared = Vec::new();
    for (i, row) in old.iter().enumerate() {
        let id = string(&row["id"]);
        let (rows, positions, index) = match (local.get(id), remote.get(id)) {
            (Some(_), Some(_)) => {
                shared.push(i);
                continue;
            }
            (None, Some(&j)) => (next, &remote, j),
            (Some(&j), None) => (mine, &local, j),
            (None, None) => {
                removed.insert(id.to_owned());
                continue;
            }
        };
        // 一方删除时，另一方不能改写这行，也不能把它移到其他原有行的另一侧
        if rows[index] != *row || positions.iter().any(|(key, &j)| original.get(key).is_some_and(|&p| (p < i) != (j < index))) {
            return None;
        }
        removed.insert(id.to_owned());
    }

    // 新行接在前一条保留的记录之后。同一位置按保存顺序排列
    let mut additions = vec![Vec::new(); old.len() + 1];
    let mut order = Vec::new();
    let mut other = Vec::new();
    for (rows, sequence) in [(next, &mut other), (mine, &mut order)] {
        let mut slot = 0;
        for row in rows {
            let id = string(&row["id"]);
            if let Some(&index) = original.get(id) {
                if local.contains_key(id) && remote.contains_key(id) {
                    sequence.push(index);
                    slot = index + 1;
                }
            } else {
                additions[slot].push(row.clone());
            }
        }
    }
    merge_order(&shared, &mut order, &other)?;

    let mut conflict = false;
    let mut baseline = next.to_vec();
    let mut merged = std::mem::take(&mut additions[0]);
    for index in order {
        let id = string(&old[index]["id"]);
        let target = remote[id];
        baseline[target].clone_from(&old[index]);
        let mut row = mine[local[id]].clone();
        conflict |= merge_cells(&mut baseline[target], &mut row, &next[target], theirs, &[]);
        merged.push(row);
        merged.append(&mut additions[index + 1]);
    }
    Some((baseline, merged, conflict))
}

fn references_removed(shot: &Value, removed: &HashSet<String>) -> bool {
    removed.contains(string(&shot["scene"]))
        || array(&shot["characters"]).iter().any(|id| removed.contains(string(id)))
        || string(&shot["image"]).split("@[").skip(1).any(|s| s.split_once(']').is_some_and(|(id, _)| removed.contains(id.trim())))
}

// 编辑基准遵循服务端行序，本地保留调整后的行序，按标识逐格合并
fn merge_reordered(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool) -> Option<bool> {
    let mut previous = base.clone();
    let mut merged = local.clone();
    let mut removed = HashSet::new();
    let mut conflict = merge_cells(&mut previous, &mut merged, remote, theirs, &GROUPS);
    for group in GROUPS {
        if base.get(group).is_none() && local.get(group).is_none() && remote.get(group).is_none() {
            continue;
        }
        let (baseline, rows, row_conflict) =
            merge_rows(base[group].as_array()?, local[group].as_array()?, remote[group].as_array()?, &mut removed, theirs)?;
        if group == "shots" {
            if !(1..=script::MAX_SHOTS).contains(&rows.len()) {
                return None;
            }
            removed.clear();
        } else if rows.len() > script::MAX_ELEMENTS {
            return None;
        }
        conflict |= row_conflict;
        previous[group] = Value::Array(baseline);
        merged[group] = Value::Array(rows);
    }
    // 标识在脚本内唯一，删除或撤销新增时保留队友仍在引用的角色和场景
    let mut ids = HashSet::new();
    if GROUPS.iter().flat_map(|&group| array(&merged[group])).any(|row| !ids.insert(string(&row["id"])))
        || (!removed.is_empty() && array(&merged["shots"]).iter().any(|shot| references_removed(shot, &removed)))
    {
        return None;
    }
    *base = previous;
    *local = merged;
    Some(conflict)
}

pub(super) fn merge_script(base: &mut Value, local: &mut Value, remote: &Value, theirs: bool, history: bool) -> bool {
    if history && (!base.is_object() || !local.is_object() || !remote.is_object()) {
        return true;
    }
    if base == remote || base == local || local == remote {
        return merge(base, local, remote, theirs);
    }
    if !same_rows(base, local) || !same_rows(base, remote) {
        if let Some(conflict) = merge_reordered(base, local, remote, theirs) {
            return conflict;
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

pub(super) fn update_history(stack: &mut Vec<Value>, previous: &Value, current: &Value, doc: &Value) {
    for i in (0..stack.len()).rev() {
        if merge_script(&mut previous.clone(), &mut stack[i], current, false, true) {
            stack.drain(..=i);
            break;
        }
    }
    stack.dedup();
    if stack.last() == Some(doc) {
        stack.pop();
    }
}

fn remap_prompt(parts: &mut Value, before: &[Value], after: &[Value]) -> Option<()> {
    let count = parts.as_array()?.len();
    if array(parts).iter().any(|p| !p.is_string() && !["ref", "video", "audio", "text"].iter().any(|&key| p[key].is_u64())) {
        return None;
    }
    prompt::remap(parts, before, after);
    (array(parts).len() == count).then_some(())
}

fn same_specs(before: &Value, after: &Value) -> bool {
    let Some((old, next)) = before.as_object().zip(after.as_object()) else { return false };
    old.keys().chain(next.keys()).all(|k| matches!(k.as_str(), "prompt" | "outputs") || old.get(k) == next.get(k))
}

// 跨分辨率的并发修改只有在当前模型无需调整任何参数时才能合并
fn compatible_specs(old: &Value, mine: &Value, remote: &Value, inputs: &Value, models: &[Model]) -> bool {
    if same_specs(old, mine) || same_specs(old, remote) {
        return true;
    }
    let mut combined = mine.clone();
    if merge_cells(&mut old.clone(), &mut combined, remote, false, &[])
        || params::model(&combined, models).is_none_or(|m| m.id != combined["model"])
    {
        return false;
    }
    let mut checked = combined.clone();
    params::normalize(&mut checked, inputs, models);
    checked == combined
}

// 两边只增删文本连线时，主来源和原有输入的相对顺序不变。同一位置先放已保存的输入
fn merge_text_inputs(old: &[Value], mine: &[Value], next: &[Value]) -> Option<Vec<Value>> {
    const MAX_INPUTS: usize = 32;
    if old.is_empty() || [old, mine, next].iter().any(|list| list.len() > MAX_INPUTS || list.first() != old.first()) {
        return None;
    }
    let text = |link: &Value| link["role"] == "prompt" && link["index"] == 0;
    let mut retained = Vec::new();
    for link in old {
        let (local, remote) = (mine.contains(link), next.contains(link));
        if local && remote {
            retained.push(link);
        } else if !text(link) || (!local && !remote) {
            return None;
        }
    }
    let mut added = HashSet::new();
    let mut insertions = vec![Vec::new(); retained.len()];
    for links in [next, mine] {
        let mut position = 0;
        let mut slot = 0;
        for link in links {
            let id = link["node"].as_str().filter(|s| !s.is_empty())?;
            if let Some(i) = old.iter().position(|input| input["node"] == id) {
                if i < position || old[i] != *link {
                    return None;
                }
                position = i + 1;
                if retained.contains(&link) {
                    slot += 1;
                }
            } else {
                if !text(link) || !added.insert(id) {
                    return None;
                }
                insertions[slot - 1].push(link.clone());
            }
        }
    }
    let mut inputs = Vec::new();
    for (link, mut extra) in retained.into_iter().zip(insertions) {
        inputs.push(link.clone());
        inputs.append(&mut extra);
    }
    (inputs.len() <= MAX_INPUTS).then_some(inputs)
}

fn merge_text_wires(old: &Value, mine: &Value, remote: &Value) -> Option<(Value, Value)> {
    let inputs = merge_text_inputs(old["inputs"].as_array()?, mine["inputs"].as_array()?, remote["inputs"].as_array()?)?;
    let mapped = |state: &Value| {
        let mut draft = state["draft"].clone();
        if draft["resolution"] != old["draft"]["resolution"] || draft["subjects"] != old["draft"]["subjects"] {
            return None;
        }
        remap_prompt(&mut draft["prompt"], state["inputs"].as_array()?, &inputs)?;
        Some(draft)
    };
    let mut draft = mapped(mine)?;
    if merge_cells(&mut mapped(old)?, &mut draft, &mapped(remote)?, false, &[]) {
        return None;
    }
    Some((draft, Value::Array(inputs)))
}

// 一方只改提示词，另一方调整输入。两份提示词中的引用都必须能在新输入中找到原来源
fn merge_wires(old: &Value, mine: &Value, remote: &Value) -> Option<(Value, Value)> {
    let (text, wired) = match (mine["inputs"] == old["inputs"], remote["inputs"] == old["inputs"]) {
        (true, false) => (mine, remote),
        (false, true) => (remote, mine),
        (false, false) => return merge_text_wires(old, mine, remote),
        _ => return None,
    };
    let mut base = text["draft"].clone();
    let mut edited = std::mem::replace(&mut base["prompt"], old["draft"]["prompt"].clone());
    if base != old["draft"] {
        return merge_text_wires(old, mine, remote);
    }
    let before = old["inputs"].as_array()?;
    let after = wired["inputs"].as_array()?;
    if before.iter().any(|a| after.iter().any(|b| a["node"] == b["node"] && a["index"] == b["index"] && a["role"] != b["role"])) {
        return None;
    }
    remap_prompt(&mut base["prompt"], before, after)?;
    remap_prompt(&mut edited, before, after)?;
    let mut draft = wired["draft"].clone();
    if draft["prompt"] != base["prompt"] {
        return None;
    }
    draft["prompt"] = edited;
    Some((draft, wired["inputs"].clone()))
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

    pub(super) fn waiting(&self) -> bool {
        matches!(self.save_error, Some(SaveError::Rechecking | SaveError::Retrying))
    }

    pub(super) fn composing(&self, cx: &App) -> bool {
        self.name.read(cx).is_composing()
            || self.editor.read(cx).is_composing()
            || self.audio_input.read(cx).is_composing()
            || self.writing.as_ref().is_some_and(|writing| writing.composing(cx))
    }

    pub(super) fn combine(kind: &str, old: &mut Value, mine: &mut Value, remote: &Value, theirs: bool, models: &[Model]) -> bool {
        let mut conflict = false;
        for field in ["name", "text"] {
            conflict |= merge(&mut old[field], &mut mine[field], &remote[field], theirs);
        }
        if kind == "script" && old["script"] != remote["script"] {
            conflict |= merge_script(&mut old["script"], &mut mine["script"], &remote["script"], theirs, false);
        }
        if matches!(kind, "draft" | "generation") && (old["draft"] != remote["draft"] || old["inputs"] != remote["inputs"]) {
            let same_inputs = old["inputs"] == mine["inputs"] && old["inputs"] == remote["inputs"];
            let same = |k: &str| old["draft"][k] == mine["draft"][k] && old["draft"][k] == remote["draft"][k];
            let compatible = same("kind") && same("model") && [remote, &*old, &*mine].iter().all(|v| v["draft"]["prompt"].is_array());
            let visual = compatible
                && kind == "draft"
                && matches!(old["draft"]["kind"].as_str(), Some("image" | "video"))
                && [remote, &*old, &*mine].iter().all(|v| v["draft"]["audio"].is_null() && v["draft"]["videoEdit"].is_null());
            if same_inputs
                && visual
                && same("subjects")
                && (same("resolution") || compatible_specs(&old["draft"], &mine["draft"], &remote["draft"], &old["inputs"], models))
            {
                conflict |= merge_cells(&mut old["draft"], &mut mine["draft"], &remote["draft"], theirs, &[]);
            } else if same_inputs && compatible {
                conflict |= merge(&mut old["draft"]["prompt"], &mut mine["draft"]["prompt"], &remote["draft"]["prompt"], theirs);
                let mut next = remote["draft"].clone();
                next["prompt"] = Value::Null;
                let previous = old["draft"]["prompt"].take();
                let prompt = mine["draft"]["prompt"].take();
                conflict |= merge(&mut old["draft"], &mut mine["draft"], &next, theirs);
                old["draft"]["prompt"] = previous;
                mine["draft"]["prompt"] = prompt;
            } else if visual && let Some((draft, inputs)) = merge_wires(old, mine, remote) {
                old["draft"].clone_from(&remote["draft"]);
                old["inputs"].clone_from(&remote["inputs"]);
                mine["draft"] = draft;
                mine["inputs"] = inputs;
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
        store: &Entity<AppStore>,
        window: &mut Window,
        cx: &mut Context<Canvas>,
    ) {
        if !theirs && self.waiting() {
            return;
        }
        if !theirs {
            self.capture_text(cx);
        }
        if let Some(sent) = self.sent.take() {
            // 回执丢失时先合并队友改动的其他单元格或参数，再核对已提交的字段
            let mut merged = self.submitted(&sent);
            Self::combine(&self.kind, &mut self.base.clone(), &mut merged, remote, false, &store.read(cx).acct.models);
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
        let previous = sheet
            .filter(|s| s.matches(self) && self.base["script"] != remote["script"])
            .map(|s| (s, self.value["script"].clone(), self.base["script"].clone()));
        // 输入控件可能已经收到了按键，变更事件尚未写回编辑记录
        let typed = self.name.read(cx).value();
        let shown = if theirs { typed.as_ref() } else { rename::normalized(&typed) };
        let sync_name = theirs || shown == string(&self.value["name"]);
        let prefilled = self.showing_prefill(cx);
        let sync_prompt = theirs || prefilled || presets::same_content(&self.editor.read(cx).content(), &display_prompt(&self.value));
        if self.story_prefill.is_some()
            && (theirs
                || remote["text"] != self.base["text"]
                || (prefilled && (remote["inputs"] != self.base["inputs"] || remote["script"] != self.base["script"])))
        {
            self.story_prefill = None;
        }
        let sync_audio =
            theirs || self.audio_input.read(cx).value().as_ref() == string(&self.value["draft"]["audio"][audio_key(&self.value)]);
        let hints = hints::Hints::of(&self.value["draft"]["prompt"]);
        let conflict = Self::combine(&self.kind, &mut self.base, &mut self.value, remote, theirs, &store.read(cx).acct.models);
        // 队友写明的参数由队友一侧套用
        let latest = hints::Hints::of(&self.value["draft"]["prompt"]);
        if latest != hints {
            self.hints = latest;
        }
        if let Some((sheet, previous, baseline)) = previous {
            // 以队友的实际行序重放历史，撤销本地删除时才能还原队友在被删行后插入的分镜
            let versions = if conflict || theirs { (&previous, &self.value["script"]) } else { (&baseline, &self.base["script"]) };
            sheet.reconcile(&previous, &self.value["script"], versions);
        }
        self.save_error = if conflict {
            Some(SaveError::Conflict)
        } else if self.dirty() && self.save_error == Some(SaveError::Failed) && !theirs {
            Some(SaveError::Failed)
        } else {
            None
        };
        let name = string(&self.value["name"]);
        if sync_name && shown != name {
            self.name.update(cx, |s, cx| s.set_value(name.to_owned(), window, cx));
        }
        let prompt = display_prompt(&self.value);
        if sync_prompt && !(prefilled && self.story_prefill.is_some()) && !presets::same_content(&self.editor.read(cx).content(), &prompt) {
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
        if !self.waiting() {
            self.save_error = (self.dirty() || self.sent.is_some()).then_some(if retry { SaveError::Retrying } else { SaveError::Failed });
        }
    }
}

impl Inspector {
    fn retry_cooldown(&self) -> Duration {
        self.retry_limit.map_or(Duration::ZERO, |(start, delay)| delay.saturating_sub(start.elapsed()))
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
            edit.retrying_text = false;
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
        // 冲突响应会立即触发画布重读，按最新内容核对后再续存
        if let Some((id, _)) = sent
            && matches!(error, shotpoet_core::api::Error::Status { status: 409, .. })
        {
            if let Some(edit) = self.inspector.active.iter_mut().chain(&mut self.inspector.held).find(|e| e.editor.entity_id() == id) {
                edit.save_error = Some(SaveError::Rechecking);
            }
            return false;
        }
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
        let remaining = self.inspector.retry_cooldown();
        if matches!(error, shotpoet_core::api::Error::RateLimited { .. }) && delay > remaining {
            self.inspector.retry_limit = Some((std::time::Instant::now(), delay));
        }
        self.inspector.failures = self.inspector.failures.saturating_add(1);
        self.inspector.retry = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay.max(remaining)).await;
            let _ = this.update(cx, |this, cx| {
                this.inspector.retry = None;
                this.inspector.retry_limit = None;
                if this.pending_history.is_some()
                    || this.inspector.active.iter().chain(&this.inspector.held).any(|e| e.save_error == Some(SaveError::Retrying))
                {
                    this.load(true, cx);
                }
            });
        }));
        true
    }

    // 重连和手动重试都先读取完整画布，服务端指定的限流时间内保留定时器
    pub(in crate::canvas) fn wake_inspector_retry(&mut self) -> bool {
        if self.read_only || self.inspector.retry.is_none() || !self.inspector.retry_cooldown().is_zero() {
            return false;
        }
        self.inspector.retry = None;
        self.inspector.retry_limit = None;
        self.full_pending = true;
        self.refresh_pending = true;
        true
    }

    // 文本尚未写入时，本次撤销、重做或删除只催促保存，不把原操作排到重试之后
    pub(in crate::canvas) fn retry_pending_text(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.inspector.active.iter().chain(&self.inspector.held).any(|edit| {
            edit.retrying_text
                || (edit.save_error == Some(SaveError::Retrying)
                    && (edit.value["text"] != edit.base["text"] || edit.sent.as_ref().is_some_and(|patch| patch["text"].is_string())))
        }) {
            return false;
        }
        if self.wake_inspector_retry() || self.failed {
            self.catch_up(cx);
        }
        toast::show(cx, t("canvasInspector.retrying"), false);
        cx.notify();
        true
    }

    /// 重试前先读取画布，核对版本并合并队友的修改。只重试带有期望值的节点编辑
    pub(in crate::canvas) fn resume_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only
            || self.failed
            || self.busy
            || self.loading
            || self.refresh_pending
            || self.inspector.retry.is_some()
            || self.close_guard.confirming(cx)
        {
            return;
        }
        let inspector = &mut self.inspector;
        let mut pending = vec![];
        for edit in inspector.active.iter_mut().chain(&mut inspector.held) {
            if !edit.waiting()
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
            // 服务端拒绝了写入且内容未变，重复发送同一组期望值仍会失败
            if edit.save_error == Some(SaveError::Rechecking) && edit.dirty() && latest == edit.base {
                edit.save_error = Some(SaveError::Failed);
                continue;
            }
            let retrying = edit.save_error == Some(SaveError::Retrying);
            edit.save_error = None;
            edit.reconcile(&latest, false, sheet, &self.store, window, cx);
            if edit.save_error.is_none() && edit.dirty() && !edit.broken() {
                edit.retrying_text = retrying && edit.value["text"] != edit.base["text"];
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
                edit.reconcile(&latest, true, None, &self.store, window, cx);
                self.focus.focus(window, cx);
            } else {
                self.inspector.active = None;
                self.inspector.sheet = None;
            }
        } else {
            edit.reconcile(&latest, !mine, self.inspector.sheet.as_mut(), &self.store, window, cx);
            edit.base = latest;
            edit.save_error = None;
            self.flush_inspector(cx);
        }
        cx.notify();
    }
}
