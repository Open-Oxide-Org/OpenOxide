//! Two-factor authentication: the login challenge, its limits, and managing the authenticator.

use app::models::{AuditLog, User, Workspace, WorkspaceInvitation, WorkspaceRole};
use laravel::auth::TwoFactorCredentials;
use laravel::model::create;
use laravel::testing::TestResponse;
use laravel::testing::prelude::*;

const EMAIL: &str = "owner@example.com";
const PASSWORD: &str = "password123";

async fn plain_user() -> laravel::Result<User> {
    Ok(create!(User {
        name: "Owner",
        email: EMAIL,
        password: PASSWORD,
    })
    .await?)
}

async fn enrolled_user() -> laravel::Result<(User, TwoFactorCredentials)> {
    let credentials = TwoFactorCredentials::generate()?;
    let user = create!(User {
        name: "Owner",
        email: EMAIL,
        password: PASSWORD,
        two_factor: &credentials,
    })
    .await?;
    Ok((user, credentials))
}

async fn sign_in(app: &Application) -> TestResponse {
    app.post("/login")
        .form([("email", EMAIL), ("password", PASSWORD)])
        .await
}

async fn submit_code(app: &Application, challenge: &TestResponse, code: &str) -> TestResponse {
    app.post("/two-factor-challenge")
        .with_cookies_from(challenge)
        .form([("code", code)])
        .await
}

/// A six-digit code that no step near now produces.
fn wrong_code(credentials: &TwoFactorCredentials) -> &'static str {
    if credentials.current_code() == "000000" {
        "111111"
    } else {
        "000000"
    }
}

#[laravel::test]
async fn an_account_without_two_factor_signs_in_with_its_password_alone(app: Application) -> laravel::Result<()> {
    let user = plain_user().await?;

    sign_in(&app)
        .await
        .assert_redirect_to("/overview")
        .assert_authenticated_as(&user);

    app.get("/two-factor-challenge").await.assert_redirect_to("/login");

    Ok(())
}

#[laravel::test]
async fn an_enrolled_account_stays_a_guest_until_it_enters_a_code(app: Application) -> laravel::Result<()> {
    let (user, credentials) = enrolled_user().await?;

    let challenge = sign_in(&app).await;
    challenge.assert_redirect_to("/two-factor-challenge").assert_guest();

    app.get("/two-factor-challenge")
        .with_cookies_from(&challenge)
        .await
        .assert_ok()
        .assert_inertia()
        .component("auth/TwoFactorChallenge");
    app.get("/overview")
        .with_cookies_from(&challenge)
        .await
        .assert_redirect_to("/login");

    submit_code(&app, &challenge, wrong_code(&credentials))
        .await
        .assert_invalid(&["code"])
        .assert_guest();

    submit_code(&app, &challenge, &credentials.current_code())
        .await
        .assert_redirect_to("/overview")
        .assert_authenticated_as(&user);

    Ok(())
}

#[laravel::test]
async fn a_recovery_code_signs_in_once(app: Application) -> laravel::Result<()> {
    let (user, credentials) = enrolled_user().await?;
    let code = credentials.recovery_codes()[0].clone();

    let challenge = sign_in(&app).await;
    submit_code(&app, &challenge, &code)
        .await
        .assert_authenticated_as(&user);

    let stored = User::find_or_fail(user.id).await?.two_factor.expect("still enrolled");
    assert_eq!(stored.recovery_codes().len(), 7);
    assert!(
        AuditLog::query()
            .filter(AuditLog::action.eq("auth.recovery_code_used"))
            .exists()
            .await?
    );

    let again = sign_in(&app).await;
    submit_code(&app, &again, &code)
        .await
        .assert_invalid(&["code"])
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn code_guesses_are_limited_even_across_new_logins(app: Application) -> laravel::Result<()> {
    let (_, credentials) = enrolled_user().await?;

    let challenge = sign_in(&app).await;
    for _ in 0..5 {
        submit_code(&app, &challenge, wrong_code(&credentials))
            .await
            .assert_invalid(&["code"]);
    }

    let fresh = sign_in(&app).await;
    app.post("/two-factor-challenge")
        .header("accept", "application/json")
        .with_cookies_from(&fresh)
        .form([("code", credentials.current_code())])
        .await
        .assert_status(429)
        .assert_guest();

    Ok(())
}

#[laravel::test]
async fn managing_two_factor_asks_for_the_password_first(app: Application) -> laravel::Result<()> {
    let (user, _) = enrolled_user().await?;

    app.get("/settings/two-factor")
        .acting_as(&user)
        .await
        .assert_redirect_to("/confirm-password");
    app.delete("/settings/two-factor")
        .acting_as(&user)
        .await
        .assert_redirect_to("/confirm-password");
    assert!(User::find_or_fail(user.id).await?.has_two_factor());

    app.post("/confirm-password")
        .acting_as(&user)
        .form([("password", "wrong-password")])
        .await
        .assert_invalid(&["password"]);
    app.post("/confirm-password")
        .acting_as(&user)
        .form([("password", PASSWORD)])
        .await
        .assert_redirect()
        .assert_valid(&["password"]);

    Ok(())
}

#[laravel::test]
async fn setup_takes_effect_only_after_the_first_code(app: Application) -> laravel::Result<()> {
    let user = plain_user().await?;

    let setup = app
        .post("/settings/two-factor")
        .acting_as(&user)
        .password_confirmed()
        .await;

    let page = app
        .get("/settings/two-factor")
        .acting_as(&user)
        .password_confirmed()
        .with_cookies_from(&setup)
        .await;
    let page = page.assert_ok().assert_inertia();
    page.component("settings/Security")
        .equals("recoveryCodes", None::<Vec<String>>);
    page.satisfies("setup.qrCode", |svg: String| svg.contains("<svg"))
        .satisfies("setup.key", |key: String| key.len() == 32);

    app.post("/settings/two-factor/confirm")
        .acting_as(&user)
        .password_confirmed()
        .with_cookies_from(&setup)
        .form([("code", "not-it")])
        .await
        .assert_invalid(&["code"]);
    assert!(!User::find_or_fail(user.id).await?.has_two_factor());

    app.post("/settings/two-factor/confirm")
        .acting_as(&user)
        .password_confirmed()
        .with_cookies_from(&setup)
        .form([("code", setup.two_factor_code())])
        .await
        .assert_redirect()
        .assert_valid(&["code"]);

    let user = User::find_or_fail(user.id).await?;
    assert_eq!(user.two_factor.as_ref().map(|c| c.recovery_codes().len()), Some(8));
    app.get("/settings/sessions")
        .acting_as(&user)
        .await
        .assert_inertia()
        .equals("auth.user.two_factor_enabled", true)
        .missing("auth.user.two_factor");
    assert!(
        AuditLog::query()
            .filter(AuditLog::action.eq("account.two_factor_enabled"))
            .exists()
            .await?
    );

    Ok(())
}

#[laravel::test]
async fn recovery_codes_can_be_replaced_and_two_factor_turned_off(app: Application) -> laravel::Result<()> {
    let (user, credentials) = enrolled_user().await?;

    app.post("/settings/two-factor/recovery-codes")
        .acting_as(&user)
        .password_confirmed()
        .await
        .assert_redirect();
    let replaced = User::find_or_fail(user.id).await?;
    let codes = replaced.two_factor.as_ref().expect("still enrolled").recovery_codes();
    assert_eq!(codes.len(), 8);
    assert!(codes.iter().all(|code| !credentials.recovery_codes().contains(code)));

    app.delete("/settings/two-factor")
        .acting_as(&replaced)
        .password_confirmed()
        .await
        .assert_redirect();
    assert!(!User::find_or_fail(user.id).await?.has_two_factor());
    sign_in(&app).await.assert_redirect_to("/overview");

    Ok(())
}

#[laravel::test]
async fn an_invited_account_with_two_factor_returns_to_the_invitation(app: Application) -> laravel::Result<()> {
    let owner = User::factory().create().await?;
    let workspace = Workspace::open_personal(&owner).await?;
    let (_, credentials) = enrolled_user().await?;
    let token = WorkspaceInvitation::issue(&workspace, &owner, EMAIL, WorkspaceRole::Member)
        .await?
        .token;

    let challenge = app
        .post(format!("/invitations/{token}/session"))
        .form([("password", PASSWORD)])
        .await;
    challenge.assert_redirect_to("/two-factor-challenge").assert_guest();

    submit_code(&app, &challenge, &credentials.current_code())
        .await
        .assert_redirect_to(format!("/invitations/{token}"));

    Ok(())
}
