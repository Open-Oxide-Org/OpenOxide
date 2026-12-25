use app::models::User;
use laravel::model::create;
use laravel::testing::prelude::*;

#[laravel::test]
async fn root_redirects_guest_to_login_and_user_to_overview(app: Application) -> laravel::Result<()> {
    let user = create!(User {
        name: "Test User",
        email: "root-redirect@example.com",
        password: "password123",
    })
    .await?;

    app.get("/").await.assert_redirect_to("/login");
    app.get("/").acting_as(&user).await.assert_redirect_to("/overview");
    app.get("/login").acting_as(&user).await.assert_redirect_to("/overview");

    app.get("/overview").await.assert_redirect_to("/login");
    app.get("/dashboard")
        .acting_as(&user)
        .await
        .assert_redirect_to("/overview");

    Ok(())
}

#[laravel::test]
async fn fresh_install_sends_guests_to_first_admin_setup(app: Application) -> laravel::Result<()> {
    app.get("/").await.assert_redirect_to("/register");
    app.get("/login").await.assert_redirect_to("/register");
    app.get("/register").await.assert_ok();

    Ok(())
}
