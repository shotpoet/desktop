//! 更新检查：版本比较、安装包识别与 Release 读取

mod common;

use std::cmp::Ordering::{Equal, Greater, Less};

use common::{Canned, Mock};
use serde_json::json;
use shotpoet_core::update::{Arch, Error, Outcome, Package, Platform, Updater, Version, compare};

#[test]
fn version_comparison() {
    let cases = [
        ("1.2.3", "1.2.3", Equal),
        ("v1.2.4", "1.2.3", Greater),
        ("1.10.0", "1.9.9", Greater),
        ("1.2", "1.2.0", Equal),
        ("1.2.3+build5", "1.2.3", Equal),
        ("1.2.3-beta.1", "1.2.3", Less),
        ("1.2.3-beta.2", "1.2.3-beta.10", Less),
        ("1.2.3-alpha", "1.2.3-beta", Less),
        ("1.2.3-1", "1.2.3-alpha", Less),
        ("1.2.3-beta", "1.2.3-beta.1", Less),
        ("0.7.0", "0.8.0", Less),
    ];

    for (left, right, expected) in cases {
        assert_eq!(compare(left, right).unwrap(), expected, "{left} vs {right}");
    }

    for invalid in ["", "abc", "1.2.3.4", "1..3", "01.2.3", "1.2.3-", "1.2.x"] {
        assert!(Version::parse(invalid).is_none(), "{invalid}");
        assert!(matches!(compare(invalid, "1.0.0"), Err(Error::InvalidVersion(_))));
    }

    assert_eq!(Version::parse("v1.2.3-rc.1+x").unwrap().to_string(), "1.2.3-rc.1");
}

fn release() -> serde_json::Value {
    let asset = |name: &str| json!({ "name": name, "browser_download_url": format!("https://example.test/dl/{name}"), "size": 100, "content_type": "application/octet-stream", "state": "uploaded" });

    json!({
        "url": "https://api.github.com/repos/shotpoet/desktop-releases/releases/1",
        "html_url": "https://github.com/shotpoet/desktop-releases/releases/tag/v1.4.0",
        "tag_name": "v1.4.0", "name": "ShotPoet 1.4.0", "draft": false, "prerelease": false, "published_at": "2026-12-01T08:00:00Z",
        "body": "- New editor",
        "assets": [
            asset("latest-mac.yml"), asset("ShotPoet-1.4.0-arm64.dmg"), asset("ShotPoet-1.4.0-arm64-mac.zip"), asset("ShotPoet-1.4.0.dmg"),
            asset("ShotPoet-1.4.0.dmg.blockmap"), asset("ShotPoet-Setup-1.4.0.exe"), asset("ShotPoet-1.4.0.AppImage"), asset("ShotPoet-1.4.0-arm64.AppImage"),
            asset("shotpoet_1.4.0_amd64.deb"), asset("shotpoet_1.4.0_arm64.deb"),
        ]
    })
}

#[tokio::test]
async fn reads_latest_release() {
    let mock = Mock::start(|request| {
        assert_eq!(request.route(), "/repos/shotpoet/desktop-releases/releases/latest");
        assert!(request.header("cookie").is_none());
        Canned::ok(release())
    })
    .await;
    let updater = Updater::with_api(mock.url(), "shotpoet/desktop-releases");

    match updater.check("1.3.9").await.unwrap() {
        Outcome::Available(release) => {
            assert_eq!((release.version.as_str(), release.tag.as_str(), release.notes.as_str()), ("1.4.0", "v1.4.0", "- New editor"));

            let mac = release.asset_for(Platform::Mac, Arch::Arm64).unwrap();
            assert_eq!((mac.name.as_str(), mac.package), ("ShotPoet-1.4.0-arm64.dmg", Package::Dmg));
            assert_eq!(release.asset_for(Platform::Mac, Arch::X64).unwrap().name, "ShotPoet-1.4.0.dmg");
            assert_eq!(release.asset_for(Platform::Windows, Arch::X64).unwrap().name, "ShotPoet-Setup-1.4.0.exe");
            assert!(release.asset_for(Platform::Windows, Arch::Arm64).is_none());
            assert_eq!(release.asset_for(Platform::Linux, Arch::Arm64).unwrap().name, "ShotPoet-1.4.0-arm64.AppImage");
            assert_eq!(release.asset_for(Platform::Linux, Arch::X64).unwrap().package, Package::AppImage);
            assert!(release.assets.iter().any(|asset| asset.name.ends_with(".blockmap") && asset.platform == Platform::Other));
        }
        Outcome::UpToDate { .. } => panic!("expected an update"),
    }

    assert!(matches!(updater.check("1.4.0").await.unwrap(), Outcome::UpToDate { latest } if latest == "1.4.0"));
    assert!(matches!(updater.check("2.0.0").await.unwrap(), Outcome::UpToDate { .. }));
    assert!(matches!(updater.check("nonsense").await, Err(Error::InvalidVersion(_))));
}

#[tokio::test]
async fn failures() {
    let limited = Mock::start(|_| {
        Canned::json(403, json!({ "message": "API rate limit exceeded" }))
            .header("x-ratelimit-remaining", "0")
            .header("x-ratelimit-reset", "1766000000")
    })
    .await;
    assert!(matches!(
        Updater::with_api(limited.url(), "a/b").latest().await,
        Err(Error::RateLimited { reset: Some(1766000000), retry_after: None })
    ));

    let too_many = Mock::start(|_| Canned::json(429, json!({})).header("retry-after", "30")).await;
    assert!(matches!(Updater::with_api(too_many.url(), "a/b").latest().await, Err(Error::RateLimited { retry_after: Some(30), .. })));

    let missing = Mock::start(|_| Canned::json(404, json!({ "message": "Not Found" }))).await;
    assert!(matches!(Updater::with_api(missing.url(), "a/b").latest().await, Err(Error::NotFound)));

    let forbidden = Mock::start(|_| Canned::json(403, json!({ "message": "Forbidden" }))).await;
    assert!(
        matches!(Updater::with_api(forbidden.url(), "a/b").latest().await, Err(Error::Status { status: 403, message }) if message == "Forbidden")
    );

    let bad_tag = Mock::start(|_| Canned::ok(json!({ "tag_name": "nightly", "assets": null }))).await;
    assert!(matches!(Updater::with_api(bad_tag.url(), "a/b").latest().await, Err(Error::InvalidVersion(tag)) if tag == "nightly"));
}

#[tokio::test]
async fn reads_asset_digests() {
    let digest = "a".repeat(64);
    let mock = Mock::start(move |_| {
        Canned::ok(json!({
            "tag_name": "v1.4.0",
            "assets": [
                { "name": "ShotPoet-Setup-1.4.0.exe", "browser_download_url": "https://example.test/a", "size": 1, "digest": format!("sha256:{}", digest.to_uppercase()) },
                { "name": "ShotPoet-1.4.0.dmg", "browser_download_url": "https://example.test/b", "size": 1, "digest": null }
            ]
        }))
    })
    .await;
    let release = Updater::with_api(mock.url(), "a/b").latest().await.unwrap();

    assert_eq!(release.assets[0].sha256.as_deref(), Some("a".repeat(64).as_str()));
    assert_eq!(release.assets[1].sha256, None);
}
