//! Runway：没有参考图时 `POST /text_to_video`，有参考图时第一张作为首帧 `POST /image_to_video`，受理后轮询 `GET /tasks/<任务>`

use std::collections::BTreeMap;

use reqwest::multipart;
use serde::Deserialize;
use serde_json::{Value, json};

use super::{
    Channel, Ctx, Error, Result, TaskResult, VideoRequest, VideoResult,
    atlascloud::MAX_MODELS_RESPONSE,
    http::{client, data_url, media_type},
    ratio::RATIO_AUTO,
    task::{decode_task_id, new_task},
};

/// 参考图以 data URL 提交时编码后的大小上限，更大的先上传为 `runway://` 临时文件
const INLINE_LIMIT: usize = 5_000_000;

#[derive(Deserialize, Default)]
#[serde(default)]
struct Upload {
    #[serde(rename = "uploadUrl")]
    upload_url: Option<String>,
    fields: Option<BTreeMap<String, String>>,
    #[serde(rename = "runwayUri")]
    runway_uri: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Task {
    status: Option<String>,
    output: Option<Vec<String>>,
    failure: Option<String>,
    #[serde(rename = "failureCode")]
    failure_code: Option<String>,
}

/// Runway 的「宽:高」写法：720p 一档按比例取官方给出的尺寸
fn ratio_size(ratio: &str) -> Option<&'static str> {
    Some(match ratio {
        "16:9" => "1280:720",
        "9:16" => "720:1280",
        "4:3" => "1104:832",
        "3:4" => "832:1104",
        "1:1" => "960:960",
        "21:9" => "1584:672",
        _ => return None,
    })
}

/// 把比例与分辨率换成 Runway 的「宽:高」写法：1080p 及以上的横竖屏取 1920:1080 与 1080:1920（veo3.1 支持）；`auto` 与没有对应尺寸的比例按 16:9
pub(crate) fn runway_ratio(ratio: &str, resolution: &str) -> &'static str {
    let high = matches!(resolution, "1080p" | "1440p" | "2K" | "4K");

    if high && ratio == "9:16" {
        return "1080:1920";
    }

    if high && (ratio == "16:9" || ratio == RATIO_AUTO) {
        return "1920:1080";
    }

    ratio_size(ratio).unwrap_or("1280:720")
}

impl Channel {
    pub(crate) async fn runway_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut path = "/text_to_video";
        let mut payload = json!({"model": self.model, "promptText": image.prompt, "ratio": runway_ratio(&image.ratio, &image.resolution)});

        if request.duration > 0 {
            payload["duration"] = json!(request.duration);
        }

        if self.model.starts_with("veo") {
            payload["audio"] = json!(request.sound);
        }

        if let Some(first) = image.references.first() {
            path = "/image_to_video";
            payload["promptImage"] = Value::String(self.runway_image(first).await?);
        }

        let body = self.json_post(path, &payload).await?;
        let id = decode_task_id(&body, "id")?;
        let task = new_task(&id, "/tasks/%s")?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }

    /// 把参考图转为 `promptImage`：编码后不超过 `INLINE_LIMIT` 的用 data URL，更大的经 `POST /uploads` 上传为临时文件后用 `runway://` 地址
    async fn runway_image(&self, data: &[u8]) -> Result<String> {
        let encoded = data_url(data);

        if encoded.len() <= INLINE_LIMIT {
            return Ok(encoded);
        }

        let (content_type, extension) = media_type(data);
        let body = self.json_post("/uploads", &json!({"filename": format!("reference{extension}"), "type": "ephemeral"})).await?;
        let upload: Upload = serde_json::from_slice(&body)?;

        let (Some(address), Some(uri)) =
            (upload.upload_url.filter(|address| !address.is_empty()), upload.runway_uri.filter(|uri| !uri.is_empty()))
        else {
            return Err(Error::msg("上游没有返回上传地址"));
        };

        // 上传地址是预签名的表单上传：先写上游给出的字段，文件放在最后
        let mut form = multipart::Form::new();

        for (name, value) in upload.fields.unwrap_or_default() {
            form = form.text(name, value);
        }

        let part = multipart::Part::bytes(data.to_vec())
            .file_name(format!("reference{extension}"))
            .mime_str(&content_type)
            .map_err(|error| Error::msg(error.to_string()))?;

        // 预签名地址不带渠道凭证
        Channel::default().send(client().post(&address).multipart(form.part("file", part)), MAX_MODELS_RESPONSE).await?;

        Ok(uri)
    }
}

/// 解析任务的状态：`SUCCEEDED` 时 `output` 为文件地址数组，`FAILED` 时带 `failure` 与 `failureCode`
pub(crate) fn decode_runway_task(body: &[u8]) -> Result<TaskResult> {
    let task: Task = serde_json::from_slice(body)?;

    Ok(TaskResult {
        status: task.status.unwrap_or_default(),
        address: task.output.and_then(|output| output.into_iter().next()).unwrap_or_default(),
        code: task.failure_code.unwrap_or_default(),
        reason: task.failure.unwrap_or_default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::{
        ImageRequest,
        testing::{Reply, fast_waits, serve},
    };

    #[test]
    fn ratio_follows_resolution() {
        assert_eq!(runway_ratio("16:9", "720p"), "1280:720");
        assert_eq!(runway_ratio("9:16", "720p"), "720:1280");
        assert_eq!(runway_ratio("9:16", "1080p"), "1080:1920");
        assert_eq!(runway_ratio("auto", "4K"), "1920:1080");
        assert_eq!(runway_ratio("auto", "720p"), "1280:720");
        assert_eq!(runway_ratio("1:1", "1080p"), "960:960");
        assert_eq!(runway_ratio("3:2", "720p"), "1280:720");
        assert_eq!(runway_ratio("21:9", "2K"), "1584:672");
    }

    #[test]
    fn decodes_task_states() {
        let task = decode_runway_task(br#"{"status":"SUCCEEDED","output":["https://x/v.mp4","y"]}"#).unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str()), ("SUCCEEDED", "https://x/v.mp4"));

        let task = decode_runway_task(br#"{"status":"FAILED","failure":"bad","failureCode":"SAFETY.INPUT.TEXT"}"#).unwrap();
        assert_eq!((task.status.as_str(), task.code.as_str(), task.reason.as_str()), ("FAILED", "SAFETY.INPUT.TEXT", "bad"));
    }

    #[tokio::test]
    async fn text_and_image_requests_carry_the_version_header() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"MP4".to_vec())).await;
        let address = format!("{}/v.mp4", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"id": "r1"})),
            _ => Reply::json(200, json!({"status": "SUCCEEDED", "output": [address]})),
        })
        .await;
        let channel = Channel {
            provider: "runway".into(),
            base_url: mock.base.clone(),
            api_key: "k".into(),
            model: "veo3.1".into(),
            ..Default::default()
        };

        let mut image = ImageRequest { prompt: "p".into(), ratio: "9:16".into(), resolution: "1080p".into(), ..Default::default() };
        let result = channel
            .runway_video(&Ctx::default(), &VideoRequest { image: image.clone(), duration: 8, sound: true, ..Default::default() })
            .await
            .unwrap();

        assert_eq!(result.data, b"MP4");

        image.references = vec![b"\x89PNG\r\n\x1a\n".to_vec()];
        channel.runway_video(&Ctx::default(), &VideoRequest { image, ..Default::default() }).await.unwrap();

        let sent = mock.requests();
        assert_eq!(sent[0].path, "/text_to_video");
        assert_eq!(sent[0].headers["x-runway-version"], "2024-11-06");
        assert_eq!(sent[0].headers["authorization"], "Bearer k");
        assert_eq!(sent[0].json(), json!({"model": "veo3.1", "promptText": "p", "ratio": "1080:1920", "duration": 8, "audio": true}));
        assert_eq!(sent[1].path, "/tasks/r1");

        let second = sent.iter().find(|item| item.path == "/image_to_video").unwrap();
        assert_eq!(
            second.json(),
            json!({"model": "veo3.1", "promptText": "p", "ratio": "1080:1920", "audio": false, "promptImage": "data:image/png;base64,iVBORw0KGgo="})
        );
    }

    #[tokio::test]
    async fn large_reference_is_uploaded_without_credentials() {
        fast_waits();

        let storage = serve(|_| Reply::bytes(204, "")).await;
        let upload_url = format!("{}/bucket", storage.base);
        let mock = serve(move |request| match request.path.as_str() {
            "/uploads" => {
                Reply::json(200, json!({"uploadUrl": upload_url, "fields": {"key": "k1", "policy": "p1"}, "runwayUri": "runway://abc"}))
            }
            "/image_to_video" => Reply::json(200, json!({"id": "r2"})),
            _ => Reply::json(200, json!({"status": "SUCCEEDED", "output": ["PLACEHOLDER"]})),
        })
        .await;
        let channel = Channel {
            provider: "runway".into(),
            base_url: mock.base.clone(),
            api_key: "k".into(),
            model: "gen4_turbo".into(),
            ..Default::default()
        };

        let mut reference = b"\x89PNG\r\n\x1a\n".to_vec();
        reference.resize(3_800_000, 7);

        assert_eq!(channel.runway_image(&reference).await.unwrap(), "runway://abc");

        let upload = &mock.requests()[0];
        assert_eq!(upload.json(), json!({"filename": "reference.png", "type": "ephemeral"}));

        let form = &storage.requests()[0];
        assert!(!form.headers.contains_key("authorization"));
        assert!(!form.headers.contains_key("x-runway-version"));
        assert!(form.headers["content-type"].starts_with("multipart/form-data"));

        let text = String::from_utf8_lossy(&form.body[..600]).to_lowercase();
        let (key, policy, file) = (
            text.find("name=\"key\"").unwrap(),
            text.find("name=\"policy\"").unwrap(),
            text.find("name=\"file\"; filename=\"reference.png\"").unwrap(),
        );
        assert!(key < policy && policy < file);
        assert!(text.contains("content-type: image/png"));
    }

    #[tokio::test]
    async fn upload_without_address_fails() {
        let mock = serve(|_| Reply::json(200, json!({"uploadUrl": "", "runwayUri": ""}))).await;
        let channel = Channel { provider: "runway".into(), base_url: mock.base.clone(), ..Default::default() };

        let mut reference = b"\x89PNG\r\n\x1a\n".to_vec();
        reference.resize(3_800_000, 7);

        assert_eq!(channel.runway_image(&reference).await.unwrap_err().to_string(), "上游没有返回上传地址");
    }
}
