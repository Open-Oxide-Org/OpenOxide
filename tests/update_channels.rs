//! The Stable / Beta update channel: what is persisted, what each channel fetches and trusts, and
//! who may change it.

use app::models::User;
use app::services::update::channel::{RELEASES_API, STABLE_FEED, effective_channel};
use app::services::update::journal::unix_now;
use app::services::update::release::{self, Manifest};
use app::services::update::{Store, UpdateChannel};
use laravel::http::client;
use laravel::testing::prelude::*;
use serde_json::json;

// Test-only keys; nothing real trusts them.
const PRIVATE_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEINyKKho4RYxu1GmXZs1gKw/OOibPII2XcQD1LX92Zkmd\n-----END PRIVATE KEY-----\n";
const PUBLIC_KEY: &str = "MCowBQYDK2VwAyEAYyvQUNBDu9UsUwbbEwEJKePeQ9fctk2uaNuUkXnm13M=";
const OTHER_PRIVATE_KEY: &str = "-----BEGIN PRIVATE KEY-----\nMC4CAQAwBQYDK2VwBCIEILGyTOfm2cSs9ZZLRA+Pno/1LvDEDaM11dkLkJzoULW6\n-----END PRIVATE KEY-----\n";

fn update_dir() -> String {
    tempfile::tempdir().unwrap().keep().to_string_lossy().into_owned()
}

fn app_with_feed(feed: &str) -> Application {
    app::testing::configure()
        .with_envs([
            ("OPENOXIDE_UPDATE_DIR", update_dir()),
            ("OPENOXIDE_UPDATE_PUBLIC_KEY", PUBLIC_KEY.to_string()),
            ("OPENOXIDE_UPDATE_MODE", "binary".to_string()),
            ("OPENOXIDE_UPDATE_FEED", feed.to_string()),
            ("DATABASE_URL", format!("sqlite://{}/panel.sqlite", update_dir())),
        ])
        .create()
}

fn channel_app() -> Application {
    app_with_feed("")
}

fn overridden_app() -> Application {
    app_with_feed("https://mirror.test/release.jwt")
}

fn signed_with(version: &str, key: &str) -> String {
    let channel = match version.contains('-') {
        true => UpdateChannel::Beta,
        false => UpdateChannel::Stable,
    };
    let manifest = Manifest {
        version: version.into(),
        channel,
        published_at: unix_now(),
        notes: String::new(),
        min_version: None,
        artifacts: Default::default(),
        image: None,
    };
    release::sign(&manifest, key.as_bytes()).unwrap()
}

fn signed(version: &str) -> String {
    signed_with(version, PRIVATE_KEY)
}

/// One entry of GitHub's release list; `manifest` is the URL of its signed asset, if it has one.
fn published(tag: &str, manifest: Option<&str>) -> serde_json::Value {
    let mut assets =
        vec![json!({ "name": "openoxide-linux-x86_64.tar.gz", "browser_download_url": "https://dl.test/tarball" })];
    if let Some(url) = manifest {
        assets.push(json!({ "name": "openoxide-release.jwt", "browser_download_url": url }));
    }
    json!({ "tag_name": tag, "draft": false, "prerelease": tag.contains('-'), "assets": assets })
}

fn use_beta() {
    app::services::update::store().set_channel(UpdateChannel::Beta).unwrap();
}

#[test]
fn the_channel_defaults_to_stable_and_survives_a_restart() {
    let dir = update_dir();
    assert_eq!(Store::new(&dir).channel(), UpdateChannel::Stable);
    Store::new(&dir).set_channel(UpdateChannel::Beta).unwrap();
    assert_eq!(Store::new(&dir).channel(), UpdateChannel::Beta);
}

#[test]
fn versions_follow_semver_precedence() {
    assert!(release::is_newer("v0.2.0-beta.2", "v0.1.24"));
    assert!(release::is_newer("v0.2.0", "v0.2.0-beta.2"));
    assert!(release::is_newer("v0.2.0-beta.10", "v0.2.0-beta.2"));
    assert!(release::is_newer("v0.2.0-rc.1", "v0.2.0-beta.2"));
    assert!(!release::is_newer("v0.2.0-beta.2", "v0.2.0"));
    assert!(!release::is_newer("v0.1.24", "v0.2.0-beta.2"));
}

#[laravel::test(app = channel_app)]
async fn stable_reads_only_the_latest_release(_app: Application) -> laravel::Result<()> {
    let http = client::fake().with(STABLE_FEED, signed("v0.1.24"));

    let latest = release::refresh().await?;
    assert_eq!(latest.manifest.unwrap().version, "v0.1.24");
    http.assert_sent_count(1);
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn stable_refuses_a_signed_prerelease(_app: Application) -> laravel::Result<()> {
    let _http = client::fake().with(STABLE_FEED, signed("v0.2.0-beta.2"));

    let latest = release::refresh().await?;
    assert!(latest.manifest.is_none());
    assert!(latest.error.unwrap().contains("not a stable release"));
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn beta_takes_the_highest_release_that_verifies(_app: Application) -> laravel::Result<()> {
    use_beta();
    let listing = json!([
        published("v0.1.24", Some("https://dl.test/0.1.24")),
        published("v0.2.0-beta.4", None),
        published("v0.2.0-beta.3", Some("https://dl.test/forged")),
        published("v0.2.0-beta.2", Some("https://dl.test/beta.2")),
        published("v0.2.0-beta.1", Some("https://dl.test/beta.1")),
    ]);
    let http = client::fake()
        .with(RELEASES_API, client::response().json(listing))
        .with("dl.test/forged", signed_with("v0.2.0-beta.3", OTHER_PRIVATE_KEY))
        .with("dl.test/beta.2", signed("v0.2.0-beta.2"));

    let latest = release::refresh().await?;
    assert_eq!(latest.manifest.unwrap().version, "v0.2.0-beta.2");
    assert_eq!(latest.error, None);
    // The listing, the forged manifest and the one that verified.
    http.assert_sent_count(3);
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn beta_refuses_a_manifest_signed_for_another_tag(_app: Application) -> laravel::Result<()> {
    use_beta();
    let listing = json!([published("v0.3.0-beta.1", Some("https://dl.test/replayed"))]);
    let _http = client::fake()
        .with(RELEASES_API, client::response().json(listing))
        .with("dl.test/replayed", signed("v0.2.0-beta.2"));

    let latest = release::refresh().await?;
    assert!(latest.manifest.is_none());
    assert!(latest.error.unwrap().contains("No signed release"));
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn an_unreachable_release_list_is_explained(_app: Application) -> laravel::Result<()> {
    use_beta();
    let _http = client::fake().with(RELEASES_API, 403);

    let latest = release::refresh().await?;
    assert!(latest.manifest.is_none());
    assert!(latest.error.unwrap().contains("403"));
    Ok(())
}

#[laravel::test(app = overridden_app)]
async fn a_custom_feed_overrides_the_channel(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    use_beta();
    assert_eq!(effective_channel(), UpdateChannel::Stable);
    let http = client::fake().with("mirror.test/*", signed("v99.0.0"));

    app.post("/system/update-checks")
        .acting_as(&admin)
        .await
        .assert_ok()
        .assert_json_path("latest", "v99.0.0")
        .assert_json_path("channel", "stable")
        .assert_json_path("feedOverridden", true)
        .assert_json_path("can_change_channel", false);
    http.assert_sent_count(1);

    app.put("/system/update-channel")
        .acting_as(&admin)
        .json(json!({ "channel": "stable" }))
        .await
        .assert_status(422);
    assert_eq!(app::services::update::store().channel(), UpdateChannel::Beta);
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn only_the_panel_admin_chooses_the_channel(app: Application) -> laravel::Result<()> {
    let _admin = User::factory().create().await?;
    let member = User::factory().create().await?;
    let http = client::fake();

    app.put("/system/update-channel")
        .acting_as(&member)
        .json(json!({ "channel": "beta" }))
        .await
        .assert_forbidden();
    app.put("/system/update-channel")
        .json(json!({ "channel": "beta" }))
        .await
        .assert_status(401);
    assert_eq!(app::services::update::store().channel(), UpdateChannel::Stable);
    http.assert_sent_count(0);
    Ok(())
}

#[laravel::test(app = channel_app)]
async fn switching_channels_rechecks_at_once_and_never_carries_a_beta_back(app: Application) -> laravel::Result<()> {
    let admin = User::factory().create().await?;
    let listing = json!([published("v99.0.0-beta.1", Some("https://dl.test/beta"))]);
    let _http = client::fake()
        .with(RELEASES_API, client::response().json(listing))
        .with("dl.test/beta", signed("v99.0.0-beta.1"))
        .with(STABLE_FEED, 500);
    let choose = |channel: &str| {
        app.put("/system/update-channel")
            .acting_as(&admin)
            .json(json!({ "channel": channel }))
    };

    choose("beta")
        .await
        .assert_ok()
        .assert_json_path("channel", "beta")
        .assert_json_path("latest", "v99.0.0-beta.1")
        .assert_json_path("isPrerelease", true)
        .assert_json_path("update_available", true);
    choose("stable")
        .await
        .assert_ok()
        .assert_json_path("channel", "stable")
        .assert_json_path("latest", serde_json::Value::Null)
        .assert_json_path("isPrerelease", false)
        .assert_json_path("update_available", false);
    choose("nightly").await.assert_status(422);
    Ok(())
}
