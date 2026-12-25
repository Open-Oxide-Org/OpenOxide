//! Listing a provider's key names for the pickers: names only, scoped to the workspace, and each
//! reference one the deploy resolver reads back.

use app::models::{Project, User, VaultProvider, Workspace};
use app::services::vault::listing::{Listing, Location, UNSUPPORTED_MESSAGE, list_keys};
use app::services::vault::{Connection, check_references, resolve_references};
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::{Value, json};
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

const VALUE: &str = "s3cr3t-value";
const TOKEN: &str = "provider-token";

async fn user(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Vault Owner",
        email: email,
        password: "password123",
    })
    .await
}

async fn provider(
    user: &User,
    provider_type: &str,
    workspace_id: Option<u64>,
    config: Value,
) -> laravel::Result<VaultProvider> {
    let api_url = config["url"].as_str().map(str::to_string);
    create!(VaultProvider {
        user_id: user.id,
        workspace_id: workspace_id,
        name: "store",
        provider_type: provider_type,
        api_url: api_url,
        auth_token: TOKEN,
        namespace: None::<String>,
        config_json: Some(config.to_string()),
    })
    .await
}

async fn respond(server: &MockServer, verb: &str, route: &str, status: u16, body: Value) {
    Mock::given(method(verb))
        .and(path(route))
        .respond_with(ResponseTemplate::new(status).set_body_json(body))
        .mount(server)
        .await;
}

/// Every `(name, reference)` of a listing, after checking it carries no value or credential.
async fn listed(provider_type: &str, config: Value, location: Location<'_>) -> Vec<(String, Option<String>)> {
    let config = config.to_string();
    let url = serde_json::from_str::<Value>(&config).unwrap()["url"]
        .as_str()
        .map(str::to_string);
    let listing = list_keys(
        "store",
        &Connection {
            provider_type,
            api_url: url.as_deref(),
            auth_token: TOKEN,
            namespace: None,
            config_json: Some(&config),
        },
        location,
    )
    .await;
    let text = serde_json::to_string(&listing).unwrap();
    assert!(!text.contains(VALUE) && !text.contains(TOKEN), "{text}");
    let Listing::Listed { entries, .. } = listing else {
        panic!("{provider_type}: {text}");
    };
    entries.into_iter().map(|e| (e.name, e.reference)).collect()
}

fn key(name: &str, secret: &str) -> (String, Option<String>) {
    (name.to_string(), Some(format!("${{{{vault.store.{secret}}}}}")))
}

fn node(name: &str) -> (String, Option<String>) {
    (name.to_string(), None)
}

#[laravel::test]
async fn the_endpoint_returns_names_only(app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/secrets/"))
        .and(header("authorization", "Bearer ServiceAccount provider-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"key": "DATABASE_URL", "value": VALUE, "comment": VALUE},
            {"key": "API_KEY", "value": VALUE},
        ])))
        .mount(&server)
        .await;
    let owner = user("names@example.com").await?;
    let provider = provider(
        &owner,
        "PHASE",
        None,
        json!({"apiUrl": server.uri(), "appId": "a", "env": "prod"}),
    )
    .await?;

    let response = app
        .get(format!("/vault-providers/{}/secret-keys", provider.id))
        .acting_as(&owner)
        .await;
    response.assert_ok();
    let text = response.text();
    assert!(!text.contains(VALUE) && !text.contains(TOKEN), "{text}");
    let body: Value = serde_json::from_str(&text)?;
    assert_eq!(
        body,
        json!({"status": "listed", "truncated": false, "entries": [
            {"name": "API_KEY", "kind": "key", "reference": "${{vault.store.API_KEY}}"},
            {"name": "DATABASE_URL", "kind": "key", "reference": "${{vault.store.DATABASE_URL}}"},
        ]})
    );

    Ok(())
}

#[laravel::test]
async fn another_workspace_or_user_cannot_list_or_pick(app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    let owner = user("owner@example.com").await?;
    let stranger = user("stranger@example.com").await?;
    Workspace::active(&owner).await?;
    let extra = Workspace::open(&owner, "Extra", false).await?;
    let elsewhere = provider(&owner, "DOPPLER", Some(extra.id), json!({"apiUrl": server.uri()})).await?;
    let url = format!("/vault-providers/{}/secret-keys", elsewhere.id);

    app.get(&url).acting_as(&stranger).await.assert_status(403);
    app.get(&url).acting_as(&owner).await.assert_status(404);
    assert!(server.received_requests().await.unwrap().is_empty());

    let project = create!(Project {
        user_id: owner.id,
        name: "p",
        slug: "p",
    })
    .await?;
    let options = format!("/vault-reference-providers?project={}", project.id);
    app.get(&options).acting_as(&stranger).await.assert_status(403);
    let response = app.get(&options).acting_as(&owner).await;
    response.assert_ok();
    assert_eq!(response.text(), "[]");

    Ok(())
}

#[laravel::test]
async fn the_picker_offers_the_owners_providers_without_their_settings(app: Application) -> laravel::Result<()> {
    let owner = user("picker@example.com").await?;
    let provider = provider(&owner, "DOPPLER", None, json!({"serviceToken": TOKEN})).await?;
    let project = create!(Project {
        user_id: owner.id,
        name: "p",
        slug: "p",
    })
    .await?;

    let response = app
        .get(format!("/vault-reference-providers?project={}", project.id))
        .acting_as(&owner)
        .await;
    response.assert_ok();
    assert_eq!(
        serde_json::from_str::<Value>(&response.text())?,
        json!([{"id": provider.id, "name": "store", "provider_type": "DOPPLER"}])
    );

    Ok(())
}

#[laravel::test]
async fn a_provider_error_is_reported_without_failing_the_request(app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    respond(
        &server,
        "GET",
        "/v3/configs/config/secrets/names",
        401,
        json!({"messages": ["Invalid token"]}),
    )
    .await;
    let owner = user("error@example.com").await?;
    let provider = provider(&owner, "DOPPLER", None, json!({"apiUrl": server.uri()})).await?;

    let response = app
        .get(format!("/vault-providers/{}/secret-keys", provider.id))
        .acting_as(&owner)
        .await;
    response.assert_ok();
    let body: Value = serde_json::from_str(&response.text())?;
    assert_eq!(body["status"], "failed");
    let message = body["message"].as_str().unwrap();
    assert!(
        message.contains("HTTP 401") && message.contains("Invalid token"),
        "{message}"
    );

    Ok(())
}

#[laravel::test]
async fn hashicorp_references_resolve(_app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/secret/metadata/"))
        .and(query_param("list", "true"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({"data": {"keys": ["team/", "app"]}})))
        .mount(&server)
        .await;
    respond(
        &server,
        "GET",
        "/v1/secret/subkeys/app",
        200,
        json!({"data": {"subkeys": {"password": null}}}),
    )
    .await;
    respond(
        &server,
        "GET",
        "/v1/secret/data/app",
        200,
        json!({"data": {"data": {"password": VALUE}}}),
    )
    .await;
    let config = json!({"url": server.uri(), "mount": "secret"});

    let paths = listed("HASHICORP", config.clone(), Location::default()).await;
    assert_eq!(paths, [node("app"), node("team")]);
    let fields = listed(
        "HASHICORP",
        config.clone(),
        Location {
            path: None,
            secret: Some("app"),
        },
    )
    .await;
    assert_eq!(fields, [key("password", "app:password")]);

    let owner = user("resolve@example.com").await?;
    provider(&owner, "HASHICORP", None, config).await?;
    let env = format!("PASSWORD={}", fields[0].1.as_deref().unwrap());
    check_references(owner.id, &env).await.unwrap();
    assert_eq!(
        resolve_references(owner.id, &env).await.unwrap().0,
        format!("PASSWORD={VALUE}")
    );

    Ok(())
}

#[laravel::test]
async fn a_server_without_subkeys_asks_for_the_name(_app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    let config = json!({"mount": "secret"}).to_string();
    let listing = list_keys(
        "store",
        &Connection {
            provider_type: "HASHICORP",
            api_url: Some(&server.uri()),
            auth_token: TOKEN,
            namespace: None,
            config_json: Some(&config),
        },
        Location {
            path: None,
            secret: Some("app"),
        },
    )
    .await;

    let Listing::Unsupported { message } = listing else {
        panic!("{listing:?}");
    };
    assert_eq!(message, UNSUPPORTED_MESSAGE);
    let requests = server.received_requests().await.unwrap();
    assert!(requests.iter().all(|r| !r.url.path().contains("/data/")));

    Ok(())
}

#[laravel::test]
async fn doppler_and_infisical_names(_app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    respond(
        &server,
        "GET",
        "/v3/configs/config/secrets/names",
        200,
        json!({"names": ["B", "A"]}),
    )
    .await;
    respond(
        &server,
        "POST",
        "/api/v1/auth/universal-auth/login",
        200,
        json!({"accessToken": "at"}),
    )
    .await;
    respond(
        &server,
        "GET",
        "/api/v3/secrets/raw",
        200,
        json!({"secrets": [{"secretKey": "DSN", "secretValue": VALUE}],
               "imports": [{"secrets": [{"secretKey": "SHARED", "secretValue": VALUE}]}]}),
    )
    .await;

    let doppler = listed("DOPPLER", json!({"apiUrl": server.uri()}), Location::default()).await;
    assert_eq!(doppler, [key("A", "A"), key("B", "B")]);

    let config = json!({"siteUrl": server.uri(), "clientId": "c", "projectId": "p", "environmentSlug": "prod"});
    let root = listed("INFISICAL", config.clone(), Location::default()).await;
    assert_eq!(root, [key("DSN", "DSN"), key("SHARED", "SHARED")]);
    let folder = Location {
        path: Some("app/web"),
        secret: None,
    };
    let nested = listed("INFISICAL", config, folder).await;
    assert_eq!(nested, [key("DSN", "/app/web:DSN"), key("SHARED", "/app/web:SHARED")]);

    Ok(())
}

#[laravel::test]
async fn aws_names_are_paged(_app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    for (target, first, second) in [
        (
            "secretsmanager.ListSecrets",
            json!({"SecretList": [{"Name": "prod/db"}], "NextToken": "n"}),
            json!({"SecretList": [{"Name": "prod/web"}]}),
        ),
        (
            "AmazonSSM.DescribeParameters",
            json!({"Parameters": [{"Name": "/app/db"}], "NextToken": "n"}),
            json!({"Parameters": [{"Name": "/app/web"}]}),
        ),
    ] {
        Mock::given(header("x-amz-target", target))
            .respond_with(ResponseTemplate::new(200).set_body_json(first))
            .up_to_n_times(1)
            .mount(&server)
            .await;
        Mock::given(header("x-amz-target", target))
            .respond_with(ResponseTemplate::new(200).set_body_json(second))
            .mount(&server)
            .await;
    }
    let config =
        json!({"region": "eu-west-1", "accessKeyId": "AKID", "endpoint": server.uri(), "parameterPath": "/app"});

    let secrets = listed("AWS", config.clone(), Location::default()).await;
    assert_eq!(secrets, [key("prod/db", "prod/db"), key("prod/web", "prod/web")]);
    let parameters = listed("AWS_PARAMETER_STORE", config, Location::default()).await;
    assert_eq!(parameters, [key("/app/db", "/app/db"), key("/app/web", "/app/web")]);

    Ok(())
}

#[laravel::test]
async fn azure_and_scaleway_names(_app: Application) -> laravel::Result<()> {
    let server = MockServer::start().await;
    respond(
        &server,
        "POST",
        "/t/oauth2/v2.0/token",
        200,
        json!({"access_token": "az"}),
    )
    .await;
    // A link to another host must not be followed with the token.
    respond(
        &server,
        "GET",
        "/secrets",
        200,
        json!({"value": [{"id": "https://v.example/secrets/db-pass"}], "nextLink": "https://evil.example/secrets"}),
    )
    .await;
    respond(
        &server,
        "GET",
        "/secret-manager/v1beta1/regions/fr-par/secrets",
        200,
        json!({"secrets": [{"name": "db", "path": "/team/app"}, {"name": "root", "path": "/"}]}),
    )
    .await;

    let azure = json!({"vaultUri": server.uri(), "tenantId": "t", "clientId": "c", "authorityHost": server.uri()});
    assert_eq!(
        listed("AZURE", azure, Location::default()).await,
        [key("db-pass", "db-pass")]
    );
    let scaleway = json!({"apiUrl": server.uri(), "projectId": "p"});
    assert_eq!(
        listed("SCALEWAY", scaleway, Location::default()).await,
        [key("root", "root"), key("team/app/db", "team/app/db")]
    );

    Ok(())
}
