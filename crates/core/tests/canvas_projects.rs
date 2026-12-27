//! 画布项目管理与 Agent 关联

mod common;

use common::{Canned, Mock};
use serde_json::json;

#[tokio::test]
async fn manages_canvas_projects_and_agent_links() {
    let mock = Mock::start(|request| {
        let project = json!({"key":"a1","slug":"blue-sky","name":"Sky","nodes":2,"updatedAt":123,"covers":null,"agent":null});
        let agent = json!({"key":"p1","name":"Film"});
        match (request.method.as_str(), request.route()) {
            ("GET", "/api/canvas/projects") => Canned::ok(json!([project])),
            ("GET", "/api/canvas/agent-projects") => Canned::ok(json!([agent])),
            ("POST", "/api/canvas/projects") if request.json() == json!({"name":"Sky"}) => Canned::json(201, project),
            ("PATCH", "/api/canvas/projects/a1") if request.json() == json!({"name":"Sky"}) => Canned::ok(project),
            ("PUT", "/api/canvas/projects/a1/agent") if request.json() == json!({"project":"p1"}) => {
                let mut linked = project;
                linked["agent"] = agent;
                Canned::ok(linked)
            }
            ("DELETE", "/api/canvas/projects/a1/agent") => Canned::ok(project),
            ("DELETE", "/api/canvas/projects/a1") => Canned::empty(204),
            _ => Canned::empty(404),
        }
    })
    .await;
    let client = mock.client();
    let project = client.create_canvas_project("Sky").await.unwrap();
    assert_eq!(project.slug, "blue-sky");
    let projects = client.canvas_projects().await.unwrap();
    assert_eq!(projects[0].nodes, 2);
    assert!(projects[0].covers.is_empty());
    assert_eq!(client.rename_canvas_project(&project.key, "Sky").await.unwrap().name, "Sky");
    let agents = client.agent_link_targets().await.unwrap();
    let linked = client.link_canvas_project(&project.key, Some(&agents[0].key)).await.unwrap();
    assert_eq!(linked.agent.unwrap().name, "Film");
    assert!(client.link_canvas_project(&project.key, None).await.unwrap().agent.is_none());
    client.delete_canvas_project(&project.key).await.unwrap();
    assert_eq!(mock.last().header("cookie"), Some("sp_session=test-token"));
}
