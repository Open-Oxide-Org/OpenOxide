//! The workspace photo as a bearer token sees it.

#[path = "support/api_token.rs"]
mod api_token;

use api_token::bearer;
use app::models::{User, Workspace};
use laravel::model::{create, update};
use laravel::storage;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;
use serde_json::Value;

async fn get(app: &Application, authorization: &str, path: &str) -> TestResponse {
    app.get(path)
        .header("accept", "application/json")
        .header("authorization", authorization.to_string())
        .await
}

#[laravel::test]
async fn the_avatar_is_the_token_workspaces_own_photo(app: Application) -> laravel::Result<()> {
    let _disk = storage::fake("local")?;
    let owner = create!(User {
        name: "Owner",
        email: "avatar@example.com",
        password: "password"
    })
    .await?;
    let mut workspace = Workspace::open(&owner, "Team", false).await?;
    workspace.switch_to(&owner).await?;
    let authorization = bearer(&owner).await?;

    get(&app, &authorization, "/api/v1/me")
        .await
        .assert_ok()
        .assert_json_path("workspace.avatar_url", Value::Null);
    get(&app, &authorization, "/api/v1/workspace/avatar")
        .await
        .assert_not_found();

    let bytes = b"\x89PNG\r\n\x1a\nphoto";
    storage::put("workspace-photos/logo.png", bytes).await?;
    update!(workspace {
        photo_path: Some("workspace-photos/logo.png".to_string())
    })
    .await?;
    // Working elsewhere in the browser must not change what the token sees.
    Workspace::open(&owner, "Other", false).await?.switch_to(&owner).await?;

    let url = "/api/v1/workspace/avatar?v=logo.png";
    get(&app, &authorization, "/api/v1/me")
        .await
        .assert_ok()
        .assert_json_path("workspace.avatar_url", url);
    let response = get(&app, &authorization, url).await;
    response.assert_ok().assert_header("content-type", "image/png");
    assert_eq!(*response.bytes(), bytes.to_vec());

    app.get(url)
        .header("accept", "application/json")
        .await
        .assert_unauthorized();

    Ok(())
}
