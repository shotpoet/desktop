//! 可灵 Kling：图片与视频按提交路径加任务标识查询；`authorization` 为全部供应商共用的鉴权头

use base64::Engine as _;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;

use super::{
    Channel, Ctx, Error, ImageRequest, ImageResult, Result, Task, TaskResult, VideoRequest, VideoResult,
    task::{new_task, no_task_id},
};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Response {
    code: Option<i64>,
    message: Option<String>,
    data: Option<Data>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Data {
    task_id: Option<String>,
    task_status: Option<String>,
    task_status_msg: Option<String>,
    task_result: Option<Results>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Results {
    images: Option<Vec<Media>>,
    videos: Option<Vec<Media>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Media {
    url: Option<String>,
}

impl Channel {
    /// 鉴权头：Vidu 为 `Token`，fal 为 `Key`，可灵的 `AccessKey:SecretKey` 签成 JWT，其余为 `Bearer`
    pub(crate) fn authorization(&self) -> Result<String> {
        if self.api_key.is_empty() {
            return Ok(String::new());
        }

        match self.provider.as_str() {
            "vidu" => return Ok(format!("Token {}", self.api_key)),
            "fal" => return Ok(format!("Key {}", self.api_key)),
            _ => {}
        }

        if self.provider == "kling" && self.api_key.contains(':') {
            let (access, secret) = self.api_key.split_once(':').unwrap_or_default();

            if access.is_empty() || secret.is_empty() {
                return Err(Error::msg("可灵凭证格式应为 AccessKey:SecretKey"));
            }

            let url_safe = base64::engine::general_purpose::URL_SAFE_NO_PAD;
            let header = url_safe.encode(r#"{"alg":"HS256","typ":"JWT"}"#);
            let now = time::OffsetDateTime::now_utc().unix_timestamp();
            let payload = serde_json::to_vec(&serde_json::json!({"iss": access, "exp": now + 1800, "nbf": now - 5}))?;
            let unsigned = format!("{header}.{}", url_safe.encode(payload));
            let mut signature = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).map_err(|error| Error::msg(error.to_string()))?;

            signature.update(unsigned.as_bytes());

            return Ok(format!("Bearer {unsigned}.{}", url_safe.encode(signature.finalize().into_bytes())));
        }

        Ok(format!("Bearer {}", self.api_key))
    }

    fn kling_task_id(&self, body: &[u8]) -> Result<String> {
        let response: Response = serde_json::from_slice(body)?;
        let code = response.code.unwrap_or_default();

        if code != 0 {
            return Err(self.task_error(&code.to_string(), response.message.as_deref().unwrap_or_default()));
        }

        match response.data.and_then(|data| data.task_id) {
            Some(id) if !id.is_empty() => Ok(id),
            _ => Err(no_task_id()),
        }
    }

    /// 读出受理响应中的任务标识，查询路径为提交路径加任务标识
    fn kling_task(&self, body: &[u8], path: &str) -> Result<Task> {
        let id = self.kling_task_id(body)?;

        new_task(&id, &format!("{path}/%s"))
    }

    pub(crate) async fn kling_image(&self, ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut path = "/images/generations";
        let mut payload = json!({"model_name": self.model, "prompt": request.prompt, "n": 1, "aspect_ratio": request.ratio, "resolution": request.resolution.to_lowercase()});

        if self.model.contains("omni") || self.model.contains("image-o1") {
            path = "/images/omni-image";
            payload["result_type"] = json!("single");
            payload["image_list"] =
                request.references.iter().map(|reference| json!({"image": encode(reference)})).collect::<Vec<Value>>().into();
        } else if let Some(first) = request.references.first() {
            payload["image"] = json!(encode(first));
            payload["image_reference"] = json!("subject");
        }

        let body = self.json_post(path, &payload).await?;
        let task = self.kling_task(&body, path)?;

        self.collect(ctx, &self.submitted(ctx, task)).await
    }

    pub(crate) async fn kling_video(&self, ctx: &Ctx, request: &VideoRequest) -> Result<VideoResult> {
        let image = &request.image;
        let mut path = "/videos/text2video";
        let mode = if image.resolution == "1080p" { "pro" } else { "std" };
        let sound = if request.sound { "on" } else { "off" };
        let mut payload = json!({"model_name": self.model, "prompt": image.prompt, "mode": mode, "sound": sound, "duration": request.duration.to_string(), "aspect_ratio": image.ratio});

        if let Some(first) = image.references.first() {
            path = "/videos/image2video";
            payload["image"] = json!(encode(first));
            payload.as_object_mut().map(|map| map.remove("aspect_ratio"));
        }

        let body = self.json_post(path, &payload).await?;
        let task = self.kling_task(&body, path)?;

        self.collect_video(ctx, &self.submitted(ctx, task)).await
    }
}

fn encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub(crate) fn decode_kling_task(body: &[u8]) -> Result<TaskResult> {
    let response: Response = serde_json::from_slice(body)?;
    let code = response.code.unwrap_or_default();
    let data = response.data.unwrap_or_default();

    let mut result = TaskResult {
        status: data.task_status.unwrap_or_default(),
        code: code.to_string(),
        reason: data.task_status_msg.unwrap_or_default(),
        ..Default::default()
    };

    if code != 0 {
        result.status = "failed".to_owned();
        result.reason = response.message.unwrap_or_default();
    }

    let results = data.task_result.unwrap_or_default();

    if let Some(first) = results.images.and_then(|images| images.into_iter().next()) {
        result.address = first.url.unwrap_or_default();
    }

    if let Some(first) = results.videos.and_then(|videos| videos.into_iter().next()) {
        result.address = first.url.unwrap_or_default();
    }

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, fast_waits, serve};

    fn channel(base: &str, model: &str) -> Channel {
        Channel { provider: "kling".into(), base_url: base.into(), api_key: "sk-test".into(), model: model.into(), ..Default::default() }
    }

    #[test]
    fn decodes_task_states() {
        let task =
            decode_kling_task(br#"{"code":0,"data":{"task_status":"succeed","task_result":{"videos":[{"url":"https://x/v.mp4"}]}}}"#)
                .unwrap();
        assert_eq!((task.status.as_str(), task.address.as_str(), task.code.as_str()), ("succeed", "https://x/v.mp4", "0"));

        let task = decode_kling_task(br#"{"code":0,"data":{"task_status":"succeed","task_result":{"images":[{"url":"i"}]}}}"#).unwrap();
        assert_eq!(task.address, "i");

        let task = decode_kling_task(br#"{"code":0,"data":{"task_status":"failed","task_status_msg":"nsfw"}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.reason.as_str()), ("failed", "nsfw"));

        let task =
            decode_kling_task(br#"{"code":1200,"message":"bad param","data":{"task_status":"processing","task_status_msg":"x"}}"#).unwrap();
        assert_eq!((task.status.as_str(), task.code.as_str(), task.reason.as_str()), ("failed", "1200", "bad param"));
    }

    #[test]
    fn task_id_errors() {
        let channel = channel("http://x", "m");

        assert_eq!(channel.kling_task_id(br#"{"code":0,"data":{"task_id":"t"}}"#).unwrap(), "t");
        assert_eq!(channel.kling_task_id(br#"{"code":0,"data":{}}"#).unwrap_err().to_string(), "上游未返回任务 ID");

        let error = channel.kling_task_id(br#"{"code":1101,"message":"account balance not enough"}"#).unwrap_err();
        let failure = error.api().unwrap();
        assert_eq!((failure.status_code, failure.reason.as_str()), (400, "account balance not enough"));
    }

    #[tokio::test]
    async fn video_requests() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"MP4".to_vec())).await;
        let address = format!("{}/v.mp4", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"code": 0, "data": {"task_id": "k1"}})),
            _ => Reply::json(200, json!({"code": 0, "data": {"task_status": "succeed", "task_result": {"videos": [{"url": address}]}}})),
        })
        .await;

        let mut image = ImageRequest { prompt: "p".into(), ratio: "16:9".into(), resolution: "1080p".into(), ..Default::default() };
        let result = channel(&mock.base, "kling-v2-5-turbo")
            .kling_video(&Ctx::default(), &VideoRequest { image: image.clone(), duration: 5, sound: true, ..Default::default() })
            .await
            .unwrap();

        assert_eq!(result.data, b"MP4");

        image.references = vec![b"hello".to_vec()];
        image.resolution = "720p".into();
        channel(&mock.base, "kling-v2-5-turbo")
            .kling_video(&Ctx::default(), &VideoRequest { image, duration: 10, ..Default::default() })
            .await
            .unwrap();

        let sent = mock.requests();
        assert_eq!(sent[0].path, "/videos/text2video");
        assert_eq!(
            sent[0].json(),
            json!({"model_name": "kling-v2-5-turbo", "prompt": "p", "mode": "pro", "sound": "on", "duration": "5", "aspect_ratio": "16:9"})
        );
        assert_eq!(sent[1].path, "/videos/text2video/k1");
        assert!(sent[0].headers["authorization"].starts_with("Bearer "));

        let second = sent.iter().find(|item| item.path == "/videos/image2video").unwrap();
        assert_eq!(
            second.json(),
            json!({"model_name": "kling-v2-5-turbo", "prompt": "p", "mode": "std", "sound": "off", "duration": "10", "image": "aGVsbG8="})
        );
        assert!(sent.iter().any(|item| item.path == "/videos/image2video/k1"));
    }

    #[tokio::test]
    async fn image_requests() {
        fast_waits();

        let files = serve(|_| Reply::bytes(200, b"PNG".to_vec())).await;
        let address = format!("{}/a.png", files.base);
        let mock = serve(move |request| match request.method.as_str() {
            "POST" => Reply::json(200, json!({"code": 0, "data": {"task_id": "k2"}})),
            _ => Reply::json(200, json!({"code": 0, "data": {"task_status": "succeed", "task_result": {"images": [{"url": address}]}}})),
        })
        .await;

        let request = ImageRequest {
            prompt: "p".into(),
            ratio: "1:1".into(),
            resolution: "2K".into(),
            references: vec![b"a".to_vec(), b"b".to_vec()],
            ..Default::default()
        };

        assert_eq!(channel(&mock.base, "kling-v2-1").kling_image(&Ctx::default(), &request).await.unwrap().data, b"PNG");
        channel(&mock.base, "kling-image-o1").kling_image(&Ctx::default(), &request).await.unwrap();

        let sent = mock.requests();
        assert_eq!(sent[0].path, "/images/generations");
        assert_eq!(
            sent[0].json(),
            json!({"model_name": "kling-v2-1", "prompt": "p", "n": 1, "aspect_ratio": "1:1", "resolution": "2k", "image": "YQ==", "image_reference": "subject"})
        );

        let omni = sent.iter().find(|item| item.path == "/images/omni-image").unwrap();
        assert_eq!(
            omni.json(),
            json!({"model_name": "kling-image-o1", "prompt": "p", "n": 1, "aspect_ratio": "1:1", "resolution": "2k", "result_type": "single", "image_list": [{"image": "YQ=="}, {"image": "Yg=="}]})
        );
        assert!(sent.iter().any(|item| item.path == "/images/omni-image/k2"));
    }
}
