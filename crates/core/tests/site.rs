//! 站点公共配置与启动读取

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{Error, site::LocaleMessage};

fn site(request: &common::Recorded) -> Canned {
    match request.route() {
        "/api/features" => Canned::ok(json!({ "features": ["canvas", "agent"] })),
        "/api/store" => Canned::ok(json!({
            "refreshAt": "2026-12-20T00:00:00Z",
            "packs": [{ "tagline": "Starter", "id": 1, "credits": 500, "bonus": 50, "price": 500, "discount": 10, "salePrice": 450, "validDays": 0, "bonusItems": null }],
            "custom": { "enabled": true, "price": 1, "discount": 0, "min": 100, "max": 10000, "step": 100, "validDays": 365, "bonusItems": [{ "percent": 5, "validDays": 30, "category": "" }] },
            "promotion": { "title": "Sale", "text": "-10%", "endsAt": null, "image": "", "locales": null },
            "dailyBonus": 0, "dailyCategory": ""
        })),
        "/api/campaign" => Canned::ok(json!({ "campaign": null })),
        "/api/support-links" => Canned::ok(json!({ "feedback": "https://f.example", "x": "", "discord": "", "youtube": "" })),
        "/api/announcements" => Canned::ok(
            json!({ "items": [{ "id": 3, "title": "Hi", "body": "b", "translations": null, "media": null, "startsAt": null, "endsAt": null, "publishedAt": "2026-12-01T00:00:00Z" }] }),
        ),
        "/api/help" => Canned::ok(
            json!({ "sections": [{ "slug": "start", "title": "Start", "translations": { "zh-CN": "开始" }, "articles": [{ "slug": "a", "title": "A", "body": "x", "translations": {} }] }] }),
        ),
        "/api/changelog" => Canned::ok(
            json!({ "items": [{ "slug": "s", "date": "2026-12-01", "tags": null, "title": "T", "body": "B", "translations": {}, "media": { "url": "/m", "format": "png", "width": 1, "height": 2, "bytes": 3 }, "published": true, "publishedAt": null, "updatedAt": "2026-12-01T00:00:00Z" }], "more": true, "latest": null }),
        ),
        "/api/locales/zh-CN" => {
            Canned::ok(json!({ "version": 4, "entries": { "a.b": "文案", "n": { "one": "1 个", "other": "{n} 个" } } }))
        }
        "/api/analytics" => Canned::ok(
            json!({ "websiteId": "w", "scriptUrl": "https://s", "googleConsentRequired": true, "sentry": { "dsn": "d", "environment": "prod", "release": "1" } }),
        ),
        "/api/health" => Canned::json(503, json!({ "status": "unavailable", "version": "1.2.3" })),
        "/api/models" => Canned::ok(
            json!([{ "id": "m", "kind": "image", "name": "M", "pricing": null, "capabilities": { "ratios": null, "resolutions": null, "maxReferences": 1 } }]),
        ),
        "/api/generation-availability" => Canned::ok(json!({ "available": true, "paused": false, "messages": {} })),
        "/api/enhancement" => Canned::ok(json!({ "available": true })),
        "/api/session" => Canned::ok(json!({ "id": 1, "email": "a@b.c", "name": "n", "credits": 5 })),
        _ => Canned::json(404, json!({ "message": "Not Found" })),
    }
}

#[tokio::test]
async fn public_configuration() {
    let mock = Mock::start(site).await;
    let client = mock.anonymous();

    assert_eq!(client.released_features().await.unwrap(), vec!["canvas", "agent"]);

    let store = client.store().await.unwrap();
    assert_eq!(store.packs[0].sale_price, 450);
    assert!(store.packs[0].bonus_items.is_empty());
    assert_eq!(store.custom.bonus_items[0].percent, 5);
    assert!(store.promotion.unwrap().locales.is_empty());
    assert_eq!(store.refresh_at.as_deref(), Some("2026-12-20T00:00:00Z"));

    assert!(client.campaign().await.unwrap().is_none());
    assert_eq!(client.support_links().await.unwrap().feedback, "https://f.example");

    let announcements = client.announcements().await.unwrap();
    assert_eq!((announcements[0].id, announcements[0].translations.len()), (3, 0));

    let help = client.help().await.unwrap();
    assert_eq!(help[0].translations["zh-CN"], "开始");
    assert_eq!(help[0].articles[0].slug, "a");

    let changelog = client.changelog(10, Some(5)).await.unwrap();
    assert!(changelog.more && changelog.latest.is_none());
    assert!(changelog.items[0].tags.is_empty());
    assert_eq!(changelog.items[0].media.as_ref().unwrap().height, 2);
    let request = mock.last();
    assert_eq!((request.query("offset").as_deref(), request.query("limit").as_deref()), (Some("10"), Some("5")));

    let pack = client.locale("zh-CN").await.unwrap();
    assert_eq!(pack.version, 4);
    assert_eq!(pack.entries["a.b"], LocaleMessage::Text("文案".into()));
    assert!(matches!(&pack.entries["n"], LocaleMessage::Forms(forms) if forms["one"] == "1 个"));

    let analytics = client.analytics().await.unwrap();
    assert!(analytics.google_consent_required);
    assert_eq!(analytics.sentry.unwrap().environment, "prod");

    // 数据库不可用时的 503 仍解析出状态
    let health = client.health().await.unwrap();
    assert!(!health.ok());
    assert_eq!(health.version, "1.2.3");

    assert!(mock.requests().iter().all(|request| request.header("cookie").is_none()));
}

#[tokio::test]
async fn startup_merges_and_tolerates_failures() {
    let mock = Mock::start(|request| if request.route() == "/api/store" { Canned::empty(500) } else { site(request) }).await;

    let startup = mock.client().startup().await;
    assert_eq!(startup.account.unwrap().email, "a@b.c");
    assert_eq!(startup.models.len(), 1);
    assert!(startup.store.is_none() && startup.enhancement);
    assert_eq!(startup.features, vec!["canvas", "agent"]);
    assert!(startup.availability.unwrap().available);

    let anonymous = mock.anonymous().startup().await;
    assert!(anonymous.account.is_none());
}

#[tokio::test]
async fn errors() {
    let mock = Mock::start(site).await;
    let client = mock.anonymous();

    assert!(matches!(client.locale("xx").await, Err(Error::Status { status: 404, .. })));
    assert!(matches!(client.public_file("//evil/x").await, Err(Error::Server(_))));

    let limited = Mock::start(|_| Canned::json(429, json!({ "message": "slow", "retryAfter": 9 }))).await;
    assert!(matches!(limited.anonymous().help().await, Err(Error::RateLimited { retry_after: Some(9), .. })));
}
