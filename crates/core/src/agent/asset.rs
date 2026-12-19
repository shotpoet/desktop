//! 资产：新建、修改、版本、报价与生成，数据形状与站点 `internal/agent/asset.go` 一致

use reqwest::{Method, multipart};
use serde::{Deserialize, Serialize};

use super::{Asset, Version, nullable};
use crate::api::{Client, Error};

/// 资产版本与镜头媒体的来源：本机文件，或资源库里的文件名
#[derive(Clone, Debug)]
pub enum MediaSource {
    File { name: String, mime: String, bytes: Vec<u8> },
    Library(String),
}

impl Client {
    /// 带来源的创建请求：本机文件为 multipart（`fields` 之后是 `file`），资源库文件为 JSON（`fields` 加 `library`）
    pub(crate) async fn send_source<T: serde::de::DeserializeOwned>(
        &self,
        path: &str,
        fields: &[(&str, &str)],
        source: Option<&MediaSource>,
    ) -> Result<T, Error> {
        match source {
            Some(MediaSource::File { name, mime, bytes }) => {
                let mut form = multipart::Form::new();

                for (key, value) in fields {
                    form = form.text(key.to_string(), value.to_string());
                }

                let part = multipart::Part::bytes(bytes.clone()).file_name(name.clone()).mime_str(mime)?;

                self.post_form(path, form.part("file", part)).await
            }
            other => {
                let mut body = serde_json::Map::new();

                for (key, value) in fields {
                    body.insert(key.to_string(), serde_json::Value::String(value.to_string()));
                }

                if let Some(MediaSource::Library(library)) = other {
                    body.insert("library".to_owned(), serde_json::Value::String(library.clone()));
                }

                self.post(path, &body).await
            }
        }
    }
}

/// 资产可以修改的字段，只修改给出的项：`tags` 每项去掉首尾空白后 1 到 24 个字符，`style`、`medium`、`layout` 各至多 80 个字符
#[derive(Clone, Debug, Default, Serialize)]
pub struct AssetPatch {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub medium: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
}

/// 资产按当前设置生成一张资产图的报价：`error` 为不能生成的原因
#[derive(Clone, Debug, Default, Deserialize)]
pub struct AssetQuote {
    #[serde(default)]
    pub asset: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default, rename = "modelName")]
    pub model_name: Option<String>,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub error: Option<String>,
}

/// 取消资产生成的结果
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetCancel {
    /// 已取消
    Cancelled,
    /// 生成已向上游发出请求，取消不退积分：确认后带 `unrefunded` 再取消
    NeedsConfirmation,
}

#[derive(Deserialize)]
struct SessionKey {
    session: String,
}

#[derive(Deserialize)]
struct AffectedShots {
    #[serde(default, deserialize_with = "nullable")]
    shots: Vec<String>,
}

impl Client {
    /// 手动新建资产：`kind` 为 `character`、`scene`、`prop`，`name` 为空时由站点取同类别里不重名的默认名称；
    /// 带 `source` 时作为第 1 版并采用
    pub async fn create_asset(&self, project: &str, kind: &str, name: &str, source: Option<&MediaSource>) -> Result<Asset, Error> {
        self.send_source(&format!("/api/agent/projects/{project}/assets"), &[("kind", kind), ("name", name)], source).await
    }

    pub async fn update_asset(&self, asset: &str, patch: &AssetPatch) -> Result<(), Error> {
        self.patch(&format!("/api/agent/assets/{asset}"), patch).await
    }

    /// 返回引用这个资产的段落；`dry` 为真时只查询不删除，删除后返回空列表
    pub async fn delete_asset(&self, asset: &str, dry: bool) -> Result<Vec<String>, Error> {
        let path = if dry { format!("/api/agent/assets/{asset}?dry=1") } else { format!("/api/agent/assets/{asset}") };
        let result: Option<AffectedShots> = self.call(Method::DELETE, &path).await?;

        Ok(result.map(|result| result.shots).unwrap_or_default())
    }

    /// 按项目当前的图片模型与分辨率给全部资产报价：角色为 1:1，场景与道具为 4:3
    pub async fn quote_assets(&self, project: &str) -> Result<Vec<AssetQuote>, Error> {
        Ok(self.get::<Option<Vec<AssetQuote>>>(&format!("/api/agent/projects/{project}/assets/quote")).await?.unwrap_or_default())
    }

    /// 不经计划卡，按当前设置为资产生成一张资产图，成功后成为新版本并自动采用；`expected` 是界面上显示的积分，
    /// 重算不一致时为 409（`Error::Status`）；`session` 为空时由站点取最近的对话。返回写入生成块的对话
    pub async fn generate_asset(&self, asset: &str, session: Option<&str>, expected: i64) -> Result<String, Error> {
        let result: SessionKey = self
            .post(
                &format!("/api/agent/assets/{asset}/generate"),
                &serde_json::json!({ "session": session.unwrap_or(""), "expected": expected }),
            )
            .await?;

        Ok(result.session)
    }

    /// 取消资产正在进行的生成：还没向上游发出请求的退还积分，生成中的版本随之删除；已发出请求的不退积分，
    /// `unrefunded` 为假时站点不取消并返回 409，这里表示为 `NeedsConfirmation`，界面确认后带上 `unrefunded` 再取消
    pub async fn cancel_asset_generation(&self, asset: &str, unrefunded: bool) -> Result<AssetCancel, Error> {
        let path = format!("/api/agent/assets/{asset}/cancel");
        let mut request = self.request(Method::POST, &path)?;

        if unrefunded {
            request = request.json(&serde_json::json!({ "unrefunded": true }));
        }

        let reply = self.exec(request).await?;

        if reply.status.as_u16() == 409
            && reply.json::<serde_json::Value>().ok().and_then(|body| body.get("started")?.as_bool()).unwrap_or(false)
        {
            return Ok(AssetCancel::NeedsConfirmation);
        }

        reply.into_json::<()>()?;

        Ok(AssetCancel::Cancelled)
    }

    /// 给资产加一个版本并设为当前
    pub async fn add_asset_version(&self, asset: &str, source: &MediaSource) -> Result<Version, Error> {
        self.send_source(&format!("/api/agent/assets/{asset}/versions"), &[], Some(source)).await
    }

    pub async fn set_asset_version(&self, asset: &str, number: i64) -> Result<(), Error> {
        self.call(Method::PUT, &format!("/api/agent/assets/{asset}/versions/{number}/current")).await
    }

    /// 修改资产某个版本的提示词，返回修改后的版本
    pub async fn update_asset_version_prompt(&self, asset: &str, number: i64, prompt: &str) -> Result<Version, Error> {
        self.patch(&format!("/api/agent/assets/{asset}/versions/{number}"), &serde_json::json!({ "prompt": prompt })).await
    }
}

/// 资源库里能作为资产版本的图片：`id` 是产物标识，`url` 是原文件地址，`preview` 是预览图地址
#[derive(Clone, Debug)]
pub struct LibraryImage {
    pub id: String,
    pub url: String,
    pub preview: Option<String>,
    pub name: String,
    pub created_at: String,
}

#[derive(Deserialize)]
struct LibraryGeneration {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    title: String,
    #[serde(default, rename = "createdAt")]
    created_at: String,
    #[serde(default, deserialize_with = "nullable")]
    outputs: Vec<crate::api::library::Output>,
}

impl Client {
    /// 资源库中生成完成的图片与上传的图片，新的在前
    pub async fn library_images(&self) -> Result<Vec<LibraryImage>, Error> {
        let generations = self.get::<Option<Vec<LibraryGeneration>>>("/api/generations").await?.unwrap_or_default();
        let uploads = self.uploads().await?;
        let mut images = Vec::new();

        for generation in generations.iter().filter(|generation| generation.kind == "image") {
            for output in &generation.outputs {
                if let Some(url) = output.file.clone().or_else(|| output.image.clone()) {
                    let name = if output.title.is_empty() {
                        if generation.title.is_empty() { output.id.clone() } else { generation.title.clone() }
                    } else {
                        output.title.clone()
                    };

                    images.push(LibraryImage {
                        id: output.id.clone(),
                        url,
                        preview: output.image.clone(),
                        name,
                        created_at: generation.created_at.clone(),
                    });
                }
            }
        }

        for upload in uploads.iter().filter(|upload| upload.output.kind == crate::api::library::MediaKind::Image) {
            if let Some(url) = upload.output.file.clone().or_else(|| upload.output.image.clone()) {
                let name = if upload.output.title.is_empty() { upload.output.id.clone() } else { upload.output.title.clone() };

                images.push(LibraryImage {
                    id: upload.output.id.clone(),
                    url,
                    preview: upload.output.image.clone(),
                    name,
                    created_at: upload.created_at.clone(),
                });
            }
        }

        images.sort_by(|a, b| b.created_at.cmp(&a.created_at));

        Ok(images)
    }
}
