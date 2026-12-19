//! 邀请接口

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::Error;

#[tokio::test]
async fn referral_pages_and_codes() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/referral") => Canned::ok(json!({
            "enabled": true, "minimumPayment": 500, "delayDays": 7, "validDays": 30, "giftEligible": false, "monthlyLimit": 10, "code": "ADA", "reward": 50,
            "items": [{ "status": "granted", "dueAt": "2026-05-08T00:00:00Z", "email": "bo***@x.com", "joinedAt": "2026-05-01T00:00:00Z", "reward": 50, "rewardedAt": "2026-05-08T00:00:00Z" },
                      { "status": "", "dueAt": null, "email": "cy***@x.com", "joinedAt": "2026-05-02T00:00:00Z", "reward": 0, "rewardedAt": null }],
            "total": 2
        })),
        ("GET", "/api/campaign/invites") => Canned::ok(json!({
            "code": "ADA", "credited": 1, "earned": 20, "limit": 5, "left": 4, "total": 1, "page": 1, "pageSize": 10,
            "items": [{ "email": "bo***@x.com", "joinedAt": "2026-05-01T00:00:00Z", "firstLoginAt": null, "loggedIn": false, "status": "pending", "credits": 0 }]
        })),
        ("PUT", "/api/referral/code") if request.json()["code"] == "taken" => Canned::json(400, json!({ "message": "This code is taken" })),
        ("PUT", "/api/referral/code") => Canned::ok(json!({ "code": "NEWCODE" })),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let referral = client.referral(2).await.unwrap();
    assert_eq!(mock.last().path, "/api/referral?page=2");
    assert_eq!((referral.code.as_str(), referral.reward, referral.items.len()), ("ADA", 50, 2));
    assert!(referral.items[1].due_at.is_none() && referral.items[0].rewarded_at.is_some());

    let invites = client.campaign_invites(1).await.unwrap();
    assert_eq!((invites.left, invites.page_size, invites.items[0].logged_in), (4, 10, false));

    assert_eq!(client.set_invite_code("newcode").await.unwrap(), "NEWCODE");
    assert_eq!(mock.last().json(), json!({ "code": "newcode" }));
    assert!(
        matches!(client.set_invite_code("taken").await, Err(Error::Status { status: 400, message }) if message == "This code is taken")
    );
}
