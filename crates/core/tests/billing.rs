//! 积分用量、账单、订单与邀请接口

mod common;

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::api::{
    Error,
    billing::{LogFilter, OrderRequest},
};

#[tokio::test]
async fn credit_logs_with_filters_and_export() {
    let mock = Mock::start(|request| match request.route() {
        "/api/credit-logs" => Canned::ok(json!({
            "items": [
                { "kind": "charge", "amount": -30, "balance": 70, "title": "Cat", "transcription": false, "model": "m1", "refunded": 10, "createdAt": "2026-05-01T08:00:00Z" },
                { "kind": "purchase", "amount": 100, "balance": 100, "title": "", "transcription": false, "model": "", "refunded": 0, "member": { "name": "Ann", "email": "a@x.com" }, "createdAt": "2026-04-01T08:00:00Z" }
            ],
            "total": 2, "pageSize": 8
        })),
        "/api/credit-logs/export" => Canned::ok(json!({ "items": null })),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();
    let filter = LogFilter { kind: Some("charge".into()), from: Some("2026-04-30T18:00:00+02:00".into()), ..Default::default() };

    let page = client.credit_logs(2, &filter).await.unwrap();
    assert_eq!((page.total, page.page_size, page.items[0].refunded), (2, 8, 10));
    assert_eq!(page.items[1].member.as_ref().unwrap().name, "Ann");
    let request = mock.last();
    assert_eq!(request.query("page").as_deref(), Some("2"));
    assert_eq!(request.query("kind").as_deref(), Some("charge"));
    assert_eq!(request.query("from").as_deref(), Some("2026-04-30T18:00:00+02:00"));
    assert!(request.query("to").is_none());

    assert!(client.export_credit_logs(&LogFilter::default()).await.unwrap().is_empty());
    assert_eq!(mock.last().path, "/api/credit-logs/export");
}

#[tokio::test]
async fn export_over_the_limit_is_a_status_error() {
    let mock = Mock::start(|_| {
        Canned::json(400, json!({ "message": "Export up to 10000 records at a time. Narrow the date range and try again." }))
    })
    .await;

    assert!(matches!(mock.client().export_credit_logs(&LogFilter::default()).await, Err(Error::Status { status: 400, .. })));
}

#[tokio::test]
async fn credit_lots_and_gifts() {
    let mock = Mock::start(|request| match request.route() {
        "/api/credit-lots" => Canned::ok(json!({
            "balance": 120, "available": 100, "frozen": 20, "general": 80, "restricted": 20, "other": 20,
            "nonExpiring": 50, "purchased": 70, "bonus": 10, "subscription": 0,
            "lots": [{ "source": "purchase", "bonus": false, "restricted": false, "category": "", "credits": 80, "granted": 100, "createdAt": "2026-05-01T08:00:00Z", "expiresAt": null, "frozen": false }],
            "categories": null
        })),
        "/api/gift-cards/redeem" if request.json()["code"] == "BAD" => Canned::json(400, json!({ "message": "This code is invalid" })),
        "/api/gift-cards/redeem" => Canned::ok(json!({ "restrictedCredits": 10, "freeCreditsByCategory": { "c": 10 }, "credits": 10, "balance": 130, "restricted": true })),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let lots = client.credit_lots().await.unwrap();
    assert_eq!((lots.balance, lots.non_expiring, lots.lots.len()), (120, 50, 1));
    assert!(lots.lots[0].expires_at.is_none() && lots.categories.is_empty());

    let gift = client.redeem_gift("GOOD").await.unwrap();
    assert_eq!((gift.credits, gift.balance, gift.restricted, gift.free_credits_by_category["c"]), (10, 130, true, 10));
    assert_eq!(mock.last().json(), json!({ "code": "GOOD" }));

    assert!(matches!(client.redeem_gift("BAD").await, Err(Error::Status { status: 400, message }) if message == "This code is invalid"));
}

#[tokio::test]
async fn orders_invoices_and_checkout() {
    let mock = Mock::start(|request| match (request.method.as_str(), request.route()) {
        ("GET", "/api/credit-orders") => Canned::ok(json!({
            "items": [{ "paymentId": "pi_1", "kind": "pack", "gift": false, "credits": 500, "price": 999, "discount": 0, "status": "paid", "createdAt": "2026-05-01T08:00:00Z", "paidAt": "2026-05-01T08:01:00Z" },
                      { "paymentId": "", "kind": "custom", "gift": true, "credits": 10, "price": 0, "discount": 100, "status": "refunded", "createdAt": "2026-05-02T08:00:00Z", "paidAt": null }],
            "total": 2, "pageSize": 8
        })),
        ("GET", "/api/invoices/pi_1") => Canned::bytes("application/pdf", b"%PDF"),
        ("GET", "/api/billing") => Canned::ok(json!({ "mode": "live", "directPaymentMethods": ["alipay"], "managedPayments": true })),
        ("POST", "/api/credit-orders") if request.json()["packId"] == 99 => Canned::json(410, json!({ "message": "The checkout has expired" })),
        ("POST", "/api/credit-orders") => Canned::json(201, json!({ "gift": false, "checkoutUrl": "https://pay.example/c/1", "credits": 500, "price": 999, "status": "pending", "balance": 10, "checkoutStatus": "open" })),
        ("POST", "/api/credit-orders/sync") => Canned::ok(json!({ "gift": false, "credits": 500, "price": 999, "status": "paid", "balance": 510, "checkoutStatus": "complete" })),
        _ => Canned::empty(404),
    })
    .await;
    let client = mock.client();

    let page = client.orders(1).await.unwrap();
    assert_eq!((page.total, page.items[0].price, page.items[1].paid_at.is_none()), (2, 999, true));
    assert_eq!(mock.last().path, "/api/credit-orders?page=1");

    let (bytes, content_type) = client.invoice("pi_1").await.unwrap();
    assert_eq!((bytes.as_slice(), content_type.as_deref()), (&b"%PDF"[..], Some("application/pdf")));

    let options = client.payment_options().await.unwrap();
    assert_eq!((options.mode.as_str(), options.direct_payment_methods.as_slice()), ("live", &["alipay".to_string()][..]));
    assert!(options.huifu_payment_methods.is_empty());

    let order = client.create_order(&OrderRequest::pack(3)).await.unwrap();
    assert_eq!(order.checkout_url.as_deref(), Some("https://pay.example/c/1"));
    let body = mock.last().json();
    assert_eq!((body["packId"].clone(), body["credits"].clone(), body["gift"].clone()), (json!(3), json!(0), json!(false)));
    assert_eq!(body["requestId"].as_str().unwrap().len(), 32);
    assert!(body.get("paymentMethod").is_none());

    let order = client.create_order(&OrderRequest { payment_method: "alipay".into(), ..OrderRequest::custom(200) }).await.unwrap();
    assert!(order.checkout_qr.is_none());
    assert_eq!(mock.last().json()["paymentMethod"], "alipay");

    assert!(matches!(client.create_order(&OrderRequest::pack(99)).await, Err(Error::Status { status: 410, .. })));

    let order = client.sync_order("cs_1").await.unwrap();
    assert_eq!((order.status.as_str(), order.balance), ("paid", 510));
    assert_eq!(mock.last().json(), json!({ "sessionId": "cs_1" }));
}
