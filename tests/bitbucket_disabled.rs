//! Bitbucket is switched off: nothing new connects, and saved rows stay stored but unlisted.

use std::collections::BTreeMap;

use app::models::{GitProvider, Project, Service, ServiceKind, User};
use app::services::git::BITBUCKET_DISABLED;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

async fn saved_bitbucket(user: &User) -> laravel::Result<GitProvider> {
    let config = BTreeMap::from([("api_token".to_string(), "t".to_string())]);
    let created = create!(GitProvider {
        user_id: user.id,
        name: "Legacy Bitbucket",
        provider_type: "bitbucket",
        config_json: &config,
        configured: true,
    })
    .await?;
    GitProvider::find_or_fail(created.id).await
}

#[laravel::test]
async fn connecting_bitbucket_is_refused(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;

    for path in ["/git-providers", "/git-providers/test"] {
        app.post(path)
            .acting_as(&user)
            .json(json!({ "provider_type": "Bitbucket", "config_json": r#"{"api_token":"t"}"# }))
            .await
            .assert_invalid(&["provider_type"]);
    }
    assert_eq!(GitProvider::query().count().await?, 0);

    for path in ["/webhooks/bitbucket", "/api/webhooks/bitbucket"] {
        app.post(path)
            .body("{}")
            .await
            .assert_status(422)
            .assert_see(BITBUCKET_DISABLED);
    }

    Ok(())
}

#[laravel::test]
async fn a_saved_bitbucket_provider_is_kept_but_neither_listed_nor_usable(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let provider = saved_bitbucket(&user).await?;
    let base = format!("/git-providers/{}", provider.id);

    app.get("/git-providers")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_dont_see("Legacy Bitbucket");

    app.patch(base.as_str())
        .acting_as(&user)
        .json(json!({ "name": "renamed" }))
        .await
        .assert_invalid(&["provider_type"]);
    app.post(format!("{base}/test"))
        .acting_as(&user)
        .json(json!({}))
        .await
        .assert_invalid(&["provider_type"]);
    for path in ["repos", "branches?repo=acme/shop"] {
        app.get(format!("{base}/{path}"))
            .acting_as(&user)
            .await
            .assert_redirect();
    }
    app.get(format!("{base}/oauth/authorize"))
        .acting_as(&user)
        .await
        .assert_redirect_to("/git-providers");

    assert_eq!(GitProvider::find_or_fail(provider.id).await?.name, "Legacy Bitbucket");

    Ok(())
}

#[laravel::test]
async fn a_saved_bitbucket_provider_cannot_be_newly_given_to_a_service(app: Application) -> laravel::Result<()> {
    let user = User::factory().create().await?;
    let provider = saved_bitbucket(&user).await?;
    let project = create!(Project {
        user_id: user.id,
        name: "shop",
        slug: "shop",
        description: None::<String>,
    })
    .await?;
    let mut service = create!(Service {
        project_id: project.id,
        name: "web",
        kind: ServiceKind::App,
        branch: "main",
        port: 3000,
    })
    .await?;
    let path = format!("/services/{}", service.id);

    for (field, value) in [
        ("git_provider_id", json!(provider.id)),
        ("source_type", json!("BITBUCKET")),
    ] {
        app.patch(path.as_str())
            .acting_as(&user)
            .json(json!({ "name": "web", field: value }))
            .await
            .assert_invalid(&[field]);
    }

    // A service that already used it can still be edited.
    update!(service {
        git_provider_id: Some(provider.id),
        source_type: Some("BITBUCKET"),
    })
    .await?;
    app.patch(path.as_str())
        .acting_as(&user)
        .json(json!({ "name": "web", "git_provider_id": provider.id, "source_type": "BITBUCKET" }))
        .await
        .assert_valid(&[]);

    Ok(())
}
