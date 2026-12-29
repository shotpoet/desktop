//! 导演台以已保存的场景为基准，合并本地编辑和团队更新

use super::*;

fn empty(field: &str, value: &Value) -> bool {
    match field {
        "pose" => value.as_object().is_some_and(|v| v.is_empty()),
        "steps" => value.as_array().is_some_and(Vec::is_empty),
        _ => false,
    }
}

pub(super) fn same_fields(a: &Value, b: &Value, fields: &[&str]) -> bool {
    fields.iter().all(|&field| match (a.get(field), b.get(field)) {
        (Some(left), Some(right)) => same(left, right),
        (Some(value), None) | (None, Some(value)) => empty(field, value),
        (None, None) => true,
    })
}

// 场景协议可省略空姿态与动作，坐标可序列化为整数或小数
pub(super) fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same(p, q)),
        (Value::Object(x), Value::Object(y)) => {
            x.iter().all(|(k, v)| y.get(k).map_or_else(|| empty(k, v), |w| same(v, w)))
                && y.iter().all(|(k, v)| x.contains_key(k) || empty(k, v))
        }
        _ => a == b,
    }
}

pub(super) fn by_id<'a>(list: &'a Value, id: &Value) -> &'a Value {
    array(list).iter().find(|v| v["id"] == *id).unwrap_or(&Value::Null)
}

fn combine(field: &str, base: &Value, local: &Value, remote: &Value) -> Option<Value> {
    if same(local, base) || same(local, remote) {
        return Some(remote.clone());
    }
    if same(remote, base) {
        return Some(local.clone());
    }
    match field {
        "items" | "cameras" => {
            let mut list = Vec::new();
            for entry in array(remote).iter().chain(array(local).iter().filter(|v| by_id(remote, &v["id"]).is_null())) {
                let id = &entry["id"];
                let next = combine("entry", by_id(base, id), by_id(local, id), by_id(remote, id))?;
                if !next.is_null() {
                    list.push(next);
                }
            }
            Some(Value::Array(list))
        }
        "steps" | "keys" => {
            // 步骤和关键帧没有独立标识，两端同时改动且长度不同时保留冲突
            let n = array(base).len();
            if array(local).len() != n || array(remote).len() != n {
                return None;
            }
            (0..n).map(|i| combine("entry", &base[i], &local[i], &remote[i])).collect::<Option<Vec<_>>>().map(Value::Array)
        }
        "position" | "rotation" | "scale" | "target" | "joint" => {
            if [base, local, remote].iter().any(|v| array(v).len() != 3 || !array(v).iter().all(Value::is_number)) {
                return None;
            }
            (0..3).map(|i| combine("axis", &base[i], &local[i], &remote[i])).collect::<Option<Vec<_>>>().map(Value::Array)
        }
        name if scene::JOINTS.contains(&name) => {
            // 未指定的关节角度为零，撤销第一次调整时也要保留队友修改的轴
            let zero = json!([0, 0, 0]);
            let [a, b, c] = [base, local, remote].map(|v| if v.is_null() { &zero } else { v });
            combine("joint", a, b, c)
        }
        "entry" if !(base.is_object() && local.is_object() && remote.is_object()) => None,
        "scene" | "entry" | "pose" => {
            let mut result = json!({});
            let mut seen = HashSet::new();
            for key in [base, local, remote].into_iter().filter_map(Value::as_object).flat_map(|obj| obj.keys()) {
                if !seen.insert(key) {
                    continue;
                }
                let value = combine(key, &base[key], &local[key], &remote[key])?;
                if !value.is_null() && !empty(key, &value) {
                    result[key] = value;
                }
            }
            Some(result)
        }
        _ => None,
    }
}

fn scene(base: &Value, local: &Value, remote: &Value) -> Option<Value> {
    let value = combine("scene", base, local, remote)?;
    let items = array(&value["items"]);
    let cameras = array(&value["cameras"]);
    let mut ids = HashSet::new();
    if items.len() > 60 || cameras.len() > 12 || !cameras.iter().any(|c| c["id"] == value["active"]) {
        return None;
    }
    for entry in items.iter().chain(cameras) {
        if !ids.insert(entry["id"].as_str()?) {
            return None;
        }
    }
    Some(value)
}

fn history(stack: &mut Vec<Value>, base: &Value, remote: &Value) {
    for i in (0..stack.len()).rev() {
        let Some(next) = scene(base, &stack[i], remote) else {
            stack.drain(..=i);
            break;
        };
        stack[i] = next;
    }
}

impl Studio {
    pub(super) fn replace_scene(&mut self, next: Value) -> Value {
        self.last_number = None;
        let editing = self.editing_number();
        if let Some(i) = self.item {
            let selected = &self.scene["items"][i];
            self.item = array(&next["items"]).iter().position(|v| v["id"] == selected["id"]);
            if let Some(index) = self.item {
                let steps = array(&next["items"][index]["steps"]);
                if self.action > 0 && steps.len() != array(&selected["steps"]).len() {
                    let current = motion::step(selected, self.action);
                    self.action = steps.iter().position(|step| same(step, current)).map_or(self.action.min(steps.len()), |n| n + 1);
                }
            } else {
                self.mode = Mode::Translate;
            }
        }
        if self.scene["active"] != next["active"] {
            self.shot = 0;
        } else {
            // 关键帧没有独立标识，增删时优先保留内容相同且最近的帧
            let keys = array(&active(&next)["keys"]);
            if keys.len() != array(&active(&self.scene)["keys"]).len()
                && let Some(i) = (0..keys.len()).filter(|&i| same(&keys[i], self.current())).min_by_key(|i| i.abs_diff(self.shot))
            {
                self.shot = i;
            }
        }
        let old = std::mem::replace(&mut self.scene, next);
        let current = self.item.map(|i| &self.scene["items"][i]).unwrap_or_else(|| active(&self.scene));
        let entries = if self.item.is_some() { &old["items"] } else { &old["cameras"] };
        if by_id(entries, &current["id"])["name"] != current["name"] {
            self.naming = None;
        }
        self.normalize();
        if self.editing_number() != editing || editing.is_none() {
            self.number = None;
        }
        old
    }

    pub(super) fn sync(&mut self, remote: Value, read_only: bool) {
        let submitted = self.submitted.take();
        let next = if read_only {
            let mut updated = remote.clone();
            if self.scene["active"] != self.original["active"] && !by_id(&remote["cameras"], &self.scene["active"]).is_null() {
                updated["active"] = self.scene["active"].clone();
            }
            updated
        } else {
            // 回执中断后，提交的改动全部包含在团队场景中时，按保存成功处理
            // 再以已提交版本为基准，合并等待期间的本地撤销和队友的后续修改
            if let Some(sent) = submitted {
                if same(&sent, &remote) {
                    self.saved(remote);
                    return;
                }
                if scene(&self.original, &sent, &remote).is_some_and(|merged| same(&merged, &remote)) {
                    self.saved(sent);
                }
            }
            let Some(merged) = scene(&self.original, &self.scene, &remote) else {
                self.issue = Some(Issue::Conflict);
                self.finish = None;
                return;
            };
            history(&mut self.before, &self.original, &remote);
            history(&mut self.after, &self.original, &remote);
            merged
        };
        self.original = remote;
        self.issue = None;
        self.replace_scene(next);
    }
}
