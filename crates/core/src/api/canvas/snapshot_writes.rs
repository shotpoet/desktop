//! 快照画布逐个写入节点。整批先校验，任一请求失败时由画布重读快照

use super::{Client, Error, LAYOUT_VERSION, Method, Value};
use serde_json::{Map, json};
use std::collections::{HashMap, HashSet};

fn invalid() -> Error {
    Error::Server("Invalid request".into())
}

fn unsupported() -> Error {
    Error::Server("Unsupported node type".into())
}

fn safe_key(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn key(value: &Value) -> Result<&str, Error> {
    value.as_str().filter(|s| safe_key(s)).ok_or_else(invalid)
}

fn nodes(body: &Value) -> Result<&[Value], Error> {
    if let Some(frames) = body.get("frames")
        && !frames.as_array().is_some_and(Vec::is_empty)
    {
        return Err(unsupported());
    }
    let items = body["nodes"].as_array().filter(|items| !items.is_empty()).ok_or_else(invalid)?;
    let mut keys = HashSet::new();
    for item in items {
        let id = key(&item["key"])?;
        if !keys.insert(id) {
            return Err(invalid());
        }
        if let Some(draft) = item.get("draft")
            && (!matches!(draft["kind"].as_str(), Some("image" | "video")) || !draft["videoEdit"].is_null() || !draft["audio"].is_null())
        {
            return Err(unsupported());
        }
        if let Some(inputs) = item.get("inputs") {
            for input in inputs.as_array().ok_or_else(invalid)? {
                if key(&input["node"])? == id {
                    return Err(invalid());
                }
                if !matches!(input["role"].as_str(), Some("ref" | "start" | "end" | "video" | "audio")) {
                    return Err(unsupported());
                }
            }
        }
    }
    Ok(items)
}

fn matches_fields(node: &Value, expected: &Value) -> bool {
    expected.as_object().is_none_or(|fields| {
        fields.iter().all(|(field, value)| {
            let current = &node[field];
            match field.as_str() {
                "name" => current.as_str().unwrap_or_default() == value.as_str().unwrap_or_default(),
                "inputs" => {
                    current.as_array().map(Vec::as_slice).unwrap_or_default() == value.as_array().map(Vec::as_slice).unwrap_or_default()
                }
                "x" | "y" => current.as_f64() == value.as_f64(),
                _ => current == value,
            }
        })
    })
}

// 单节点接口不校验版本。提交前用同一次读取核对编辑起点及删除范围
fn unchanged(board: &Value, route: &str, body: &Value) -> bool {
    let records: HashMap<_, _> = board["nodes"].as_array().into_iter().flatten().filter_map(|n| Some((n["key"].as_str()?, n))).collect();
    match route {
        "nodes" => body["nodes"].as_array().is_some_and(|items| {
            items.iter().all(|patch| {
                let Some(node) = records.get(patch["key"].as_str().unwrap_or_default()) else { return false };
                matches_fields(node, &patch["expect"])
                    && matches_fields(node, &patch["expectPosition"])
                    && patch
                        .get("expectName")
                        .is_none_or(|name| node["name"].as_str().unwrap_or_default() == name.as_str().unwrap_or_default())
            })
        }),
        "layout" => {
            body.get("expectMode").is_none_or(|mode| board["board"]["mode"] == *mode)
                && body["expectPositions"].as_object().is_none_or(|items| {
                    records.values().filter(|n| n["x"].is_number() && n["y"].is_number()).count() == items.len()
                        && items.iter().all(|(id, position)| {
                            records.get(id.as_str()).is_some_and(|node| {
                                node["x"].as_f64() == position[0].as_f64() && node["y"].as_f64() == position[1].as_f64()
                            })
                        })
                })
        }
        "removals" => {
            let Some(expected) = body["expect"]["nodes"].as_object() else { return true };
            body["expect"]["links"].as_object().is_none_or(|links| links.keys().all(|id| records.contains_key(id.as_str())))
                && expected.iter().all(|(id, fields)| records.get(id.as_str()).is_some_and(|node| matches_fields(node, fields)))
                && records.iter().filter(|(id, _)| !expected.contains_key(**id)).all(|(id, node)| {
                    let links: Vec<_> = node["inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|link| link["node"].as_str().is_some_and(|key| expected.contains_key(key)))
                        .collect();
                    links.into_iter().eq(body["expect"]["links"][*id].as_array().into_iter().flatten())
                })
        }
        _ => true,
    }
}

impl Client {
    pub async fn snapshot_write(&self, client: &str, slug: &str, method: Method, path: &str, body: &Value) -> Result<(u16, Value), Error> {
        let Some((board, route)) = path.strip_prefix("/api/canvas/boards/").and_then(|path| path.split_once('/')) else {
            return self.canvas_write(client, method, path, body).await;
        };
        if !safe_key(board) {
            return Err(invalid());
        }
        if (route == "nodes" && method == Method::PATCH)
            || body.get("expectMode").is_some()
            || body.get("expectPositions").is_some()
            || (route == "removals" && body["expect"].is_object())
        {
            let slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
            let current: Value = self.get(&format!("/api/canvas/projects/{slug}")).await?;
            if current["board"]["key"] != board || !unchanged(&current, route, body) {
                return Err(Error::Status { status: 409, message: String::new() });
            }
        }
        match (&method, route) {
            (&Method::PATCH, "nodes") => self.snapshot_patch(client, board, body).await,
            (&Method::POST, "nodes/batch") => self.snapshot_add(client, board, body).await,
            (&Method::POST, "removals") => self.snapshot_remove(client, body).await,
            _ => self.canvas_write(client, method, path, body).await,
        }
    }

    async fn snapshot_patch(&self, client: &str, board: &str, body: &Value) -> Result<(u16, Value), Error> {
        let items = nodes(body)?;
        let version = body["layoutVersion"].as_u64().unwrap_or(u64::from(LAYOUT_VERSION));
        let mut positions = Map::new();
        let mut patches = Vec::new();
        for item in items {
            let id = key(&item["key"])?;
            let mut patch = Map::new();
            for (field, value) in item.as_object().ok_or_else(invalid)? {
                match field.as_str() {
                    "key" | "expect" | "expectName" | "expectPosition" => continue,
                    "name" | "order" | "chosen" | "draft" | "inputs" | "x" | "y" if !value.is_null() => {
                        patch.insert(field.clone(), value.clone());
                    }
                    _ => return Err(unsupported()),
                }
            }
            if patch.is_empty() {
                return Err(invalid());
            }
            if patch.contains_key("x") || patch.contains_key("y") {
                if !item["x"].is_number() || !item["y"].is_number() {
                    return Err(invalid());
                }
                if patch.len() == 2 {
                    positions.insert(id.to_owned(), json!([item["x"], item["y"]]));
                    continue;
                }
                patch.insert("layoutVersion".into(), json!(version));
            }
            patches.push((id, Value::Object(patch)));
        }

        let mut updated = Vec::new();
        for (id, patch) in patches {
            let path = format!("/api/canvas/nodes/{id}");
            let (code, node) = self.canvas_write(client, Method::PATCH, &path, &patch).await?;
            if code != 200 || node["key"] != id || !node["kind"].is_string() {
                return Err(invalid());
            }
            updated.push(node);
        }
        if !positions.is_empty() {
            let path = format!("/api/canvas/boards/{board}/layout");
            let layout = json!({"positions":positions,"layoutVersion":version});
            let (status, _) = self.canvas_write(client, Method::PUT, &path, &layout).await?;
            if status != 204 {
                return Err(invalid());
            }
        }
        Ok((200, json!({"nodes":updated})))
    }

    async fn snapshot_add(&self, client: &str, board: &str, body: &Value) -> Result<(u16, Value), Error> {
        let items = nodes(body)?;
        let mut pending = HashSet::new();
        for item in items {
            let field = match item["kind"].as_str() {
                Some("draft") => "draft",
                Some("asset") => "asset",
                Some("generation") => "generation",
                _ => return Err(unsupported()),
            };
            if item[field].is_null() || item["x"].is_number() != item["y"].is_number() {
                return Err(invalid());
            }
            for name in item.as_object().ok_or_else(invalid)?.keys() {
                if name != field && !matches!(name.as_str(), "key" | "kind" | "inputs" | "chosen" | "order" | "x" | "y" | "createdAt") {
                    return Err(unsupported());
                }
            }
            pending.insert(key(&item["key"])?);
        }

        // 单节点接口要求来源已存在。发请求前检查环，回包按原选中顺序排列
        let mut order = Vec::new();
        while !pending.is_empty() {
            let before = pending.len();
            for (index, item) in items.iter().enumerate() {
                let id = key(&item["key"])?;
                if pending.contains(id)
                    && item["inputs"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .all(|link| !pending.contains(link["node"].as_str().unwrap_or_default()))
                {
                    order.push(index);
                    pending.remove(id);
                }
            }
            if pending.len() == before {
                return Err(invalid());
            }
        }

        let path = format!("/api/canvas/boards/{board}/nodes");
        let mut added = vec![Value::Null; items.len()];
        for index in order {
            let mut item = items[index].clone();
            item.as_object_mut().ok_or_else(invalid)?.remove("createdAt");
            item["layoutVersion"] = json!(body["layoutVersion"].as_u64().unwrap_or(u64::from(LAYOUT_VERSION)));
            let (status, node) = self.canvas_write(client, Method::POST, &path, &item).await?;
            // 已在画布上的资源返回 200，不能纳入本次新增操作的撤销范围
            if status == 200 {
                return Err(Error::Server("This node already exists".into()));
            }
            if status != 201 || node["key"] != item["key"] || node["kind"] != item["kind"] {
                return Err(invalid());
            }
            added[index] = node;
        }
        Ok((201, json!({"nodes":added})))
    }

    async fn snapshot_remove(&self, client: &str, body: &Value) -> Result<(u16, Value), Error> {
        let items = body["nodes"].as_array().filter(|v| !v.is_empty()).ok_or_else(invalid)?;
        let ids = items.iter().map(key).collect::<Result<Vec<_>, _>>()?;
        let query = match body.get("subtree") {
            Some(Value::Bool(true)) => "?subtree=1",
            None | Some(Value::Bool(false)) => "",
            _ => return Err(invalid()),
        };
        let mut removed = Vec::new();
        for id in ids {
            if removed.iter().any(|k: &Value| k == id) {
                continue;
            }
            let path = format!("/api/canvas/nodes/{id}{query}");
            let (_, reply) = self.canvas_write(client, Method::DELETE, &path, &Value::Null).await?;
            let deleted = reply["removed"].as_array().filter(|ids| ids.iter().any(|k| k == id)).ok_or_else(invalid)?;
            removed.extend_from_slice(deleted);
        }
        Ok((200, json!({"removed":removed})))
    }
}
