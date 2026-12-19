//! 腾讯云点播（混元）的图片与视频生成：按官方 SDK 的 TC3-HMAC-SHA256 签名调用 `vod` 的 `CreateAigcImageTask`、`CreateAigcVideoTask` 与 `DescribeTaskDetail`

use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;
use url::Url;

use base64::Engine as _;

use super::{
    Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, VideoRequest, VideoResult, http, image::NO_IMAGE, task::wait_poll,
    video::NO_VIDEO,
};

/// SDK 固定使用的地域、服务、接口版本与客户端标识
const REGION: &str = "ap-guangzhou";
const SERVICE: &str = "vod";
const API_VERSION: &str = "2018-07-17";
const REQUEST_CLIENT: &str = "SDK_GO_1.3.221";

/// 云点播子应用与官方签名使用的凭证
struct Secret {
    id: String,
    key: String,
    app: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct ImageTaskBody<'a> {
    sub_app_id: u64,
    model_name: &'a str,
    model_version: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    file_infos: Vec<ImageFile>,
    prompt: &'a str,
    enhance_prompt: &'static str,
    output_config: ImageOutput<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ext_info: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct ImageOutput<'a> {
    storage_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    resolution: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    aspect_ratio: Option<&'a str>,
    output_image_count: u64,
    logo_add: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct ImageFile {
    #[serde(rename = "Type")]
    kind: &'static str,
    base64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct VideoTaskBody<'a> {
    sub_app_id: u64,
    model_name: &'a str,
    model_version: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    file_infos: Vec<VideoFile>,
    prompt: &'a str,
    enhance_prompt: &'static str,
    output_config: VideoOutput<'a>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct VideoOutput<'a> {
    storage_mode: &'static str,
    duration: i32,
    resolution: String,
    aspect_ratio: &'a str,
    audio_generation: &'static str,
    logo_add: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct VideoFile {
    #[serde(rename = "Type")]
    kind: &'static str,
    category: &'static str,
    base64: String,
    usage: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct DetailBody<'a> {
    task_id: &'a str,
    sub_app_id: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Created {
    response: Option<CreatedResponse>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct CreatedResponse {
    task_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Detail {
    response: Option<DetailResponse>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DetailResponse {
    status: Option<String>,
    aigc_image_task: Option<AigcTask>,
    aigc_video_task: Option<AigcTask>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AigcTask {
    err_code: Option<i64>,
    err_code_ext: Option<String>,
    message: Option<String>,
    output: Option<AigcOutput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AigcOutput {
    file_infos: Option<Vec<AigcFile>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct AigcFile {
    file_url: Option<String>,
}

impl Channel {
    /// 云点播的密钥格式为 `SecretId:SecretKey:SubAppId`
    fn tencent_secret(&self) -> Result<Secret> {
        let credentials: Vec<&str> = self.api_key.split(':').collect();

        if credentials.len() != 3 {
            return Err(Error::msg("腾讯云凭证格式应为 SecretId:SecretKey:SubAppId"));
        }

        let digits = !credentials[2].is_empty() && credentials[2].bytes().all(|byte| byte.is_ascii_digit());

        match credentials[2].parse::<u64>() {
            Ok(app) if digits && app != 0 => Ok(Secret { id: credentials[0].to_owned(), key: credentials[1].to_owned(), app }),
            _ => Err(Error::msg("腾讯云 SubAppId 无效")),
        }
    }

    /// 使用云点播官方的 `ModelName:ModelVersion` 标识
    fn tencent_model(&self) -> Result<(&str, &str)> {
        match self.model.split_once(':') {
            Some((name, version)) if !name.is_empty() && !version.is_empty() => Ok((name, version)),
            _ => Err(Error::msg("invalid Tencent Cloud model ID, use ModelName:ModelVersion")),
        }
    }

    /// 云点播的接口主机与协议，路径固定为 `/`
    fn tencent_endpoint(&self) -> Result<(String, String)> {
        let address = Url::parse(&self.base_url).map_err(|error| Error::msg(error.to_string()))?;
        let host = address.host_str().unwrap_or_default();

        let host = match address.port() {
            Some(port) => format!("{host}:{port}"),
            None => host.to_owned(),
        };

        Ok((address.scheme().to_owned(), host))
    }

    /// 按官方 SDK 的方式签名并调用一个接口，返回成功响应的正文
    async fn tencent_call(&self, secret: &Secret, action: &str, payload: &impl Serialize) -> Result<Vec<u8>> {
        let (scheme, host) = self.tencent_endpoint()?;
        let payload = serde_json::to_vec(payload)?;
        let timestamp = OffsetDateTime::now_utc().unix_timestamp();

        let request = http::client()
            .post(format!("{scheme}://{host}/"))
            .header("Content-Type", "application/json")
            .header("Authorization", tc3_authorization(&secret.id, &secret.key, timestamp, &host, &payload))
            .header("X-TC-Action", action)
            .header("X-TC-Version", API_VERSION)
            .header("X-TC-Timestamp", timestamp.to_string())
            .header("X-TC-RequestClient", REQUEST_CLIENT)
            .header("X-TC-Language", "zh-CN")
            .header("X-TC-Region", REGION)
            .body(payload);

        let response = request.send().await.map_err(|error| {
            Error::Network(format!(
                "[TencentCloudSDKError] Code=ClientError.NetworkError, Message=Fail to get response: {}",
                error.without_url()
            ))
        })?;

        let status = response.status();
        let body = response.bytes().await.map_err(|error| {
            self.task_error("ClientError.IOError", &format!("Fail to read response body because {}", error.without_url()))
        })?;

        if status.as_u16() != 200 {
            return Err(self.task_error(
                "ClientError.HttpStatusCodeError",
                &format!("Request fail with http status code: {status}, with body: {}", String::from_utf8_lossy(&body)),
            ));
        }

        self.tencent_check(&body)?;

        Ok(body.to_vec())
    }

    /// 读出响应中的错误：新版接口的 `Response.Error`，与旧版接口的 `code`、`codeDesc`
    fn tencent_check(&self, body: &[u8]) -> Result<()> {
        let parse_failed = |error: serde_json::Error| {
            self.task_error(
                "ClientError.ParseJsonError",
                &format!("Fail to parse json content: {}, because: {error}", String::from_utf8_lossy(body)),
            )
        };

        let payload: serde_json::Value = serde_json::from_slice(body).map_err(parse_failed)?;

        if let Some(failure) = payload.pointer("/Response/Error") {
            let code = failure.get("Code").and_then(|value| value.as_str()).unwrap_or_default();

            if !code.is_empty() {
                let message = failure.get("Message").and_then(|value| value.as_str()).unwrap_or_default();
                return Err(self.task_error(code, message));
            }
        }

        if let Some(code) = payload.get("code").and_then(|value| value.as_i64())
            && code != 0
        {
            let description = payload.get("codeDesc").and_then(|value| value.as_str()).unwrap_or_default();
            let message = payload.get("message").and_then(|value| value.as_str()).unwrap_or_default();

            return Err(self.task_error(description, message));
        }

        Ok(())
    }

    /// 从创建任务的响应中读出任务标识
    fn tencent_task_id(&self, body: &[u8], missing: &str) -> Result<String> {
        let created: Created = serde_json::from_slice(body).map_err(|error| {
            self.task_error(
                "ClientError.ParseJsonError",
                &format!("Fail to parse json content: {}, because: {error}", String::from_utf8_lossy(body)),
            )
        })?;

        match created.response.and_then(|response| response.task_id) {
            Some(id) if !id.is_empty() => Ok(id),
            _ => Err(Error::msg(missing)),
        }
    }

    pub(crate) async fn tencent_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let secret = self.tencent_secret()?;
        let (name, version) = self.tencent_model()?;
        self.tencent_endpoint()?;

        let hunyuan = name == "Hunyuan";
        let mut body = ImageTaskBody {
            sub_app_id: secret.app,
            model_name: name,
            model_version: version,
            file_infos: Vec::new(),
            prompt: &request.prompt,
            enhance_prompt: "Disabled",
            output_config: ImageOutput {
                storage_mode: "Temporary",
                resolution: (!hunyuan).then_some(request.resolution.as_str()),
                aspect_ratio: (!hunyuan).then_some(request.ratio.as_str()),
                output_image_count: 1,
                logo_add: "Disabled",
            },
            ext_info: None,
        };

        if hunyuan {
            let additional = serde_json::to_string(&serde_json::json!({"size": request.size()}))?;
            body.ext_info = Some(serde_json::to_string(&serde_json::json!({"AdditionalParameters": additional}))?);
        }

        for reference in &request.references {
            body.file_infos.push(ImageFile { kind: "Base64", base64: base64::engine::general_purpose::STANDARD.encode(reference) });
        }

        let response = self.tencent_call(&secret, "CreateAigcImageTask", &body).await?;
        let id = self.tencent_task_id(&response, NO_IMAGE)?;

        self.collect(ctx, &self.submitted(ctx, Task { id, ..Default::default() })).await
    }

    pub(crate) async fn tencent_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let secret = self.tencent_secret()?;
        let (name, version) = self.tencent_model()?;
        self.tencent_endpoint()?;

        let mut body = VideoTaskBody {
            sub_app_id: secret.app,
            model_name: name,
            model_version: version,
            file_infos: Vec::new(),
            prompt: &request.image.prompt,
            enhance_prompt: "Disabled",
            output_config: VideoOutput {
                storage_mode: "Temporary",
                duration: request.duration,
                resolution: request.image.resolution.to_uppercase(),
                aspect_ratio: &request.image.ratio,
                audio_generation: if request.sound { "Enabled" } else { "Disabled" },
                logo_add: "Disabled",
            },
        };

        for reference in &request.image.references {
            body.file_infos.push(VideoFile {
                kind: "Base64",
                category: "Image",
                base64: base64::engine::general_purpose::STANDARD.encode(reference),
                usage: "FirstFrame",
            });
        }

        let response = self.tencent_call(&secret, "CreateAigcVideoTask", &body).await?;
        let id = self.tencent_task_id(&response, NO_VIDEO)?;

        self.collect_video(ctx, &self.submitted(ctx, Task { id, ..Default::default() })).await
    }

    /// 等待云点播的生成任务结束并返回结果地址
    pub(crate) async fn tencent_await(&self, task: &Task) -> Result<(Vec<u8>, String)> {
        let secret = self.tencent_secret()?;
        self.tencent_endpoint()?;

        let video = self.kind == "video";
        let payload = DetailBody { task_id: &task.id, sub_app_id: secret.app };

        loop {
            let body = self.tencent_call(&secret, "DescribeTaskDetail", &payload).await?;

            let detail: Detail = serde_json::from_slice(&body).map_err(|error| {
                self.task_error(
                    "ClientError.ParseJsonError",
                    &format!("Fail to parse json content: {}, because: {error}", String::from_utf8_lossy(&body)),
                )
            })?;

            let Some(response) = detail.response else { return Err(Error::msg("腾讯云未返回任务状态")) };
            let Some(state) = response.status else { return Err(Error::msg("腾讯云未返回任务状态")) };

            match state.as_str() {
                "FINISH" => {
                    let task = if video { response.aigc_video_task } else { response.aigc_image_task };
                    let Some(task) = task else { return Err(Error::msg(if video { NO_VIDEO } else { NO_IMAGE })) };

                    if task.err_code.is_some_and(|code| code != 0) {
                        return Err(
                            self.task_error(task.err_code_ext.as_deref().unwrap_or_default(), task.message.as_deref().unwrap_or_default())
                        );
                    }

                    let address = task
                        .output
                        .and_then(|output| output.file_infos)
                        .and_then(|files| files.into_iter().next())
                        .and_then(|file| file.file_url)
                        .unwrap_or_default();

                    if address.is_empty() {
                        return Err(Error::msg("腾讯云任务完成但没有返回文件"));
                    }

                    return Ok((body, address));
                }
                "ABORTED" => return Err(self.task_error("ABORTED", "Task aborted")),
                "WAITING" | "PROCESSING" => {}
                other => return Err(Error::Message(format!("腾讯云返回了未知的任务状态 {other}"))),
            }

            wait_poll().await;
        }
    }
}

/// 官方 SDK 的 TC3-HMAC-SHA256 签名：只签 `content-type` 与 `host` 两个请求头，路径固定为 `/`
fn tc3_authorization(id: &str, key: &str, timestamp: i64, host: &str, payload: &[u8]) -> String {
    let date = OffsetDateTime::from_unix_timestamp(timestamp)
        .map_or_else(|_| "1970-01-01".to_owned(), |time| format!("{:04}-{:02}-{:02}", time.year(), time.month() as u8, time.day()));

    let canonical =
        format!("POST\n/\n\ncontent-type:application/json\nhost:{host}\n\ncontent-type;host\n{}", hex::encode(Sha256::digest(payload)));

    let scope = format!("{date}/{SERVICE}/tc3_request");
    let to_sign = format!("TC3-HMAC-SHA256\n{timestamp}\n{scope}\n{}", hex::encode(Sha256::digest(canonical.as_bytes())));

    let sign = |key: &[u8], message: &[u8]| {
        let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts keys of any length");
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    };

    let date_key = sign(format!("TC3{key}").as_bytes(), date.as_bytes());
    let service_key = sign(&date_key, SERVICE.as_bytes());
    let signing_key = sign(&service_key, b"tc3_request");

    format!(
        "TC3-HMAC-SHA256 Credential={id}/{scope}, SignedHeaders=content-type;host, Signature={}",
        hex::encode(sign(&signing_key, to_sign.as_bytes()))
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};
    use serde_json::json;

    const KEY: &str = "AKIDexample:secretkeyexample:1300000001";

    fn channel(base: &str, model: &str, kind: &str) -> Channel {
        Channel {
            provider: "tencent-vod".into(),
            kind: kind.into(),
            base_url: base.into(),
            api_key: KEY.into(),
            model: model.into(),
            ..Default::default()
        }
    }

    #[test]
    fn signature_matches_the_go_sdk() {
        let payload = br#"{"TaskId":"tk1","SubAppId":1300000001}"#;

        assert_eq!(
            tc3_authorization("AKIDexample", "secretkeyexample", 1797650273, "127.0.0.1:62246", payload),
            "TC3-HMAC-SHA256 Credential=AKIDexample/2026-12-19/vod/tc3_request, SignedHeaders=content-type;host, Signature=4bd80dfe85807ab6481a318e29a0d0922327cfe4df3a8e6acd1cf923dce85829"
        );
    }

    #[test]
    fn rejects_invalid_credentials_and_models() {
        let mut channel = channel("http://x", "Hunyuan:3.0", "image");

        channel.api_key = "a:b".into();
        assert_eq!(channel.tencent_secret().err().unwrap().to_string(), "腾讯云凭证格式应为 SecretId:SecretKey:SubAppId");

        for app in ["a:b:0", "a:b:x", "a:b:", "a:b:+5"] {
            channel.api_key = app.into();
            assert_eq!(channel.tencent_secret().err().unwrap().to_string(), "腾讯云 SubAppId 无效");
        }

        channel.model = "Hunyuan".into();
        assert!(channel.tencent_model().is_err());
        channel.model = ":3".into();
        assert!(channel.tencent_model().is_err());
        channel.model = "Kling:2.1:x".into();
        assert_eq!(channel.tencent_model().unwrap(), ("Kling", "2.1:x"));
    }

    #[test]
    fn request_bodies_match_the_go_sdk() {
        let hunyuan = ImageTaskBody {
            sub_app_id: 1300000001,
            model_name: "Hunyuan",
            model_version: "3.0",
            file_infos: vec![ImageFile { kind: "Base64", base64: "cmVm".into() }],
            prompt: "a cat",
            enhance_prompt: "Disabled",
            output_config: ImageOutput {
                storage_mode: "Temporary",
                resolution: None,
                aspect_ratio: None,
                output_image_count: 1,
                logo_add: "Disabled",
            },
            ext_info: Some(
                serde_json::to_string(&json!({"AdditionalParameters": serde_json::to_string(&json!({"size": "1024x768"})).unwrap()}))
                    .unwrap(),
            ),
        };

        assert_eq!(
            serde_json::to_string(&hunyuan).unwrap(),
            r#"{"SubAppId":1300000001,"ModelName":"Hunyuan","ModelVersion":"3.0","FileInfos":[{"Type":"Base64","Base64":"cmVm"}],"Prompt":"a cat","EnhancePrompt":"Disabled","OutputConfig":{"StorageMode":"Temporary","OutputImageCount":1,"LogoAdd":"Disabled"},"ExtInfo":"{\"AdditionalParameters\":\"{\\\"size\\\":\\\"1024x768\\\"}\"}"}"#
        );

        let video = VideoTaskBody {
            sub_app_id: 1300000001,
            model_name: "Kling",
            model_version: "2.1",
            file_infos: vec![VideoFile { kind: "Base64", category: "Image", base64: "ZmY=".into(), usage: "FirstFrame" }],
            prompt: "go",
            enhance_prompt: "Disabled",
            output_config: VideoOutput {
                storage_mode: "Temporary",
                duration: 5,
                resolution: "720P".into(),
                aspect_ratio: "9:16",
                audio_generation: "Enabled",
                logo_add: "Disabled",
            },
        };

        assert_eq!(
            serde_json::to_string(&video).unwrap(),
            r#"{"SubAppId":1300000001,"ModelName":"Kling","ModelVersion":"2.1","FileInfos":[{"Type":"Base64","Category":"Image","Base64":"ZmY=","Usage":"FirstFrame"}],"Prompt":"go","EnhancePrompt":"Disabled","OutputConfig":{"StorageMode":"Temporary","Duration":5,"Resolution":"720P","AspectRatio":"9:16","AudioGeneration":"Enabled","LogoAdd":"Disabled"}}"#
        );
    }

    #[tokio::test]
    async fn generates_an_image() {
        fast_waits();

        let mock = serve(|request| match request.headers.get("x-tc-action").map(String::as_str) {
            Some("CreateAigcImageTask") => Reply::json(200, json!({"Response": {"TaskId": "tk1", "RequestId": "r"}})),
            Some("DescribeTaskDetail") => {
                let host = request.headers.get("host").cloned().unwrap_or_default();
                Reply::json(200, json!({"Response": {"Status": "FINISH", "AigcImageTask": {"Output": {"FileInfos": [{"FileUrl": format!("http://{host}/f.png")}]}}}}))
            }
            _ => Reply::bytes(200, "DATA"),
        })
        .await;

        let request = ImageRequest {
            prompt: "a cat".into(),
            width: 1024,
            height: 768,
            ratio: "16:9".into(),
            resolution: "1K".into(),
            references: vec![b"ref".to_vec()],
            ..Default::default()
        };
        let result = channel(&mock.base, "Hunyuan:3.0", "image").tencent_image(&Ctx::default(), &request).await.unwrap();

        assert_eq!(result.data, b"DATA");

        let requests = mock.requests();
        assert_eq!(requests.len(), 3);
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/");
        assert_eq!(requests[0].headers["x-tc-version"], "2018-07-17");
        assert_eq!(requests[0].headers["x-tc-region"], "ap-guangzhou");
        assert_eq!(requests[0].headers["x-tc-language"], "zh-CN");
        assert_eq!(requests[0].headers["x-tc-requestclient"], "SDK_GO_1.3.221");
        assert!(requests[0].headers["authorization"].starts_with("TC3-HMAC-SHA256 Credential=AKIDexample/"));
        assert_eq!(requests[0].json()["ExtInfo"], r#"{"AdditionalParameters":"{\"size\":\"1024x768\"}"}"#);
        assert_eq!(requests[1].json(), json!({"TaskId": "tk1", "SubAppId": 1300000001u64}));
        assert_eq!(requests[2].path, "/f.png");
    }

    #[tokio::test]
    async fn generates_a_video_and_reports_failures() {
        fast_waits();

        let mock = serve(|request| match request.headers.get("x-tc-action").map(String::as_str) {
            Some("CreateAigcVideoTask") => Reply::json(200, json!({"Response": {"TaskId": "tk2"}})),
            Some("DescribeTaskDetail") => Reply::json(200, json!({"Response": {"Status": "FINISH", "AigcVideoTask": {"ErrCode": 5, "ErrCodeExt": "InputTextSensitiveContentDetected", "Message": "blocked"}}})),
            _ => Reply::bytes(200, "DATA"),
        })
        .await;

        let request = VideoRequest {
            image: ImageRequest { prompt: "go".into(), ratio: "9:16".into(), resolution: "720p".into(), ..Default::default() },
            duration: 5,
            sound: true,
            draft: false,
        };
        let error = channel(&mock.base, "Kling:2.1", "video").tencent_video(&Ctx::default(), &request).await.unwrap_err();

        let failure = error.api().unwrap();
        assert_eq!(failure.status_code, 400);
        assert_eq!(failure.reason, "blocked");
        assert_eq!(mock.requests()[0].json()["OutputConfig"]["Resolution"], "720P");
    }

    #[tokio::test]
    async fn converts_sdk_errors() {
        let mock = serve(|request| match request.body.len() {
            0..=40 => Reply::json(
                200,
                json!({"Response": {"Error": {"Code": "AuthFailure.SignatureFailure", "Message": "bad signature"}, "RequestId": "r"}}),
            ),
            _ => Reply::bytes(500, "boom"),
        })
        .await;

        let channel = channel(&mock.base, "Hunyuan:3.0", "image");
        let task = Task { id: "tk".into(), ..Default::default() };

        let error = channel.tencent_await(&task).await.unwrap_err();
        let failure = error.api().unwrap();

        assert_eq!(failure.reason, "bad signature");
        assert_eq!(failure.code, "AuthFailure.SignatureFailure");
        assert!(failure.unauthorized);

        let error = channel
            .tencent_image(&Ctx::default(), &ImageRequest { prompt: "a cat prompt long enough to pass".into(), ..Default::default() })
            .await
            .unwrap_err();
        let failure = error.api().unwrap();

        assert!(failure.reason.starts_with("Request fail with http status code: 500 Internal Server Error, with body: boom"));
    }

    #[tokio::test]
    async fn unknown_states_and_empty_results_fail() {
        for (response, expected) in [
            (json!({"Response": {"Status": "WEIRD"}}), "腾讯云返回了未知的任务状态 WEIRD"),
            (json!({"Response": {}}), "腾讯云未返回任务状态"),
            (json!({"Response": {"Status": "FINISH", "AigcImageTask": {}}}), "腾讯云任务完成但没有返回文件"),
            (json!({"Response": {"Status": "FINISH"}}), NO_IMAGE),
            (json!({"Response": {"Status": "ABORTED"}}), "Task aborted"),
        ] {
            let mock = serve(move |_| Reply::json(200, response.clone())).await;
            let error = channel(&mock.base, "Hunyuan:3.0", "image")
                .tencent_await(&Task { id: "t".into(), ..Default::default() })
                .await
                .unwrap_err();

            assert_eq!(error.api().map(|failure| failure.reason.clone()).unwrap_or_else(|| error.to_string()), expected);
        }
    }
}
