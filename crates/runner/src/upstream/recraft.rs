//! Recraft：按 Recraft 的接口生成图片

use serde_json::json;

use super::{Channel, Ctx, ImageRequest, ImageResult, Result, http::data_url, image::decode_image};

impl Channel {
    /// 按 Recraft 的接口生成一张图片：有参考图时第一张以图生图提交，与云端的适配一致
    pub(crate) async fn recraft_image(&self, _ctx: &Ctx, request: &ImageRequest) -> Result<ImageResult> {
        let mut path = "/images/generations";
        let mut payload =
            json!({"model": self.model, "prompt": request.prompt, "n": 1, "size": request.ratio, "response_format": "b64_json"});

        if let Some(reference) = request.references.first() {
            path = "/images/imageToImage";
            payload["image_url"] = data_url(reference).into();
            payload["strength"] = 0.5.into();
        }

        let body = self.json_post(path, &payload).await?;

        decode_image(&body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::upstream::testing::{Reply, serve};

    fn channel(base: &str) -> Channel {
        Channel {
            provider: "recraft".into(),
            kind: "image".into(),
            base_url: base.into(),
            api_key: "key".into(),
            model: "recraftv3".into(),
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn text_to_image_request() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let request = ImageRequest { prompt: "a cat".into(), ratio: "1:1".into(), ..Default::default() };

        let result = channel(&mock.base).recraft_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!(result.data, b"hello");
        assert_eq!(recorded.path, "/images/generations");
        assert_eq!(recorded.headers["authorization"], "Bearer key");
        assert_eq!(recorded.json(), json!({"model": "recraftv3", "prompt": "a cat", "n": 1, "size": "1:1", "response_format": "b64_json"}));
    }

    #[tokio::test]
    async fn image_to_image_uses_the_first_reference() {
        let mock = serve(|_| Reply::json(200, json!({"data": [{"b64_json": "aGVsbG8="}]}))).await;
        let request = ImageRequest {
            prompt: "p".into(),
            ratio: "1:1".into(),
            references: vec![b"\x89PNG\r\n\x1a\n".to_vec(), b"x".to_vec()],
            ..Default::default()
        };

        channel(&mock.base).recraft_image(&Ctx::default(), &request).await.unwrap();
        let recorded = &mock.requests()[0];

        assert_eq!(recorded.path, "/images/imageToImage");
        assert_eq!(recorded.json()["image_url"], "data:image/png;base64,iVBORw0KGgo=");
        assert_eq!(recorded.json()["strength"], 0.5);
    }
}
