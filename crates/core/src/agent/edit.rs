//! 剪辑方案：新建、整体保存时间线、改名与删除，时间线与方案的形状见 `shotpoet_editor`

use std::sync::{
    LazyLock,
    atomic::{AtomicU64, Ordering},
};

use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use serde_json::json;
use shotpoet_editor::{Edit, Timeline};

use crate::api::{Client, Error};

/// 本进程的保存标识与递增序号：新建与保存带上 `client` 与 `clientSeq`，同一进程较早发出、较晚到达的保存由服务端忽略
static CLIENT: LazyLock<String> = LazyLock::new(|| {
    let mut bytes = [0u8; 16];
    rand::rng().fill_bytes(&mut bytes);

    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
});
static SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn order() -> (String, u64) {
    (CLIENT.clone(), SEQUENCE.fetch_add(1, Ordering::SeqCst) + 1)
}

/// 方案上结果还没有写入时间线的语音识别：`status` 为 `pending` 或 `done`
#[derive(Clone, Debug, Default, Deserialize)]
pub struct EditTranscription {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
}

/// 接口返回的剪辑方案：方案本身与它的语音识别；`key` 为空表示这一集还没有保存过方案，内容为默认方案；时间线已补齐主轨
#[derive(Clone, Debug, Deserialize)]
pub struct EditPlan {
    #[serde(flatten)]
    pub edit: Edit,
    #[serde(default)]
    pub transcription: Option<EditTranscription>,
}

impl EditPlan {
    fn normalized(mut self) -> Self {
        self.edit.timeline = std::mem::take(&mut self.edit.timeline).normalized();
        self
    }
}

/// 保存剪辑方案的失败：本地的版本与服务端不一致时为 `Conflict`（409，带服务端的当前方案），其余为 `Api`
#[derive(Debug, thiserror::Error)]
pub enum SaveEditError {
    #[error("{message}")]
    Conflict { message: String, edit: Box<EditPlan> },
    #[error(transparent)]
    Api(#[from] Error),
}

/// 新建剪辑方案的参数：`episode` 为空时为项目的合集方案，`timeline` 为空时用默认内容，`client_key` 为客户端给这次新建的标识（至多 64 个字符）
#[derive(Clone, Debug, Default)]
pub struct EditCreate {
    pub episode: String,
    pub name: String,
    pub timeline: Option<Timeline>,
    pub client_key: String,
}

/// 画布与项目共用剪辑方案与字幕协议，列表按画布或项目读取
pub struct EditApi<'a> {
    pub(super) client: &'a Client,
    pub(super) base: &'static str,
    seconds: Option<f64>,
}

impl Client {
    pub fn edit_api(&self, canvas: bool) -> EditApi<'_> {
        EditApi { client: self, base: if canvas { "/api/canvas" } else { "/api/agent" }, seconds: None }
    }

    pub async fn canvas_edits(&self, board: &str) -> Result<Vec<EditPlan>, Error> {
        let plans: Option<Vec<EditPlan>> = self.get(&format!("/api/canvas/boards/{board}/edits")).await?;
        Ok(plans.unwrap_or_default().into_iter().map(EditPlan::normalized).collect())
    }

    /// 新建回执不明时先以原 `clientKey` 找回方案，核对后仅对初始版本补写时间线
    pub async fn recover_canvas_edit(
        &self,
        board: &str,
        client_key: &str,
        name: &str,
        timeline: &Timeline,
        seconds: Option<f64>,
    ) -> Result<EditPlan, SaveEditError> {
        if client_key.is_empty() {
            return Err(Error::Status { status: 409, message: String::new() }.into());
        }
        let path = format!("/api/canvas/boards/{board}/edits");
        let lookup = json!({ "clientKey": client_key, "name": name });
        let plan = self.post::<_, EditPlan>(&path, &lookup).await?.normalized();
        if plan.edit.key.is_empty() || plan.edit.revision.is_none() {
            return Err(Error::Status { status: 409, message: String::new() }.into());
        }
        if plan.edit.timeline == *timeline {
            return Ok(plan);
        }
        // 首次请求未到达时，站点返回版本为零的空方案。提交期间有人改动则按版本冲突处理
        if plan.edit.revision != Some(0) {
            return Err(SaveEditError::Conflict { message: String::new(), edit: Box::new(plan) });
        }
        match self.edit_api(true).with_seconds(seconds).save_edit(&plan.edit.key, timeline, Some(0)).await {
            Err(SaveEditError::Conflict { edit, .. }) if edit.edit.timeline == *timeline => Ok(*edit),
            result => result,
        }
    }

    pub async fn rough_cut(
        &self,
        edit: &str,
        name: &str,
        prompt: &str,
        seconds: u32,
        dialogue: bool,
    ) -> Result<(EditPlan, Vec<String>), Error> {
        #[derive(Deserialize)]
        struct RoughCut {
            #[serde(flatten)]
            plan: EditPlan,
            origins: Option<Vec<String>>,
        }
        let path = format!("/api/canvas/edits/{edit}/roughcut");
        let body = json!({ "name": name, "prompt": prompt, "seconds": seconds, "dialogue": dialogue });
        let (_, result) = self.canvas_write(&crate::api::canvas::new_key(), reqwest::Method::POST, &path, &body).await?;
        let result = serde_json::from_value::<RoughCut>(result)?;
        Ok((result.plan.normalized(), result.origins.unwrap_or_default()))
    }

    pub async fn create_edit(&self, project: &str, input: &EditCreate) -> Result<EditPlan, Error> {
        self.edit_api(false).create_edit(project, input).await
    }

    pub async fn save_edit(&self, edit: &str, timeline: &Timeline, revision: Option<i64>) -> Result<EditPlan, SaveEditError> {
        self.edit_api(false).save_edit(edit, timeline, revision).await
    }

    pub async fn rename_edit(&self, edit: &str, name: &str) -> Result<EditPlan, Error> {
        self.edit_api(false).rename_edit(edit, name).await
    }

    pub async fn delete_edit(&self, edit: &str) -> Result<(), Error> {
        self.edit_api(false).delete_edit(edit).await
    }
}

impl EditApi<'_> {
    /// 本次写入画布剪辑方案的时间线总时长
    pub fn with_seconds(mut self, seconds: Option<f64>) -> Self {
        self.seconds = seconds.filter(|value| self.base == "/api/canvas" && value.is_finite() && *value >= 0.);
        self
    }

    /// 新建剪辑方案
    pub async fn create_edit(&self, project: &str, input: &EditCreate) -> Result<EditPlan, Error> {
        #[derive(Serialize)]
        struct Body<'a> {
            #[serde(skip_serializing_if = "str::is_empty")]
            episode: &'a str,
            #[serde(skip_serializing_if = "str::is_empty")]
            name: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            timeline: Option<&'a Timeline>,
            #[serde(skip_serializing_if = "Option::is_none")]
            seconds: Option<f64>,
            #[serde(rename = "clientKey", skip_serializing_if = "str::is_empty")]
            client_key: &'a str,
            client: String,
            #[serde(rename = "clientSeq")]
            client_seq: u64,
        }

        let (client, client_seq) = order();
        let body = Body {
            episode: &input.episode,
            name: &input.name,
            timeline: input.timeline.as_ref(),
            seconds: input.timeline.as_ref().and(self.seconds),
            client_key: &input.client_key,
            client,
            client_seq,
        };

        let collection = if self.base == "/api/canvas" { "boards" } else { "projects" };
        let path = format!("{}/{collection}/{project}/edits", self.base);
        Ok(self.client.post::<_, EditPlan>(&path, &body).await?.normalized())
    }

    /// 整体保存剪辑方案的时间线，返回保存后的方案；`revision` 为本地方案的版本，与服务端不一致时为 `SaveEditError::Conflict`
    pub async fn save_edit(&self, edit: &str, timeline: &Timeline, revision: Option<i64>) -> Result<EditPlan, SaveEditError> {
        let (client, client_seq) = order();
        let mut body = json!({ "timeline": timeline, "client": client, "clientSeq": client_seq });
        if let Some(revision) = revision {
            body["revision"] = json!(revision);
        }
        if let Some(seconds) = self.seconds {
            body["seconds"] = json!(seconds);
        }

        let reply =
            self.client.exec(self.client.request(reqwest::Method::PUT, &format!("{}/edits/{edit}", self.base))?.json(&body)).await?;

        if reply.status.as_u16() == 409 {
            #[derive(Deserialize)]
            struct Conflict {
                #[serde(default)]
                error: String,
                edit: Option<EditPlan>,
            }

            if let Ok(Conflict { error, edit: Some(edit) }) = serde_json::from_slice(&reply.body) {
                return Err(SaveEditError::Conflict { message: error, edit: Box::new(edit.normalized()) });
            }
        }

        Ok(reply.into_json::<EditPlan>()?.normalized())
    }

    pub async fn rename_edit(&self, edit: &str, name: &str) -> Result<EditPlan, Error> {
        Ok(self.client.patch::<_, EditPlan>(&format!("{}/edits/{edit}", self.base), &json!({ "name": name })).await?.normalized())
    }

    pub async fn delete_edit(&self, edit: &str) -> Result<(), Error> {
        self.client.call(reqwest::Method::DELETE, &format!("{}/edits/{edit}", self.base)).await
    }
}
