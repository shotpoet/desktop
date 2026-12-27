//! 当前工作区的画布项目与关联的 Agent 项目

use reqwest::Method;
use serde::Deserialize;
use serde_json::json;

use super::{Client, Error};
use crate::agent::{Output, nullable};

const PROJECTS: &str = "/api/canvas/projects";

#[derive(Clone, Deserialize)]
pub struct LinkedProject {
    pub key: String,
    pub name: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CanvasProject {
    pub key: String,
    #[serde(default)]
    pub board: String,
    pub slug: String,
    pub name: String,
    #[serde(default)]
    pub nodes: usize,
    #[serde(default, deserialize_with = "nullable")]
    pub covers: Vec<Output>,
    #[serde(default)]
    pub updated_at: i64,
    pub agent: Option<LinkedProject>,
}

impl Client {
    pub async fn canvas_projects(&self) -> Result<Vec<CanvasProject>, Error> {
        Ok(self.get::<Option<Vec<CanvasProject>>>(PROJECTS).await?.unwrap_or_default())
    }

    pub async fn agent_link_targets(&self) -> Result<Vec<LinkedProject>, Error> {
        Ok(self.get::<Option<Vec<LinkedProject>>>("/api/canvas/agent-projects").await?.unwrap_or_default())
    }

    pub async fn create_canvas_project(&self, name: &str) -> Result<CanvasProject, Error> {
        self.post(PROJECTS, &json!({ "name": name })).await
    }

    pub async fn rename_canvas_project(&self, key: &str, name: &str) -> Result<CanvasProject, Error> {
        self.patch(&format!("{PROJECTS}/{key}"), &json!({ "name": name })).await
    }

    pub async fn delete_canvas_project(&self, key: &str) -> Result<(), Error> {
        self.call(Method::DELETE, &format!("{PROJECTS}/{key}")).await
    }

    /// `agent` 为 `None` 时解除关联
    pub async fn link_canvas_project(&self, key: &str, agent: Option<&str>) -> Result<CanvasProject, Error> {
        let path = format!("{PROJECTS}/{key}/agent");
        match agent {
            Some(agent) => self.put(&path, &json!({ "project": agent })).await,
            None => self.call(Method::DELETE, &path).await,
        }
    }
}
