//! 模型写入的结果记为一次撤销。节点有旧版本时在两个版本间切换，否则恢复原来的文字

use super::*;

#[derive(Clone, PartialEq, Debug)]
struct Version {
    key: String,
    content: Value,
}

/// 切换前核对节点仍是切换前的内容，之后的改动不随版本切走
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Written {
    node: String,
    from: Version,
    to: Version,
}

fn content(node: &Value) -> Value {
    json!([node["text"].as_str().unwrap_or_default(), node["script"]])
}

impl Written {
    pub(super) fn command(self) -> Command {
        let path = format!("/api/canvas/nodes/{}/version", self.node);
        Command::new(Method::PUT, path, json!({"generation":self.to.key})).guarded(Guard::Written(self))
    }

    pub(super) fn reversed(&self) -> Self {
        Self { node: self.node.clone(), from: self.to.clone(), to: self.from.clone() }
    }

    pub(super) fn matches(&self, nodes: &[Value]) -> bool {
        nodes.iter().any(|node| key(node) == self.node && content(node) == self.from.content)
    }

    pub(super) fn queued(&self, canvas: &Canvas) -> bool {
        canvas.in_run(&self.node)
    }

    /// 回执丢失后按内容确认已经切换的版本
    pub(super) fn confirmed(&self, nodes: &[Value]) -> Option<Value> {
        let node = nodes.iter().find(|node| key(node) == self.node)?;
        (node["output"] == self.to.key && content(node) == self.to.content).then(|| json!({"node":node,"changed":[]}))
    }
}

/// 撤销模型写入的命令。首次拆解的脚本没有旧版本，不记录
pub(super) fn undo(before: &Value, after: &Value, endpoint: String) -> Option<Command> {
    let output = after["output"].as_str()?;
    let previous = before["output"].as_str().or_else(|| {
        let versions = array(&after["versions"]);
        let index = versions.iter().position(|version| version == output)?;
        versions[..index].last()?.as_str()
    });
    if let Some(previous) = previous {
        let version = |key: &str, node: &Value| Version { key: key.to_owned(), content: content(node) };
        return Some(Written { node: key(after).to_owned(), from: version(output, after), to: version(previous, before) }.command());
    }
    if after["kind"] != "text" {
        return None;
    }
    let patch = json!({"key":key(after),"text":before["text"].as_str().unwrap_or_default(),"expectText":after["text"]});
    Some(Command::new(Method::PATCH, endpoint, json!({"nodes":[patch],"layoutVersion":LAYOUT_VERSION})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    const NODES: &str = "/api/canvas/boards/b/nodes";

    #[test]
    fn undo_and_redo_switch_between_the_two_versions() {
        let before = json!({"key":"a","kind":"text","text":"old","output":"v1"});
        let after = json!({"key":"a","kind":"text","text":"new","output":"v2","versions":["v1","v2"]});
        let command = undo(&before, &after, NODES.into()).unwrap();
        assert_eq!((command.method.clone(), command.path.as_str()), (Method::PUT, "/api/canvas/nodes/a/version"));
        assert_eq!(command.body, json!({"generation":"v1"}));
        let Some(Guard::Written(written)) = command.guard.as_deref() else { panic!("missing guard") };
        assert!(written.matches(std::slice::from_ref(&after)));
        // 队友改过文字或移出节点后不能切换
        let edited = json!({"key":"a","kind":"text","text":"new and edited","output":"v2"});
        assert!(!written.matches(&[edited]) && !written.matches(&[]));

        let redo = written.reversed().command();
        assert_eq!(redo.body, json!({"generation":"v2"}));
        let Some(Guard::Written(written)) = redo.guard.as_deref() else { panic!("missing guard") };
        assert!(written.matches(&[before]) && written.confirmed(std::slice::from_ref(&after)).is_some());
    }

    #[test]
    fn first_result_restores_text_but_not_scripts() {
        let empty = json!({"key":"a","kind":"text"});
        let after = json!({"key":"a","kind":"text","text":"prompt","output":"v1","versions":[]});
        let command = undo(&empty, &after, NODES.into()).unwrap();
        assert_eq!((command.method, command.path.as_str()), (Method::PATCH, NODES));
        assert_eq!(command.body["nodes"][0], json!({"key":"a","text":"","expectText":"prompt"}));

        let script = json!({"key":"a","kind":"script","text":"story","script":{"shots":[]},"output":"v1"});
        assert!(undo(&json!({"key":"a","kind":"script","text":"story"}), &script, NODES.into()).is_none());
        let again = json!({"key":"a","kind":"script","text":"story","script":{"shots":[1]},"output":"v2","versions":["v1","v2"]});
        assert_eq!(undo(&script, &again, NODES.into()).unwrap().body, json!({"generation":"v1"}));
    }
}
