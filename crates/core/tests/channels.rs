mod common;

use std::collections::BTreeMap;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::{
    api::{
        Error,
        channels::{ChannelInput, KeyState, OwnModelInput, OwnModelSpec, own_channel_models},
    },
    credentials::Entry,
};

fn channel() -> serde_json::Value {
    json!({ "key": "c1", "name": "ark", "provider": "ark", "baseUrl": "https://ark.example/api/v3", "model": "seedance", "upstreamModel": "", "enabled": true, "createdAt": "2026-01-01T00:00:00Z" })
}

#[tokio::test]
async fn channels_metadata_only() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/agent/channels") => Canned::ok(json!([channel()])),
        ("GET", "/api/agent/channels/providers") => Canned::ok(json!([{ "id": "ark", "name": "Ark", "baseUrl": "https://ark.example", "documentation": "", "credential": "key", "balance": false, "upstreamModel": true, "models": null }])),
        ("GET", "/api/agent/channels/models") => Canned::ok(json!({ "ark": ["seedance"], "x": null })),
        ("POST", "/api/agent/channels") => Canned::ok(channel()),
        ("PATCH", "/api/agent/channels/c1") => Canned::ok(channel()),
        ("DELETE", "/api/agent/channels/c1") => Canned::empty(204),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let channels = client.channels().await.unwrap();
    assert_eq!(channels[0].upstream_model, "");
    let providers = client.channel_providers().await.unwrap();
    assert!(providers[0].models.is_empty() && providers[0].upstream_model);
    assert_eq!(client.channel_models().await.unwrap()["x"], Vec::<String>::new());

    let input = ChannelInput {
        name: "ark".into(),
        provider: "ark".into(),
        model: "seedance".into(),
        base_url: "https://ark.example/api/v3".into(),
        upstream_model: String::new(),
        enabled: None,
    };
    client.create_channel(&input).await.unwrap();
    let request = mock.last();
    assert_eq!(
        request.json(),
        json!({ "name": "ark", "provider": "ark", "model": "seedance", "baseUrl": "https://ark.example/api/v3", "upstreamModel": "" })
    );
    assert!(!request.text().to_lowercase().contains("apikey"));

    client.update_channel("c1", &ChannelInput::toggled(&channels[0], false)).await.unwrap();
    assert_eq!(mock.last().json()["enabled"], false);
    client.delete_channel("c1").await.unwrap();
}

#[tokio::test]
async fn own_models_and_key_state() {
    let mock = Mock::start(|request| match request.method.as_str() {
        "GET" => Canned::ok(json!([{ "key": "m1", "id": "own:m1", "name": "wan", "provider": "dashscope", "baseUrl": "https://d.example", "upstreamModel": "wan2.7", "spec": { "modes": ["text"], "ratios": ["16:9"], "resolutions": ["720p"], "durations": [5], "sound": "optional" }, "enabled": true, "createdAt": "x" }])),
        _ => Canned::json(400, json!({ "message": "invalid model" })),
    })
    .await;
    let client = mock.client();

    let models = client.own_models().await.unwrap();
    assert_eq!((models[0].spec.max_references, models[0].spec.sound.as_str()), (0, "optional"));

    let input = OwnModelInput {
        name: "wan".into(),
        provider: "dashscope".into(),
        base_url: "u".into(),
        upstream_model: "w".into(),
        spec: OwnModelSpec { modes: vec!["text".into()], ..Default::default() },
        enabled: None,
    };
    let failure = client.create_own_model(&input).await;
    assert!(matches!(failure, Err(Error::Status { status: 400, ref message }) if message == "invalid model"));
    assert_eq!(mock.last().json()["spec"], json!({ "modes": ["text"], "ratios": [], "resolutions": [], "durations": [] }));

    let channels = client.channels().await;
    assert!(channels.is_ok());

    let mut saved = BTreeMap::new();
    assert_eq!(models[0].key_state(&saved), KeyState::Missing);
    saved.insert("m1".to_owned(), Entry { provider: "dashscope".into(), base_url: "https://d.example".into(), ..Default::default() });
    assert_eq!(models[0].key_state(&saved), KeyState::Saved);
    saved.get_mut("m1").unwrap().rejected = true;
    assert_eq!(models[0].key_state(&saved), KeyState::Stale);
    assert_eq!(own_channel_models(&[], &models), vec!["own:m1".to_owned()]);
}
