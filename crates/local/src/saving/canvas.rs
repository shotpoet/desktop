//! 画布项目按当前会话的工作区读取，生成节点的当前版本与历史版本都参与归档

use std::{
    collections::{HashMap, HashSet},
    time::{Duration, Instant},
};

use serde::Deserialize;
use serde_json::Value;

use super::{Download, direct_path, parse_millis};

use crate::{Cloud, CloudError, workspace::valid_asset};

const PROJECTS: &str = "/api/canvas/projects";
const MAX_BOARDS_PER_POLL: usize = 8;
const UNAVAILABLE_RETRY: Duration = Duration::from_secs(300);

#[derive(Deserialize)]
struct Project {
    slug: String,
    name: String,
    nodes: Option<usize>,
    #[serde(rename = "updatedAt")]
    updated_at: i64,
}

struct Board {
    project: Project,
    generations: HashSet<String>,
    derived: Vec<Download>,
}

#[derive(Default)]
pub(super) struct CanvasIndex {
    boards: Vec<Board>,
    has_more: bool,
    refreshed: Option<Instant>,
    unavailable_until: Option<Instant>,
}

impl CanvasIndex {
    /// 同一次生成可被多块画布引用，按站点返回的顺序取最近更新的项目
    pub(super) fn project(&self, generation_key: &str) -> Option<&str> {
        self.boards.iter().find(|board| board.generations.contains(generation_key)).map(|board| board.project.name.as_str())
    }

    pub(super) fn has_more(&self) -> bool {
        self.has_more
    }

    pub(super) fn due(&self) -> bool {
        self.has_more || self.refreshed.is_none_or(|at| at.elapsed() >= Duration::from_secs(30))
    }

    pub(super) fn derived(&self) -> impl Iterator<Item = &Download> {
        self.boards.iter().flat_map(|board| &board.derived)
    }

    /// 每轮只加载一批在最早待识别的生成之后有改动的画布
    pub(super) async fn refresh<C: Cloud>(&mut self, cloud: &C, since: i64, team: Option<&str>) -> Result<(), CloudError> {
        self.has_more = false;
        self.refreshed = Some(Instant::now());
        if self.unavailable_until.is_some_and(|retry| retry > Instant::now()) {
            return Ok(());
        }

        let projects: Vec<Project> = match cloud.get(PROJECTS).await {
            Ok(list) => serde_json::from_value(list).map_err(|error| CloudError::Network(error.to_string()))?,
            Err(error) if matches!(error.status(), Some(403..=405)) => {
                self.boards.clear();
                self.unavailable_until = Some(Instant::now() + UNAVAILABLE_RETRY);
                return Ok(());
            }
            Err(error) => {
                if matches!(error.status(), Some(401 | 409)) {
                    self.boards.clear();
                }
                return Err(error);
            }
        };

        let mut previous: HashMap<_, _> = self.boards.drain(..).map(|board| (board.project.slug.clone(), board)).collect();
        let mut remaining = MAX_BOARDS_PER_POLL;
        let mut result = Ok(());

        for project in projects {
            if project.nodes == Some(0) || !valid_asset(&project.slug) {
                continue;
            }

            if let Some(board) = previous.remove(&project.slug).filter(|board| board.project.updated_at == project.updated_at) {
                self.boards.push(Board { project, ..board });
                continue;
            }

            if project.updated_at < since {
                continue;
            }

            if remaining == 0 {
                self.has_more = true;
                continue;
            }

            remaining -= 1;
            let (generations, derived) = match board_outputs(cloud, &project, team, since).await {
                Ok(keys) => keys,
                Err(error) if matches!(error.status(), Some(403..=405)) => Default::default(),
                Err(error) if matches!(error.status(), Some(401 | 409)) => {
                    self.boards.clear();
                    return Err(error);
                }
                Err(error) => {
                    if error.status() == Some(429) {
                        remaining = 0;
                    }
                    result = Err(error);
                    continue;
                }
            };

            self.boards.push(Board { project, generations, derived });
        }

        result
    }
}

// 同步从导演台和图片、视频节点导出的素材，普通上传由成员按需保存
fn derived_item(node: &Value, sources: &HashMap<&str, &Value>, project: &str, since: i64) -> Option<Download> {
    if node["kind"] != "asset" {
        return None;
    }
    let upload = &node["upload"];
    let created = parse_millis(upload["createdAt"].as_str()?)?;
    let out = &upload["output"];
    if created < since || out["status"] != "succeeded" || !out["deletedAt"].is_null() {
        return None;
    }
    let from_media = node["inputs"].as_array()?.iter().any(|input| {
        let Some(source) = input["node"].as_str().and_then(|key| sources.get(key)) else { return false };
        let index = input["index"].as_u64().unwrap_or(0) as usize;
        source["kind"] == "tool"
            || matches!(source["upload"]["kind"].as_str(), Some("image" | "video"))
            || matches!(source["generation"]["outputs"][index]["kind"].as_str(), Some("image" | "video"))
    });
    if !from_media {
        return None;
    }
    let asset = out["id"].as_str().filter(|id| valid_asset(id))?;
    let kind = upload["kind"].as_str().filter(|kind| matches!(*kind, "image" | "video" | "audio"))?;
    let file = out["file"].as_str().filter(|p| direct_path(p).is_some())?;
    Some(Download {
        asset: asset.to_owned(),
        kind: kind.to_owned(),
        file: file.to_owned(),
        project: project.to_owned(),
        root: Default::default(),
        requested: false,
    })
}

async fn board_outputs<C: Cloud>(
    cloud: &C,
    project: &Project,
    team: Option<&str>,
    since: i64,
) -> Result<(HashSet<String>, Vec<Download>), CloudError> {
    let mut path = format!("{PROJECTS}/{}", project.slug);
    if let Some(key) = team {
        path.push('?');
        path.push_str(&url::form_urlencoded::Serializer::new(String::new()).append_pair("team", key).finish());
    }
    let board = cloud.get(&path).await?;
    let nodes = board["nodes"].as_array().ok_or_else(|| CloudError::Network("invalid canvas nodes".to_owned()))?;
    let mut keys = HashSet::new();

    for node in nodes {
        // 文本与脚本节点的 `versions` 存的是输出标识
        if node["kind"] != "generation" && node["generation"].is_null() {
            continue;
        }

        let current = std::iter::once(&node["generation"]["key"]);
        let versions = node["versions"].as_array().into_iter().flatten();

        for key in current.chain(versions).filter_map(|value| value.as_str()).filter(|key| !key.is_empty()) {
            keys.insert(key.to_owned());
        }
    }

    let sources: HashMap<_, _> = nodes.iter().filter_map(|node| Some((node["key"].as_str()?, node))).collect();
    let derived = nodes.iter().filter_map(|node| derived_item(node, &sources, &project.name, since)).collect();
    Ok((keys, derived))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{HttpCloud, Mock, Reply};

    #[tokio::test]
    async fn loads_remaining_boards_on_the_next_refresh() {
        let projects: Vec<_> = (0..=MAX_BOARDS_PER_POLL)
            .map(|i| serde_json::json!({"slug": format!("project{i}"), "name": "项目", "nodes": 1, "updatedAt": 100}))
            .collect();
        let mock = Mock::start(move |request, _| {
            if request.path == PROJECTS {
                Reply::Bytes(200, serde_json::to_vec(&projects).unwrap())
            } else {
                Reply::Json(200, r#"{"nodes":[]}"#)
            }
        })
        .await;
        let cloud = HttpCloud::new(&mock);
        let mut index = CanvasIndex::default();

        index.refresh(cloud.as_ref(), 100, None).await.unwrap();
        assert!(index.has_more());
        assert_eq!(mock.requests("/api/canvas/projects/").len(), MAX_BOARDS_PER_POLL);
        index.refresh(cloud.as_ref(), 100, None).await.unwrap();
        assert!(!index.has_more());
        assert_eq!(mock.requests("/api/canvas/projects/").len(), MAX_BOARDS_PER_POLL + 1);
    }

    #[tokio::test]
    async fn tracks_current_and_previous_generations_across_canvas_changes() {
        let mock = Mock::start(|request, n| match request.path.as_str() {
            PROJECTS if n < 2 => Reply::Json(
                200,
                r#"[
                {"slug":"latest","name":"夜景","nodes":2,"updatedAt":100},
                {"slug":"old","name":"旧项目","nodes":1,"updatedAt":99}
            ]"#,
            ),
            PROJECTS if n == 2 => Reply::Json(200, r#"[{"slug":"latest","name":"雨夜","nodes":1,"updatedAt":101}]"#),
            PROJECTS => Reply::Json(403, "{}"),
            "/api/canvas/projects/latest" if n == 0 => Reply::Json(
                200,
                r#"{"nodes":[
                {"kind":"generation","generation":{"key":"g2"},"versions":["g1","g2"]},
                {"kind":"text","versions":["text1","text2"]}
            ]}"#,
            ),
            "/api/canvas/projects/latest" => Reply::Json(200, r#"{"nodes":[{"kind":"generation","generation":{"key":"g3"}}]}"#),
            _ => Reply::Json(500, "{}"),
        })
        .await;
        let cloud = HttpCloud::new(&mock);
        let mut index = CanvasIndex::default();

        for _ in 0..2 {
            index.refresh(cloud.as_ref(), 100, None).await.unwrap();
            assert_eq!(index.project("g1"), Some("夜景"));
            assert_eq!(index.project("g2"), Some("夜景"));
            assert_eq!(index.project("text1"), None);
        }
        assert_eq!(mock.requests("/api/canvas/projects/").len(), 1);

        index.refresh(cloud.as_ref(), 100, None).await.unwrap();
        assert_eq!(index.project("g1"), None);
        assert_eq!(index.project("g3"), Some("雨夜"));

        for _ in 0..2 {
            index.refresh(cloud.as_ref(), 100, None).await.unwrap();
            assert_eq!(index.project("g3"), None);
        }
        assert_eq!(mock.requests(PROJECTS).len(), 6);
    }
}
