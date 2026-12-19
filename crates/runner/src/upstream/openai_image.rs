//! OpenAI Images API：没有参考图时生成，有参考图时以表单编辑

use reqwest::{Method, multipart};
use serde_json::json;

use super::{
    Channel, Ctx, Error, ImageRequest, ImageResult, Result,
    http::{client, media_type},
    image::{MAX_IMAGE_RESPONSE, decode_image},
};

impl Channel {
    /// 按 OpenAI Images API 生成一张图片：没有参考图时 `POST /images/generations`，有参考图时以表单 `POST /images/edits`，参考图按顺序作为 `image[]`；
    /// 字段与云端经官方 SDK 发出的请求一致，兼容这套接口的中转与自部署服务同样适用
    pub(crate) async fn openai_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let size = request.size();

        if request.references.is_empty() {
            let mut payload = json!({"model": self.model, "prompt": request.prompt, "n": 1});

            if !size.is_empty() {
                payload["size"] = size.into();
            }

            let body = self.json_post("/images/generations", &payload).await?;

            return decode_image(&body).await;
        }

        let mut form = multipart::Form::new().text("model", self.model.clone()).text("prompt", request.prompt.clone()).text("n", "1");

        if !size.is_empty() {
            form = form.text("size", size);
        }

        for (index, reference) in request.references.iter().enumerate() {
            let (content_type, mut extension) = media_type(reference);

            if extension.is_empty() {
                extension = ".png";
            }

            let part = multipart::Part::bytes(reference.clone())
                .file_name(format!("reference-{}{extension}", index + 1))
                .mime_str(&content_type)
                .map_err(|error| Error::msg(error.to_string()))?;

            form = form.part("image[]", part);
        }

        let body = self.send(client().request(Method::POST, self.endpoint("/images/edits")).multipart(form), MAX_IMAGE_RESPONSE).await?;

        decode_image(&body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, serve};

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "openai".into(),
            kind: "image".into(),
            base_url: base.into(),
            api_key: "key".into(),
            model: "gpt-image-1".into(),
            ..Default::default()
        }
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

    #[tokio::test]
    async fn generates_without_references() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8=", "revised_prompt": "r"}]}))).await;
        let request = ImageRequest { prompt: "p".into(), width: 1024, height: 1536, ..Default::default() };

        let result = channel(&mock.base).openai_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!((result.data.as_slice(), result.revised_prompt.as_str()), (b"hello".as_slice(), "r"));
        assert_eq!(recorded.path, "/images/generations");
        assert_eq!(recorded.json(), json!({"model": "gpt-image-1", "prompt": "p", "n": 1, "size": "1024x1536"}));

        let request = ImageRequest { prompt: "p".into(), ..Default::default() };
        channel(&mock.base).openai_image(&Ctx::default(), &request).await.unwrap();
        assert_eq!(mock.requests()[1].json(), json!({"model": "gpt-image-1", "prompt": "p", "n": 1}));
    }

    #[tokio::test]
    async fn edits_with_a_form() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let request = ImageRequest {
            prompt: "p".into(),
            width: 512,
            height: 512,
            references: vec![PNG.to_vec(), b"plain".to_vec()],
            ..Default::default()
        };

        channel(&mock.base).openai_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];
        let text = recorded.text();

        assert_eq!(recorded.path, "/images/edits");
        assert!(recorded.headers["content-type"].starts_with("multipart/form-data; boundary="));
        assert_eq!(recorded.headers["authorization"], "Bearer key");

        for expected in [
            "name=\"model\"\r\n\r\ngpt-image-1",
            "name=\"prompt\"\r\n\r\np",
            "name=\"n\"\r\n\r\n1",
            "name=\"size\"\r\n\r\n512x512",
            "name=\"image[]\"; filename=\"reference-1.png\"\r\nContent-Type: image/png",
            "name=\"image[]\"; filename=\"reference-2.png\"\r\nContent-Type: text/plain; charset=utf-8",
        ] {
            assert!(text.contains(expected), "{expected} not in {text}");
        }

        assert!(text.find("name=\"n\"").unwrap() < text.find("name=\"size\"").unwrap());
        assert!(text.find("name=\"size\"").unwrap() < text.find("reference-1").unwrap());
    }

    #[tokio::test]
    async fn upstream_errors_carry_the_reason() {
        let mock = serve(|_| Reply::json(401, json!({"error": {"message": "bad credentials", "code": "invalid_api_key"}}))).await;
        let error = channel(&mock.base).openai_image(&Ctx::default(), &ImageRequest::default()).await.unwrap_err();

        assert_eq!(error.to_string(), "上游返回 401：bad credentials");
        assert!(super::super::credential_rejected(&error));
    }
}
