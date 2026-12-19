//! 模型目录与生成开放状态

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{
    Error,
    models::{Catalog, InputCounts, InputMode, Kind, default_model, pricing_key},
};

fn catalog() -> serde_json::Value {
    json!([
        {
            "id": "seedance-2", "kind": "video", "name": "Seedance 2", "icon": { "url": "/api/brands/icon?key=a1", "mono": true },
            "description": "", "new": true, "subscription": false, "freeCredits": true, "freeCategories": ["cat1"], "freeTiers": { "cat1": ["720p"] },
            "default": true, "pricing": { "480p": 3, "720p": 6 }, "inputPricing": { "video": { "720p": 9 } },
            "capabilities": { "ratios": ["16:9", "auto"], "resolutions": ["480p", "720p"], "durations": [4, 5], "maxReferences": 9, "sound": "optional" },
            "capabilitiesByInput": {
                "video": { "ratios": ["16:9"], "resolutions": ["720p"], "maxReferences": 9, "maxVideos": 3, "maxAudios": 3, "videoSeconds": true },
                "image": { "ratios": null, "resolutions": ["720p"], "maxReferences": 1 }
            }
        },
        {
            "id": "gpt-image", "kind": "image", "name": "GPT Image", "icon": null, "description": "d", "new": false, "subscription": true,
            "default": false, "pricing": { "1K:low": 2, "1K:high": 8 }, "inputPricing": null,
            "capabilities": { "ratios": ["1:1"], "resolutions": ["1K"], "maxReferences": 4, "qualities": ["low", "high", "xhigh"] },
            "capabilitiesByInput": null, "referenceCredits": 1, "imageToImage": true
        }
    ])
}

#[tokio::test]
async fn models_parse_and_price() {
    let mock = Mock::start(|_| Canned::ok(catalog()).header("ETag", "\"v7\"")).await;
    let client = mock.anonymous();

    let models = client.models().await.unwrap();
    assert_eq!(models.len(), 2);
    assert!(mock.last().header("cookie").is_none());

    let video = &models[0];
    assert_eq!(video.kind, Kind::Video);
    assert!(video.is_new && video.is_default && video.free_credits);
    assert_eq!(video.icon.as_ref().unwrap().url, "/api/brands/icon?key=a1");
    // 单独定价的生成方式取单独单价，其余取基础单价
    assert_eq!(video.unit_price("720p", InputMode::Video), Some(9));
    assert_eq!(video.unit_price("720p", InputMode::Text), Some(6));
    assert_eq!(video.unit_price("1080p", InputMode::Text), None);
    assert_eq!(video.starting_price(), Some(3));
    assert_eq!(video.video_cost("720p", "", 5, 1, InputMode::Video, 10), (5 + 10) * 9);
    assert_eq!(video.video_cost("720p", "", 5, 2, InputMode::Text, 10), 2 * 5 * 6);
    assert_eq!(video.free_categories_of("720p"), vec!["cat1"]);
    assert!(video.free_categories_of("480p").is_empty());

    // 文生沿用图生的参数，没有分方式参数时取整体参数
    assert_eq!(video.capabilities_of(Some(InputMode::Text)).max_references, 1);
    assert_eq!(video.capabilities_of(Some(InputMode::Video)).max_videos, 3);
    assert_eq!(video.capabilities_of(None).durations, vec![4, 5]);
    assert!(video.capabilities_by_input[&InputMode::Image].ratios.is_empty());

    let image = &models[1];
    assert!(image.icon.is_none() && image.input_pricing.is_empty() && image.capabilities_by_input.is_empty());
    assert_eq!(image.reference_credits, Some(1));
    assert_eq!(image.qualities_of("1K", &image.capabilities), vec!["low", "high"]);
    assert_eq!(image.image_cost("1K", "high", 3, InputMode::Text), 24);
    assert_eq!(pricing_key("2K", "medium"), "2K:medium");
    assert_eq!(default_model(&models, Kind::Image).unwrap().id, "gpt-image");
    assert_eq!(default_model(&models, Kind::Video).unwrap().id, "seedance-2");

    assert_eq!(InputMode::of(Kind::Video, InputCounts { references: 2, end_frame: true, ..Default::default() }), InputMode::Frames);
    assert_eq!(InputMode::of(Kind::Image, InputCounts { references: 2, end_frame: true, ..Default::default() }), InputMode::Reference);
    assert_eq!(InputMode::of(Kind::Video, InputCounts { audios: 1, ..Default::default() }), InputMode::Video);
}

#[tokio::test]
async fn catalog_conditional_read() {
    let mock = Mock::start(|request| match request.header("if-none-match") {
        Some("\"v7\"") => Canned::empty(304),
        _ => Canned::ok(catalog()).header("ETag", "\"v7\""),
    })
    .await;
    let client = mock.anonymous();

    let etag = match client.models_if_changed(None).await.unwrap() {
        Catalog::Fresh { models, etag } => {
            assert_eq!(models.len(), 2);
            etag.unwrap()
        }
        Catalog::NotModified => panic!("expected fresh"),
    };

    assert!(matches!(client.models_if_changed(Some(&etag)).await.unwrap(), Catalog::NotModified));
}

#[tokio::test]
async fn availability_enhancement_and_icon() {
    let mock = Mock::start(|request| match request.route() {
        "/api/generation-availability" => Canned::ok(json!({ "available": false, "paused": true, "messages": { "en": "Maintenance" } })),
        "/api/enhancement" => Canned::ok(json!({ "available": true })),
        "/api/models/seedance-2/icon" => Canned::bytes("image/svg+xml", b"<svg/>"),
        _ => Canned::json(404, json!({ "message": "Not Found" })),
    })
    .await;
    let client = mock.anonymous();

    let state = client.generation_availability().await.unwrap();
    assert!(!state.available && state.paused);
    assert_eq!(state.messages["en"], "Maintenance");
    assert!(client.enhancement_available().await.unwrap());

    let (bytes, content_type) = client.model_icon("seedance-2", Some("k 1")).await.unwrap();
    assert_eq!((bytes.as_slice(), content_type.as_deref()), (&b"<svg/>"[..], Some("image/svg+xml")));
    assert_eq!(mock.last().query("key").as_deref(), Some("k 1"));
}

#[tokio::test]
async fn errors() {
    let mock = Mock::start(|_| Canned::json(404, json!({ "message": "Not Found" }))).await;
    let client = mock.client();

    assert!(matches!(client.model_icon("nope", None).await, Err(Error::Status { status: 404, .. })));
    assert!(matches!(client.models().await, Err(Error::Status { status: 404, .. })));
    // 公共接口不会因 401 清除本机会话
    let denied = Mock::start(|_| Canned::empty(401)).await;
    let client = denied.client();
    assert!(client.models().await.is_err());
    assert!(client.has_session());
}
