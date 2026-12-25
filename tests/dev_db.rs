#![cfg(debug_assertions)]

use app::models::User;
use laravel::model::create;
use laravel::testing::prelude::*;
use serde_json::json;

async fn user() -> laravel::Result<User> {
    create!(User {
        name: "Dev",
        email: "dev-db@example.com",
        password: "password123",
    })
    .await
}

#[laravel::test]
async fn dev_db_decrypts_an_encrypted_cell(app: Application) -> laravel::Result<()> {
    let user = user().await?;
    let payload = laravel::crypt::encrypt_string("ssh-private-key-material")?;

    app.post("/dev/db/decrypt")
        .acting_as(&user)
        .json(json!({ "value": payload }))
        .await
        .assert_ok()
        .assert_json_path("ok", true)
        .assert_json_path("plaintext", "ssh-private-key-material");
    Ok(())
}

#[laravel::test]
async fn dev_db_reports_values_that_are_not_encrypted(app: Application) -> laravel::Result<()> {
    let user = user().await?;

    app.post("/dev/db/decrypt")
        .acting_as(&user)
        .json(json!({ "value": "just plain text" }))
        .await
        .assert_ok()
        .assert_json_path("ok", false);
    Ok(())
}

#[laravel::test]
async fn dev_db_decrypt_requires_authentication(app: Application) -> laravel::Result<()> {
    app.post("/dev/db/decrypt")
        .json(json!({ "value": "x" }))
        .await
        .assert_unauthorized();
    Ok(())
}
