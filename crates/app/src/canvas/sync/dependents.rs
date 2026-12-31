//! 写入失败后，只取消以它为前提的排队写入，其余按原顺序继续

use super::*;

/// 失败和随之取消的写入涉及的对象
#[derive(Default)]
struct Failure {
    /// 没有建立的节点和画框
    missing: HashSet<String>,
    /// 内容没有更新的节点
    stale: HashSet<String>,
    /// 落点没有保存的节点
    moved: HashSet<String>,
    /// 位置和尺寸没有保存的画框
    frames: HashSet<String>,
    /// 内容没有保存的编辑
    edits: HashSet<EntityId>,
}

fn mentions(value: &Value, ids: &HashSet<String>) -> bool {
    match value {
        Value::String(text) => ids.contains(text),
        Value::Array(items) => items.iter().any(|item| mentions(item, ids)),
        Value::Object(fields) => fields.iter().any(|(name, item)| ids.contains(name) || mentions(item, ids)),
        _ => false,
    }
}

impl Command {
    fn created(&self) -> impl Iterator<Item = &str> {
        let body = (self.method == Method::POST).then_some(&self.body);
        body.into_iter()
            .flat_map(|body| std::iter::once(body).chain(array(&body["nodes"])).chain(array(&body["frames"])))
            .map(key)
            .filter(|id| !id.is_empty())
    }

    fn rewritten(&self) -> impl Iterator<Item = &str> {
        let content = ["text", "script", "draft", "inputs", "bypass"];
        let patches = if self.method == Method::PATCH { array(&self.body["nodes"]) } else { &[] };
        let target = if self.method == Method::POST { None } else { self.path.strip_prefix("/api/canvas/nodes/") };
        patches
            .iter()
            .filter(move |patch| content.iter().any(|&field| patch.get(field).is_some()))
            .map(key)
            .chain(target.and_then(|rest| rest.split('/').next()))
    }
}

impl Failure {
    fn add(&mut self, command: &Command, direction: Direction) {
        self.missing.extend(command.created().map(str::to_owned));
        self.stale.extend(command.rewritten().map(str::to_owned));
        // 对齐与整理的请求中，未移动的节点只作参照
        let moves = command.moves().iter().filter(|node| command.arrangement.is_none() || layout::positioned(node));
        self.moved.extend(moves.map(|node| key(node).to_owned()));
        self.frames.extend(command.moved_frames().map(str::to_owned));
        if let Direction::Inspector(id) = direction {
            self.edits.insert(id);
        }
    }

    fn blocks(&self, command: &Command, direction: Direction) -> bool {
        matches!(direction, Direction::Inspector(id) if self.edits.contains(&id))
            || command.moves().iter().any(|node| self.moved.contains(key(node)))
            || (command.move_attempt.is_some() && array(&command.body["frames"]).iter().any(|frame| self.frames.contains(key(frame))))
            || matches!(command.guard.as_deref(), Some(Guard::Launch(review)) if self.stale.iter().any(|id| review.includes(id)))
            || (!self.missing.is_empty()
                && (command.path.split('/').any(|part| self.missing.contains(part)) || mentions(&command.body, &self.missing)))
    }
}

/// 从队列中取出依赖这次失败的写入，按提交顺序返回
pub(super) fn take(writes: &mut VecDeque<Queued>, command: &Command, direction: Direction) -> Vec<(Command, Direction)> {
    let mut failure = Failure::default();
    failure.add(command, direction);
    let mut dropped = vec![];
    for entry in std::mem::take(writes) {
        match entry {
            Queued::Write(pending, origin) if failure.blocks(&pending, origin) => {
                failure.add(&pending, origin);
                dropped.push((pending, origin));
            }
            entry => writes.push_back(entry),
        }
    }
    dropped
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn command(method: Method, path: &str, body: Value) -> Command {
        Command::new(method, format!("/api/canvas/{path}"), body)
    }

    fn moving(id: &str) -> Command {
        let mut command = command(Method::PATCH, "boards/b/nodes", json!({"nodes":[{"key":id,"x":1,"y":2}],"frames":[]}));
        command.move_attempt = Some(0);
        command
    }

    fn text(id: &str) -> Command {
        command(Method::PATCH, "boards/b/nodes", json!({"nodes":[{"key":id,"text":"new","expectText":"old"}]}))
    }

    fn split(failed: Command, direction: Direction, queued: Vec<(Command, Direction)>) -> (Vec<usize>, Vec<usize>) {
        let mut writes = VecDeque::new();
        for (index, (mut command, direction)) in queued.into_iter().enumerate() {
            command.body["test"] = json!(index);
            writes.push_back(Queued::Write(command, direction));
        }
        let index = |command: &Command| command.body["test"].as_u64().unwrap() as usize;
        let dropped = take(&mut writes, &failed, direction).iter().map(|(command, _)| index(command)).collect();
        (dropped, writes.iter().filter_map(Queued::command).map(index).collect())
    }

    #[test]
    fn failed_creation_only_drops_writes_that_use_the_new_node() {
        let normal = Direction::Normal;
        let failed = command(Method::POST, "boards/b/nodes", json!({"key":"new","kind":"text"}));
        let queued = vec![
            (command(Method::POST, "nodes/new/describe", json!({})), normal),
            (command(Method::POST, "boards/b/nodes", json!({"key":"next","inputs":[{"node":"new"}]})), normal),
            (command(Method::POST, "boards/b/nodes", json!({"key":"other","inputs":[{"node":"old"}]})), normal),
            (moving("old"), normal),
            (command(Method::PUT, "boards/b/layout", json!({"positions":{"next":[0,0]}})), normal),
            (command(Method::PATCH, "boards/b/nodes", json!({"nodes":[{"key":"old","name":"a new name"}]})), normal),
        ];
        assert_eq!(split(failed, normal, queued), (vec![0, 1, 4], vec![2, 3, 5]));
    }

    #[test]
    fn failed_text_keeps_other_editors_and_moves() {
        let (first, second) = (Direction::Inspector(EntityId::from(1)), Direction::Inspector(EntityId::from(2)));
        let queued = vec![
            (text("b"), second),
            (moving("a"), Direction::Normal),
            (text("a"), first),
            (command(Method::POST, "boards/b/nodes", json!({"key":"new","kind":"draft"})), Direction::Normal),
        ];
        assert_eq!(split(text("a"), first, queued), (vec![2], vec![0, 1, 3]));
    }

    #[test]
    fn failed_move_drops_later_moves_of_the_same_node() {
        let normal = Direction::Normal;
        let queued = vec![(moving("a"), normal), (moving("b"), normal), (text("a"), Direction::Inspector(EntityId::from(1)))];
        assert_eq!(split(moving("a"), normal, queued), (vec![0], vec![1, 2]));
    }
}
