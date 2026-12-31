//! 新节点按客户端生成的标识确认，协作续写按服务端创建顺序避让

use super::*;
use shotpoet_core::api::Client;
use tokio::time::timeout;

fn same_position(node: &Value, input: &Value) -> bool {
    node["frame"].as_str().unwrap_or_default() == input["frame"].as_str().unwrap_or_default()
        && ["x", "y"].iter().all(|&axis| node[axis].as_f64() == input[axis].as_f64())
}

fn created<'a>(delta: &'a Delta, input: &Value) -> Option<&'a Value> {
    let mut matches = delta.content.nodes.iter().filter(|node| key(node) == key(input));
    let node = matches.next()?;
    (matches.next().is_none()
        && !delta.removed.iter().any(|id| id == key(input))
        && inspector::Launch::same_content(input, node)
        && same_position(input, node))
    .then_some(node)
}

fn avoid_overlap(mut nodes: Vec<Value>, delta: Delta, id: &str) -> Option<Value> {
    if delta.mode != "free" {
        return None;
    }
    // 快照中保持不变的节点都先于本次创建，增量中的节点已按创建顺序排列
    let updated: HashSet<_> = delta.content.nodes.iter().map(key).chain(delta.removed.iter().map(String::as_str)).collect();
    nodes.retain(|n| !updated.contains(key(n)));
    nodes.extend(delta.content.nodes);
    if nodes.len() != delta.total {
        return None;
    }
    let index = nodes.iter().position(|n| key(n) == id)?;
    let node = &nodes[index];
    let parent = layout::parent(node)?;
    if !layout::positioned(node) || !node["frame"].as_str().unwrap_or_default().is_empty() {
        return None;
    }
    let mut earlier = nodes[..index].iter().filter(|n| n["kind"] == "draft" && layout::parent(n) == Some(parent) && same_position(n, node));
    let first = earlier.next()?;
    let mut sizes = layout::NodeSizes::new(&nodes);
    let mut occupied: Vec<_> = nodes.iter().filter(|n| key(n) != id && layout::positioned(n)).map(|n| sizes.rect(n)).collect();
    occupied.extend(delta.content.frames.iter().map(manage::frames::bounds));
    // 同时续写的成员超过两人时，给先创建但还没移开的分支留出位置
    for sibling in earlier {
        occupied.push(layout::free_spot(sizes.rect(sibling), occupied.iter().copied()));
    }
    let spot = layout::free_spot(sizes.rect(node), occupied.into_iter());
    let origin = json!({"x":node["x"],"y":node["y"]});
    Some(json!({"layoutVersion": LAYOUT_VERSION, "nodes":[
        {"key":id, "x":spot.x, "y":spot.y, "expectFrame":"", "expectPosition":origin,
         "expect":{"draft":node["draft"], "inputs":node["inputs"]}, "expectBypass":node["bypass"] == true},
        {"key":key(first), "expectFrame":"", "expectPosition":origin}
    ]}))
}

impl Command {
    pub(super) async fn send(&self, client: &Client, id: &str, body: &Value) -> Result<(u16, Value), Error> {
        if self.placing_cut() || self.new_node().is_some() {
            client.canvas_create(id, &self.path, body).await
        } else {
            client.canvas_write(id, self.method.clone(), &self.path, body).await
        }
    }

    /// 回执丢失后能按标识核对的新节点
    fn new_node(&self) -> Option<&Value> {
        if self.method != Method::POST {
            return None;
        }
        let batch = self.path.ends_with("/nodes/batch")
            && matches!(
                self.guard.as_deref(),
                Some(Guard::Placement { placement: Placement::Append | Placement::First | Placement::Version(_), .. })
            );
        if !batch && !self.path.ends_with("/nodes") {
            return None;
        }
        let input = if batch { &self.body["nodes"][0] } else { &self.body };
        (!key(input).is_empty() && matches!(input["kind"].as_str(), Some("draft" | "text" | "script"))).then_some(input)
    }

    pub(super) async fn confirm_creation(
        &self,
        client: &Client,
        id: &str,
        board: &str,
        since: i64,
        occupied: Option<Vec<Value>>,
        result: &mut Result<(u16, Value), Error>,
    ) {
        let lost = matches!(result, Err(Error::Network(_) | Error::Status { status: 408 | 500..=599, .. }));
        if !lost && (occupied.is_none() || !matches!(result, Ok((201, _)))) {
            return;
        }
        // 剪辑节点由方案唯一确定。同伴也可能同时放置，回执不明时只定位
        if lost && self.placing_cut() {
            if let Some(edit) = self.path.strip_prefix("/api/canvas/edits/").and_then(|s| s.strip_suffix("/node"))
                && let Ok(Ok(delta)) = timeout(Duration::from_secs(6), client.canvas_delta(id, board, since)).await
                && delta.content.at >= since
                && editable(client, &delta.content)
                && let Some(node) = delta.content.nodes.iter().find(|n| n["cut"]["edit"] == edit)
                && !delta.removed.iter().any(|id| id == key(node))
            {
                *result = Ok((200, node.clone()));
            }
            return;
        }
        let Some(input) = self.new_node() else { return };
        let limit = Duration::from_secs(if lost { 6 } else { 2 });
        let Ok(Ok(delta)) = timeout(limit, client.canvas_delta(id, board, since)).await else { return };
        if delta.content.at < since || !editable(client, &delta.content) {
            return;
        }
        let Some(node) = created(&delta, input) else { return };
        if lost {
            *result = Ok((201, if self.path.ends_with("/batch") { json!({"nodes":[node]}) } else { node.clone() }));
        }
        let Some(patch) = occupied.and_then(|known| avoid_overlap(known, delta, key(input))) else { return };
        let Ok((_, reply)) = result else { return };
        let moved = &patch["nodes"][0];
        if key(reply) != key(moved) {
            return;
        }
        let save = client.canvas_write(id, Method::PATCH, &self.path, &patch).await;
        if let Err(err) = save {
            if !matches!(err, Error::Network(_) | Error::Status { status: 408 | 500..=599, .. }) {
                return;
            }
            let Ok(Ok(after)) = timeout(limit, client.canvas_delta(id, board, since)).await else { return };
            let mut expected = input.clone();
            expected["x"] = moved["x"].clone();
            expected["y"] = moved["y"].clone();
            if after.content.at < since || !editable(client, &after.content) || created(&after, &expected).is_none() {
                return;
            }
        }
        // 创建和自动避让共用一条撤销记录
        reply["x"] = moved["x"].clone();
        reply["y"] = moved["y"].clone();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(path: &str, body: Value) -> Command {
        Command::new(Method::POST, format!("/api/canvas/boards/board/{path}"), body)
    }

    #[::core::prelude::v1::test]
    fn only_verifiable_creations_share_the_edit_time_limit() {
        let draft = json!({"key":"n1", "kind":"draft"});
        let placed = |placement| Guard::Placement { frames: Vec::new(), auto: false, source: None, inputs: None, placement };
        let batch = || post("nodes/batch", json!({"nodes":[draft]}));
        assert!(post("nodes", draft.clone()).new_node().is_some());
        assert!(batch().guarded(placed(Placement::Append)).new_node().is_some());

        assert!(batch().guarded(placed(Placement::Import)).new_node().is_none());
        assert!(batch().new_node().is_none());
        assert!(post("nodes", json!({"kind":"draft"})).new_node().is_none());
        assert!(post("nodes", json!({"key":"n1", "kind":"generation"})).new_node().is_none());
        for path in ["/api/generations", "/api/canvas/nodes/n1/launch", "/api/canvas/nodes/n1/breakdown", "/api/canvas/nodes/n1/motion"] {
            assert!(Command::new(Method::POST, path.to_owned(), draft.clone()).new_node().is_none());
        }
    }
}
