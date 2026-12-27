use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};

use app::http::handlers::projects::service_domain_validations::assess as assess_resolution;
use app::jobs::SyncDnsInventory;
use app::models::{
    AuditLog, DnsProvider, DnsRecord, DnsZone, Project, Server, Service, ServiceDomain, ServiceKind, User, Workspace,
};
use app::services::dns::Dns;
use app::services::domains::diagnostics::probe_address;
use app::services::domains::dns::{DnsState, ZoneOption, assess, longest_zones, zone_covers};
use laravel::model::create;
use laravel::queue;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const IP: Ipv4Addr = Ipv4Addr::new(93, 184, 216, 34);

struct Fixture {
    user: User,
    service: Service,
    zone: DnsZone,
}

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Owner",
        email: email,
        password: "password123",
    })
    .await
}

async fn workspace_of(user: &User) -> laravel::Result<u64> {
    Ok(Workspace::open_personal(user).await?.id)
}

async fn provider(user: &User, workspace_id: u64, name: &str, token: &str) -> laravel::Result<DnsProvider> {
    create!(DnsProvider {
        user_id: user.id,
        workspace_id: Some(workspace_id),
        name: name,
        provider_type: "CLOUDFLARE",
        config: format!(r#"{{"apiToken":"{token}"}}"#),
    })
    .await
}

async fn zone(provider: &DnsProvider, zone_id: &str, name: &str) -> laravel::Result<DnsZone> {
    create!(DnsZone {
        dns_provider_id: provider.id,
        zone_id: zone_id,
        name: name,
    })
    .await
}

async fn fixture(email: &str) -> laravel::Result<Fixture> {
    let user = user(email).await?;
    let workspace = workspace_of(&user).await?;
    let server = create!(Server {
        user_id: user.id,
        workspace_id: Some(workspace),
        name: "node",
        host: "127.0.0.1",
        port: 1,
        public_ip: Some(IP.to_string()),
    })
    .await?;
    let project = create!(Project {
        user_id: user.id,
        workspace_id: Some(workspace),
        name: "shop",
        slug: "shop",
    })
    .await?;
    let service = create!(Service {
        project_id: project.id,
        server_id: Some(server.id),
        name: "web",
        kind: ServiceKind::App,
        branch: "main",
        port: 3000,
    })
    .await?;
    let provider = provider(&user, workspace, "cf", "secret-token").await?;
    let zone = zone(&provider, "z1", "shop.example").await?;

    // Opening the workspace switched to it in the database only.
    let user = User::find_or_fail(user.id).await?;

    Ok(Fixture { user, service, zone })
}

async fn respond(server: &MockServer, verb: &str, at: &str, result: Value) {
    Mock::given(method(verb))
        .and(path(at))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "success": true, "result": result })))
        .mount(server)
        .await;
}

async fn cloudflare(app: &Application, records: Value) -> MockServer {
    let server = MockServer::start().await;
    app.swap(Dns::at(server.uri()));
    respond(&server, "GET", "/zones/z1/dns_records", records).await;
    respond(&server, "POST", "/zones/z1/dns_records", json!({ "id": "new" })).await;
    server
}

async fn writes(server: &MockServer) -> Vec<Value> {
    server
        .received_requests()
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|request| request.method.as_str() != "GET")
        .map(|request| request.body_json().unwrap_or_default())
        .collect()
}

fn a_record(name: &str, content: &str) -> Value {
    json!({ "id": name, "type": "A", "name": name, "content": content, "ttl": 1, "proxied": false })
}

async fn cached(name: &str, record_type: &str, content: &str, note: Option<&str>) -> laravel::Result<DnsRecord> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let zone = DnsZone::query().first().await?.expect("zone");
    create!(DnsRecord {
        dns_zone_id: zone.id,
        provider_record_id: NEXT.fetch_add(1, Ordering::Relaxed).to_string(),
        name: name,
        record_type: record_type,
        content: content,
        ttl: 1,
        note: note.map(str::to_string),
    })
    .await
}

fn state(records: &[DnsRecord], host: &str) -> DnsState {
    assess(records, "shop.example", host, Some(IP)).state
}

#[test]
fn zones_match_at_a_dot_and_the_longest_wins() {
    assert!(zone_covers("example.com", "example.com"));
    assert!(zone_covers("Example.com.", "api.example.COM"));
    assert!(!zone_covers("example.com", "notexample.com"));

    let option = |id, name: &str| ZoneOption {
        id,
        name: name.to_string(),
        provider_name: "cf".to_string(),
        provider_type: dns::Kind::Cloudflare,
    };
    let zones = [
        option(1, "example.com"),
        option(2, "dev.example.com"),
        option(3, "dev.example.com"),
    ];
    let ids = |host| {
        longest_zones(&zones, host)
            .iter()
            .map(|zone| zone.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids("api.dev.example.com"), [2, 3]);
    assert_eq!(ids("example.com"), [1]);
    assert!(ids("notexample.com").is_empty());
}

#[laravel::test]
async fn existing_records_decide_the_state(_app: Application) -> laravel::Result<()> {
    fixture("states@example.com").await?;
    let ip = IP.to_string();
    let here = [cached("api.shop.example", "A", &ip, None).await?];
    assert_eq!(state(&here, "api.shop.example"), DnsState::Matches);

    let extra = [
        cached("api.shop.example", "A", &ip, None).await?,
        cached("api.shop.example", "AAAA", "2001:db8::1", None).await?,
    ];
    assert_eq!(state(&extra, "api.shop.example"), DnsState::Conflict);

    let alias = [cached("shop.example", "A", "elb.amazonaws.example", Some("alias")).await?];
    assert_eq!(state(&alias, "shop.example"), DnsState::ReadOnly);

    let mail = [cached("shop.example", "MX", "10 mx.example", None).await?];
    assert_eq!(state(&mail, "shop.example"), DnsState::Missing);

    let wildcard = [cached("*.shop.example", "A", &ip, None).await?];
    assert_eq!(state(&wildcard, "api.shop.example"), DnsState::Wildcard);
    assert_eq!(state(&wildcard, "shop.example"), DnsState::Missing);

    let shadowed = [
        cached("*.shop.example", "A", &ip, None).await?,
        cached("dev.shop.example", "TXT", "hello", None).await?,
    ];
    assert_eq!(state(&shadowed, "api.dev.shop.example"), DnsState::Missing);
    assert_eq!(state(&shadowed, "dev.shop.example"), DnsState::Missing);

    let elsewhere = [cached("*.shop.example", "CNAME", "old.example", None).await?];
    let found = assess(&elsewhere, "shop.example", "api.shop.example", Some(IP));
    assert_eq!(found.state, DnsState::Missing);
    assert_eq!(found.records.len(), 1);

    Ok(())
}

#[test]
fn an_extra_address_is_warned_about() {
    let expected = IpAddr::V4(IP);
    let stray: IpAddr = "2001:db8::1".parse().unwrap();

    let clean = assess_resolution("shop.example", &[expected], Some(IP), &[]);
    assert!(clean.valid && clean.warning.is_none());

    let mixed = assess_resolution("shop.example", &[expected, stray], Some(IP), &[]);
    assert!(mixed.valid);
    assert!(mixed.warning.is_some_and(|warning| warning.contains("2001:db8::1")));
}

#[test]
fn the_certificate_is_checked_on_the_server_not_the_edge() {
    let edge: IpAddr = "104.16.0.1".parse().unwrap();
    assert_eq!(probe_address(true, Some(IP), &[edge]), Some(IpAddr::V4(IP)));
    assert_eq!(probe_address(true, None, &[edge]), None);
    assert_eq!(probe_address(true, Some(Ipv4Addr::LOCALHOST), &[edge]), None);
    assert_eq!(probe_address(false, None, &[edge]), Some(edge));
}

#[laravel::test]
async fn a_missing_record_is_created_once_without_the_proxy(app: Application) -> laravel::Result<()> {
    let server = cloudflare(&app, json!([])).await;
    let Fixture { user, service, zone } = fixture("create@example.com").await?;

    app.post(format!("/services/{}/domains", service.id))
        .acting_as(&user)
        .json(json!({ "host": "api.shop.example", "dns_zone_id": zone.id }))
        .await
        .assert_redirect_to(format!("/services/{}", service.id));

    let sent = writes(&server).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["type"], "A");
    assert_eq!(sent[0]["name"], "api.shop.example");
    assert_eq!(sent[0]["content"], IP.to_string());
    assert_eq!(sent[0]["proxied"], false);
    assert!(ServiceDomain::query().first().await?.is_some());
    let audited = AuditLog::query().get().await?;
    assert!(audited.iter().any(|entry| entry.action == "dns.record_created"));

    Ok(())
}

#[laravel::test]
async fn a_record_that_already_answers_is_left_alone(app: Application) -> laravel::Result<()> {
    let server = cloudflare(
        &app,
        json!([
            a_record("api.shop.example", &IP.to_string()),
            a_record("*.shop.example", &IP.to_string())
        ]),
    )
    .await;
    let Fixture { user, service, zone } = fixture("matches@example.com").await?;

    for host in ["api.shop.example", "covered.shop.example"] {
        app.post(format!("/services/{}/domains", service.id))
            .acting_as(&user)
            .json(json!({ "host": host, "dns_zone_id": zone.id }))
            .await
            .assert_redirect_to(format!("/services/{}", service.id));
    }

    assert!(writes(&server).await.is_empty());
    assert_eq!(ServiceDomain::query().get().await?.len(), 2);

    Ok(())
}

#[laravel::test]
async fn a_conflicting_record_is_never_overwritten(app: Application) -> laravel::Result<()> {
    let server = cloudflare(&app, json!([a_record("api.shop.example", "203.0.113.9")])).await;
    let Fixture { user, service, zone } = fixture("conflict@example.com").await?;

    app.post(format!("/services/{}/domains", service.id))
        .acting_as(&user)
        .json(json!({ "host": "api.shop.example", "dns_zone_id": zone.id }))
        .await
        .assert_invalid(&["dns_zone_id"]);

    assert!(writes(&server).await.is_empty());
    assert!(ServiceDomain::query().first().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn a_provider_error_saves_no_domain(app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    app.swap(Dns::at(server.uri()));
    let Fixture { user, service, zone } = fixture("error@example.com").await?;
    let save = json!({ "host": "api.shop.example", "dns_zone_id": zone.id });

    // The records cannot be read...
    app.post(format!("/services/{}/domains", service.id))
        .acting_as(&user)
        .json(save.clone())
        .await
        .assert_invalid(&["dns_zone_id"]);
    assert!(writes(&server).await.is_empty());

    // ...or they can, and the create is refused.
    respond(&server, "GET", "/zones/z1/dns_records", json!([])).await;
    app.post(format!("/services/{}/domains", service.id))
        .acting_as(&user)
        .json(save)
        .await
        .assert_invalid(&["dns_zone_id"]);
    assert!(ServiceDomain::query().first().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn a_host_outside_the_zone_is_refused(app: Application) -> laravel::Result<()> {
    let server = cloudflare(&app, json!([])).await;
    let Fixture {
        user,
        service,
        zone: shop,
    } = fixture("outside@example.com").await?;
    let provider = DnsProvider::find_or_fail(shop.dns_provider_id).await?;
    zone(&provider, "z2", "dev.shop.example").await?;

    // Outside altogether, only a suffix of the string, or held by a longer zone.
    for host in ["api.other.example", "notshop.example", "api.dev.shop.example"] {
        app.post(format!("/services/{}/domains", service.id))
            .acting_as(&user)
            .json(json!({ "host": host, "dns_zone_id": shop.id }))
            .await
            .assert_invalid(&["dns_zone_id"]);
    }

    assert!(writes(&server).await.is_empty());
    assert!(ServiceDomain::query().first().await?.is_none());

    Ok(())
}

#[laravel::test]
async fn zones_stay_inside_their_workspace(app: Application) -> laravel::Result<()> {
    let server = cloudflare(&app, json!([])).await;
    let Fixture {
        user: owner, service, ..
    } = fixture("tenant@example.com").await?;
    let other = user("other@example.com").await?;
    let elsewhere = workspace_of(&other).await?;
    // The same person's provider in another workspace is just as far off.
    let foreign = provider(&owner, elsewhere, "foreign", "other-token").await?;
    let foreign = zone(&foreign, "z9", "foreign.example").await?;

    let listed = app
        .get(format!("/services/{}/domain-zones", service.id))
        .acting_as(&owner)
        .await;
    listed.assert_ok();
    let listed = listed.json();
    assert_eq!(listed["zones"].as_array().map(Vec::len), Some(1));
    assert_eq!(listed["zones"][0]["name"], "shop.example");
    assert_eq!(listed["zones"][0]["provider_type"], "CLOUDFLARE");
    assert!(!listed.to_string().contains("secret-token"));

    app.post(format!("/services/{}/domains", service.id))
        .acting_as(&owner)
        .json(json!({ "host": "api.foreign.example", "dns_zone_id": foreign.id }))
        .await
        .assert_invalid(&["dns_zone_id"]);
    assert!(writes(&server).await.is_empty());

    app.get(format!("/services/{}/domain-zones", service.id))
        .acting_as(&other)
        .await
        .assert_forbidden();
    app.post(format!("/services/{}/domain-zones/sync", service.id))
        .acting_as(&other)
        .await
        .assert_forbidden();

    Ok(())
}

#[laravel::test]
async fn one_failing_provider_does_not_hide_the_others(app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    app.swap(Dns::at(server.uri()));
    Mock::given(method("GET"))
        .and(path("/zones"))
        .and(wiremock::matchers::header("authorization", "Bearer secret-token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "success": true, "result": [{ "id": "z1", "name": "shop.example" }] })),
        )
        .mount(&server)
        .await;
    let Fixture { user, service, zone } = fixture("sync@example.com").await?;
    let workspace = DnsProvider::find_or_fail(zone.dns_provider_id).await?.workspace_id;
    provider(&user, workspace.unwrap_or_default(), "broken", "bad-token").await?;

    let synced = app
        .post(format!("/services/{}/domain-zones/sync", service.id))
        .acting_as(&user)
        .await;
    synced.assert_ok();
    let synced = synced.json();
    assert_eq!(synced["zones"][0]["name"], "shop.example");
    assert_eq!(synced["errors"].as_array().map(Vec::len), Some(1));
    assert_eq!(synced["errors"][0]["provider_name"], "broken");

    Ok(())
}

#[laravel::test]
async fn validation_reports_the_zone_state(app: Application) -> laravel::Result<()> {
    let _server = cloudflare(&app, json!([a_record("api.shop.example", "203.0.113.9")])).await;
    let Fixture { user, service, zone } = fixture("validate@example.com").await?;
    let check = async |host: &str| {
        let response = app
            .post(format!("/services/{}/domains/validate", service.id))
            .acting_as(&user)
            .json(json!({ "host": host, "dns_zone_id": zone.id }))
            .await;
        response.assert_ok();
        response.json()
    };

    let conflict = check("api.shop.example").await;
    assert_eq!(conflict["dns"]["state"], "conflict");
    assert_eq!(conflict["dns"]["zone"]["id"], zone.id);
    assert_eq!(conflict["dns"]["records"][0]["record_type"], "A");
    assert_eq!(conflict["dns"]["records"][0]["content"], "203.0.113.9");
    // An HTTP domain still hears about its proxy.
    assert_eq!(conflict["checks"][0]["kind"], "proxy");

    let missing = check("new.shop.example").await;
    assert_eq!(missing["dns"]["state"], "missing");
    assert_eq!(missing["expected_ip"], IP.to_string());

    assert!(check("api.elsewhere.example").await["dns"].is_null());

    Ok(())
}

#[laravel::test]
async fn a_teammates_proxied_record_is_read(app: Application) -> laravel::Result<()> {
    // A literal Cloudflare address resolves to itself, so no lookup leaves the machine.
    const EDGE: &str = "104.16.0.1";
    let proxied =
        json!([{ "id": "p", "type": "A", "name": EDGE, "content": IP.to_string(), "ttl": 1, "proxied": true }]);
    let _server = cloudflare(&app, proxied).await;
    let Fixture {
        user: owner,
        service,
        zone,
    } = fixture("lead@example.com").await?;
    let teammate = user("teammate@example.com").await?;
    let mut provider = DnsProvider::find_or_fail(zone.dns_provider_id).await?;
    laravel::model::update!(provider { user_id: teammate.id }).await?;
    laravel::model::create!(DnsRecord {
        dns_zone_id: zone.id,
        provider_record_id: "p",
        name: EDGE,
        record_type: "A",
        content: IP.to_string(),
        ttl: 1,
        proxied: true,
    })
    .await?;

    let response = app
        .post(format!("/services/{}/domains/validate", service.id))
        .acting_as(&owner)
        .json(json!({ "host": EDGE }))
        .await;
    response.assert_ok();
    let found = response.json();
    assert_eq!(found["valid"], true, "{found}");

    Ok(())
}

#[laravel::test]
async fn suggestions_put_this_server_first(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let Fixture { user, service, zone } = fixture("suggest@example.com").await?;
    let ip = IP.to_string();
    cached("alpha.shop.example", "A", "203.0.113.9", None).await?;
    cached("zulu.shop.example", "A", &ip, None).await?;
    cached("www.shop.example", "CNAME", "zulu.shop.example.", None).await?;
    cached("shop.example", "AAAA", "2001:db8::1", None).await?;
    cached("shop.example", "A", &ip, None).await?;
    cached("*.shop.example", "A", &ip, None).await?;
    cached("_acme-challenge.shop.example", "CNAME", "acme.example", None).await?;
    cached("mail.shop.example", "MX", "10 mx.example", None).await?;

    let response = app
        .get(format!("/services/{}/domain-zones", service.id))
        .acting_as(&user)
        .await;
    response.assert_ok();
    let records = response.json()["records"].clone();
    let listed: Vec<(&str, bool)> = records
        .as_array()
        .into_iter()
        .flatten()
        .map(|record| {
            (
                record["name"].as_str().unwrap_or_default(),
                record["points_to_server"] == true,
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            ("shop.example", true),
            ("www.shop.example", true),
            ("zulu.shop.example", true),
            ("alpha.shop.example", false),
        ]
    );
    assert_eq!(records[0]["zone_id"], zone.id);
    assert_eq!(records[0]["record_type"], "A");
    assert_eq!(records[0]["content"], ip);
    assert!(!response.json().to_string().contains("secret-token"));

    Ok(())
}

#[laravel::test]
async fn suggestions_stay_inside_their_workspace(app: Application) -> laravel::Result<()> {
    let _queue = queue::fake();
    let Fixture {
        user: owner, service, ..
    } = fixture("records-tenant@example.com").await?;
    let other = user("records-other@example.com").await?;
    let foreign = provider(&owner, workspace_of(&other).await?, "foreign", "other-token").await?;
    let foreign = zone(&foreign, "z9", "foreign.example").await?;
    create!(DnsRecord {
        dns_zone_id: foreign.id,
        provider_record_id: "f",
        name: "secret.foreign.example",
        record_type: "A",
        content: IP.to_string(),
        ttl: 1,
    })
    .await?;

    let response = app
        .get(format!("/services/{}/domain-zones", service.id))
        .acting_as(&owner)
        .await;
    response.assert_ok();
    assert_eq!(response.json()["records"], json!([]));
    assert!(!response.json().to_string().contains("foreign.example"));

    Ok(())
}

#[laravel::test]
async fn stale_records_are_refreshed_once_per_window(app: Application) -> laravel::Result<()> {
    let queue = queue::fake();
    let Fixture { user, service, zone } = fixture("stale@example.com").await?;
    let at = format!("/services/{}/domain-zones", service.id);

    for _ in 0..3 {
        let response = app.get(&at).acting_as(&user).await;
        response.assert_ok();
        assert_eq!(response.json()["refreshing"], true);
    }
    queue.assert_pushed_times::<SyncDnsInventory>(1);

    let mut provider = DnsProvider::find_or_fail(zone.dns_provider_id).await?;
    laravel::model::update!(provider {
        last_tested_at: Some(laravel::now())
    })
    .await?;
    let mut zone = DnsZone::find_or_fail(zone.id).await?;
    laravel::model::update!(zone {
        last_synced_at: Some(laravel::now())
    })
    .await?;
    let fresh = app.get(&at).acting_as(&user).await;
    assert_eq!(fresh.json()["refreshing"], false);
    queue.assert_pushed_times::<SyncDnsInventory>(1);

    Ok(())
}

#[laravel::test]
async fn the_refresh_job_caches_the_providers_records(app: Application) -> laravel::Result<()> {
    let server = cloudflare(&app, json!([a_record("api.shop.example", &IP.to_string())])).await;
    respond(
        &server,
        "GET",
        "/zones",
        json!([{ "id": "z1", "name": "shop.example" }]),
    )
    .await;
    let Fixture { zone, .. } = fixture("job@example.com").await?;

    SyncDnsInventory {
        dns_provider_id: zone.dns_provider_id,
    }
    .dispatch_sync()
    .await?;

    let records = DnsRecord::query().get().await?;
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].name, "api.shop.example");
    assert!(writes(&server).await.is_empty());

    Ok(())
}

#[laravel::test]
async fn certificate_status_is_for_members_and_skips_hosts_no_authority_issues_for(
    app: Application,
) -> laravel::Result<()> {
    let owner = fixture("certificates@example.com").await?;
    let stranger = user("certificates-stranger@example.com").await?;
    create!(ServiceDomain {
        service_id: owner.service.id,
        host: "shop.localhost",
        https: true,
    })
    .await?;
    let url = format!("/services/{}/domains/certificates", owner.service.id);

    let response = app.get(&url).acting_as(&owner.user).await;
    response.assert_ok();
    assert_eq!(response.json(), json!({ "certificates": [] }));
    app.get(&url).acting_as(&stranger).await.assert_forbidden();

    Ok(())
}
