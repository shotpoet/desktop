//! 剪辑方案的导出记录与语音识别

use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use shotpoet_editor::Timeline;

use super::nullable;
use crate::api::{Client, Error};

/// 一次导出：`status` 为 `pending`、`running`、`done`、`failed`；`edit` 为剪辑方案，方案删除后为空；`upload` 为成片在资源库里的文件名
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ExportRecord {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub episode: String,
    #[serde(default)]
    pub edit: Option<String>,
    #[serde(default)]
    pub number: i64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub upload: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
    #[serde(default)]
    pub fps: Option<i64>,
    #[serde(default, rename = "createdAt")]
    pub created_at: String,
}

/// 上传成片时附带的说明：时间线快照、分辨率档位与帧率
#[derive(Clone, Debug)]
pub struct ExportUpload {
    pub timeline: Timeline,
    pub resolution: String,
    pub fps: u32,
}

/// 成片写在本机时登记导出的说明：时间线快照、分辨率档位、帧率、尺寸与封面（JPEG）；
/// `client_key` 为这次导出的随机标识，同一方案已有这个标识的导出时云端直接返回那条，重试登记不会多建版本
#[derive(Clone, Debug)]
pub struct LocalExportRecord {
    pub timeline: Timeline,
    pub resolution: String,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub poster: Vec<u8>,
    pub client_key: String,
}

/// 剪辑台语音识别的报价：不提供时 `available` 为假，`credits_per_minute` 为每分钟音频扣的积分，`usable` 为账户能用于它的积分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TranscriptionQuote {
    #[serde(default)]
    pub available: bool,
    #[serde(default, rename = "creditsPerMinute")]
    pub credits_per_minute: i64,
    #[serde(default)]
    pub usable: i64,
}

/// 开始的一次识别：识别记录的标识、扣除的积分与扣除后的余额
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TranscriptionStart {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub balance: i64,
}

/// 识别出的一句：时间为在上传音频里的秒数
#[derive(Clone, Debug, Default, Deserialize)]
pub struct TranscriptSegment {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub start: f64,
    #[serde(default)]
    pub end: f64,
}

/// 一次识别的状态：`status` 为 `pending`、`done`、`failed`；完成后 `segments` 为带时间的分句，失败时积分已退还，`refunded` 为退还的积分
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Transcription {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub status: String,
    #[serde(default, deserialize_with = "nullable")]
    pub segments: Vec<TranscriptSegment>,
    #[serde(default)]
    pub credits: i64,
    #[serde(default)]
    pub refunded: i64,
}

impl Client {
    /// 上传成片，同时带上时间线快照、分辨率档位与帧率；成片文件名固定为 `export.mp4`
    pub async fn upload_export(&self, edit: &str, video: Vec<u8>, input: &ExportUpload) -> Result<ExportRecord, Error> {
        let form = Form::new()
            .text("timeline", serde_json::to_string(&input.timeline)?)
            .text("resolution", input.resolution.clone())
            .text("fps", input.fps.to_string())
            .part("file", Part::bytes(video).file_name("export.mp4").mime_str("video/mp4")?);

        self.post_form(&format!("/api/agent/edits/{edit}/exports"), form).await
    }

    /// 成片写在本机：只提交时间线快照、分辨率档位、帧率、尺寸与封面，云端记下导出
    pub async fn record_local_export(&self, edit: &str, input: &LocalExportRecord) -> Result<ExportRecord, Error> {
        let form = Form::new()
            .text("local", "1")
            .text("clientKey", input.client_key.clone())
            .text("timeline", serde_json::to_string(&input.timeline)?)
            .text("resolution", input.resolution.clone())
            .text("fps", input.fps.to_string())
            .text("width", input.width.to_string())
            .text("height", input.height.to_string())
            .part("poster", Part::bytes(input.poster.clone()).file_name("poster.jpg").mime_str("image/jpeg")?);

        self.post_form(&format!("/api/agent/edits/{edit}/exports"), form).await
    }

    pub async fn export_status(&self, export: &str) -> Result<ExportRecord, Error> {
        self.get(&format!("/api/agent/exports/{export}")).await
    }

    pub async fn rename_export(&self, export: &str, name: &str) -> Result<ExportRecord, Error> {
        self.patch(&format!("/api/agent/exports/{export}"), &serde_json::json!({ "name": name })).await
    }

    pub async fn transcription_quote(&self) -> Result<TranscriptionQuote, Error> {
        self.edit_api(false).transcription_quote().await
    }

    pub async fn transcribe(&self, edit: &str, wav: Vec<u8>) -> Result<TranscriptionStart, Error> {
        self.edit_api(false).transcribe(edit, wav).await
    }

    pub async fn transcription(&self, transcription: &str) -> Result<Transcription, Error> {
        self.edit_api(false).transcription(transcription).await
    }

    pub async fn mark_transcription_applied(&self, transcription: &str) -> Result<(), Error> {
        self.edit_api(false).mark_transcription_applied(transcription).await
    }
}

impl super::EditApi<'_> {
    /// 语音识别的报价
    pub async fn transcription_quote(&self) -> Result<TranscriptionQuote, Error> {
        self.client.get(&format!("{}/transcription", self.base)).await
    }

    /// 开始识别剪辑方案的一段 16 位 PCM 的 WAV 音频
    pub async fn transcribe(&self, edit: &str, wav: Vec<u8>) -> Result<TranscriptionStart, Error> {
        let request = self
            .client
            .request(reqwest::Method::POST, &format!("{}/edits/{edit}/transcribe", self.base))?
            .header(reqwest::header::CONTENT_TYPE, "audio/wav")
            .body(wav);

        self.client.json(request).await
    }

    pub async fn transcription(&self, transcription: &str) -> Result<Transcription, Error> {
        self.client.get(&format!("{}/transcriptions/{transcription}", self.base)).await
    }

    /// 识别结果已写入时间线，之后进入剪辑台不再接着处理
    pub async fn mark_transcription_applied(&self, transcription: &str) -> Result<(), Error> {
        self.client.call(reqwest::Method::POST, &format!("{}/transcriptions/{transcription}/applied", self.base)).await
    }
}
