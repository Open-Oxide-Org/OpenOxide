//! The avatar every page shares: large uploads are linked, not inlined.

use app::models::{AuditLog, Project, Service, User};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use laravel::model::{create, update};
use laravel::testing::prelude::*;

/// An upload as the profile form stores it, far above what is still inlined.
fn upload() -> (Vec<u8>, String) {
    let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
    bytes.resize(200_000, 7);
    let data = format!("data:image/png;base64,{}", STANDARD.encode(&bytes));
    (bytes, data)
}

async fn user_with(avatar: &str) -> laravel::Result<User> {
    let mut user = User::factory().create().await?;
    update!(user {
        avatar: Some(avatar.to_string())
    })
    .await?;
    Ok(user)
}

fn avatar_url(user: &User) -> String {
    format!("/account/avatar?v={}", user.avatar_version())
}

#[laravel::test]
async fn pages_link_a_large_avatar_instead_of_inlining_it(app: Application) -> laravel::Result<()> {
    let (_, data) = upload();
    let user = user_with(&data).await?;

    let response = app.get("/settings/sessions").acting_as(&user).await;

    response
        .assert_ok()
        .assert_inertia()
        .equals("auth.user.avatar_url", avatar_url(&user))
        .equals("auth.user.email", user.email.as_str())
        .missing("auth.user.avatar");
    assert!(!response.text().contains(";base64,"));
    assert!(response.text().len() < 20_000);
    Ok(())
}

#[laravel::test]
async fn colours_and_small_preset_images_stay_inline(app: Application) -> laravel::Result<()> {
    let preset = "data:image/svg+xml;utf8,%3Csvg%20xmlns%3D%22http%3A%2F%2Fwww.w3.org%2F2000%2Fsvg%22%2F%3E";
    for avatar in ["#3b82f6", preset] {
        let user = user_with(avatar).await?;

        app.get("/settings/sessions")
            .acting_as(&user)
            .await
            .assert_ok()
            .assert_inertia()
            .equals("auth.user.avatar_url", avatar);
        app.get("/account/avatar").acting_as(&user).await.assert_not_found();
    }
    Ok(())
}

#[laravel::test]
async fn an_uploaded_avatar_is_served_to_its_owner_with_long_private_caching(app: Application) -> laravel::Result<()> {
    let (bytes, data) = upload();
    let user = user_with(&data).await?;

    app.get(avatar_url(&user)).await.assert_redirect_to("/login");

    let response = app.get(avatar_url(&user)).acting_as(&user).await;
    response
        .assert_ok()
        .assert_header("content-type", "image/png")
        .assert_header("cache-control", "private, max-age=31536000, immutable")
        .assert_header("x-content-type-options", "nosniff");
    assert_eq!(response.bytes().to_vec(), bytes);

    app.get("/account/avatar?v=replaced")
        .acting_as(&user)
        .await
        .assert_ok()
        .assert_header("cache-control", "private, no-cache");

    let other = User::factory().create().await?;
    app.get(avatar_url(&user)).acting_as(&other).await.assert_not_found();
    Ok(())
}

#[laravel::test]
async fn saving_the_profile_keeps_an_unchanged_avatar_and_replaces_a_new_one(app: Application) -> laravel::Result<()> {
    let (_, data) = upload();
    let user = user_with(&data).await?;
    let url = avatar_url(&user);
    let form = |avatar: String| {
        [
            ("name", "Renamed".to_string()),
            ("email", user.email.clone()),
            ("avatar", avatar),
        ]
    };

    app.patch("/settings/profile")
        .form(form(url))
        .acting_as(&user)
        .await
        .assert_redirect();
    let saved = User::find_or_fail(user.id).await?;
    assert_eq!(saved.name, "Renamed");
    assert_eq!(saved.avatar.as_deref(), Some(data.as_str()));

    app.patch("/settings/profile")
        .form(form("#111111".to_string()))
        .acting_as(&user)
        .await
        .assert_redirect();
    let saved = User::find_or_fail(user.id).await?;
    assert_eq!(saved.avatar.as_deref(), Some("#111111"));
    Ok(())
}

#[laravel::test]
async fn the_audit_log_carries_no_avatar_and_only_what_draws_service_icons(app: Application) -> laravel::Result<()> {
    let (_, data) = upload();
    let user = user_with(&data).await?;
    let workspace = app::models::Workspace::active(&user).await?;
    let project = create!(Project {
        user_id: user.id,
        workspace_id: Some(workspace.id()),
        name: "Shop",
        slug: "shop",
    })
    .await?;
    for image in ["redis:7", "postgres:17"] {
        create!(Service {
            project_id: project.id,
            name: "store",
            image: Some(image.to_string()),
            compose_yaml: None::<String>,
        })
        .await?;
    }
    create!(AuditLog {
        user_id: Some(user.id),
        workspace_id: Some(workspace.id()),
        user_email: user.email.clone(),
        action: "service.updated",
        resource_type: "service",
        resource_name: Some("store".to_string()),
    })
    .await?;

    let user = User::find_or_fail(user.id).await?;
    let response = app.get("/audit-logs").acting_as(&user).await;

    response
        .assert_ok()
        .assert_inertia()
        .missing("user")
        .has_count("auditServices", 1)
        .equals("auditServices.0.image", "postgres:17")
        .missing("auditServices.0.project_id");
    assert!(!response.text().contains(";base64,"));
    assert!(response.text().len() < 25_000);
    Ok(())
}
