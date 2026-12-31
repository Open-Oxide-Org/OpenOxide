//! A notification URL is typed by a user, so it must not reach the panel or its cloud's metadata,
//! and nothing read from it is handed back.

use app::services::notifications::{NotificationChannelConfig, probe_channel};
use app::services::outbound::{Reach, destination, reach};
use laravel::http::client;
use laravel::testing::prelude::*;

fn webhook(url: &str) -> NotificationChannelConfig {
    NotificationChannelConfig {
        webhook_url: Some(url.to_string()),
        ..Default::default()
    }
}

#[test]
fn addresses_are_sorted_by_where_they_lead() {
    for forbidden in [
        "127.0.0.1",
        "0.0.0.0",
        "169.254.169.254",
        "100.100.100.200",
        "168.63.129.16",
        "::1",
        "::",
        "fe80::1",
        "fd00:ec2::254",
        "::ffff:127.0.0.1",
        "64:ff9b::a9fe:a9fe",
    ] {
        assert_eq!(reach(forbidden.parse().unwrap()), Reach::Forbidden, "{forbidden}");
    }
    for private in ["10.0.0.1", "172.16.4.4", "192.168.1.10", "100.64.0.1", "fd12::1"] {
        assert_eq!(reach(private.parse().unwrap()), Reach::Private, "{private}");
    }
    for public in ["1.1.1.1", "203.0.113.9", "2606:4700::1111"] {
        assert_eq!(reach(public.parse().unwrap()), Reach::Public, "{public}");
    }
}

#[laravel::test]
async fn loopback_and_metadata_urls_are_refused_before_anything_is_sent(_app: Application) {
    let http = client::fake();
    for url in [
        "http://127.0.0.1:9000/hook",
        "http://2130706433/hook",
        "http://localhost/hook",
        "http://[::1]/hook",
        "http://[::ffff:127.0.0.1]/hook",
        "http://169.254.169.254/latest/meta-data/",
    ] {
        let error = probe_channel("custom", &webhook(url)).await.unwrap_err();
        assert!(error.contains("refused"), "{url}: {error}");
    }
    assert!(destination("file:///etc/passwd").await.is_err());
    http.assert_nothing_sent();
}

fn private_blocked() -> Application {
    app::testing::configure()
        .with_env("OUTBOUND_BLOCK_PRIVATE_NETWORKS", "true")
        .create()
}

#[laravel::test(app = private_blocked)]
async fn private_addresses_can_be_refused_too(_app: Application) {
    assert!(destination("http://10.0.0.5/hook").await.is_err());
    assert!(destination("https://1.1.1.1/hook").await.is_ok());
}

#[laravel::test]
async fn private_addresses_stay_reachable_by_default(_app: Application) {
    assert!(destination("http://10.0.0.5/hook").await.is_ok());
}

#[laravel::test]
async fn a_failed_response_body_is_not_handed_back(_app: Application) {
    let _http = client::fake().with("hooks.test/*", client::response().status(500).body("internal-s3cret"));
    let error = probe_channel("custom", &webhook("https://hooks.test/x"))
        .await
        .unwrap_err();
    assert!(error.contains("500"), "{error}");
    assert!(!error.contains("s3cret"), "{error}");
}
