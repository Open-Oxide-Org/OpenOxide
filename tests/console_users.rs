use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use app::models::{ApiToken, AuditLog, RESERVED_OWNER_EMAIL, User};
use app::services::update::Store;
use laravel::auth::ResetPasswordEmail;
use laravel::db::{self, col};
use laravel::hash;
use laravel::mail;
use laravel::model::create;
use laravel::testing::prelude::*;

/// Sessions in the database, and an update directory no other test can put a hold in.
fn configure() -> laravel::foundation::ApplicationBuilder {
    static APPS: AtomicU64 = AtomicU64::new(0);
    let updates = std::env::temp_dir().join(format!(
        "openoxide-console-updates-{}-{}",
        std::process::id(),
        APPS.fetch_add(1, Ordering::Relaxed)
    ));
    app::testing::configure().with_envs([
        ("SESSION_DRIVER", "database"),
        ("OPENOXIDE_UPDATE_DIR", updates.to_str().unwrap()),
    ])
}

fn console_app() -> Application {
    configure().create()
}

fn owner_is_second_app() -> Application {
    configure()
        .with_envs([("OPENOXIDE_CURRENT_HOST_OWNER_ID", "2")])
        .create()
}

fn mail_app() -> Application {
    configure()
        .with_envs([("MAIL_MAILER", "resend"), ("RESEND_API_KEY", "test-key")])
        .create()
}

async fn account(email: &str) -> laravel::Result<User> {
    create!(User {
        name: "Person",
        email: email,
        password: "old-password",
    })
    .await
}

async fn password_is(user: &User, password: &str) -> laravel::Result<bool> {
    let user = User::find_or_fail(user.id).await?;
    Ok(hash::check(password, &user.password).await)
}

#[laravel::test(app = console_app)]
async fn a_generated_password_goes_to_stdout_and_replaces_the_old_one(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;

    let result = app.command("user:reset-password OWNER@Example.com").await;
    result.assert_successful();
    let password = result.output().trim();
    assert_eq!(password.len(), 20, "{password}");
    assert!(!result.error_output().contains(password));

    app.post("/login")
        .form([("email", "owner@example.com"), ("password", "old-password")])
        .await
        .assert_invalid(&["email"]);
    app.post("/login")
        .form([("email", "owner@example.com"), ("password", password)])
        .await
        .assert_redirect_to("/overview");
    assert!(password_is(&user, password).await?);
    Ok(())
}

#[laravel::test(app = console_app)]
async fn a_reset_ends_that_accounts_sessions_and_remember_cookies(app: Application) -> laravel::Result<()> {
    let user = account("a@example.com").await?;
    account("b@example.com").await?;
    let sign_in = |email: &'static str| {
        app.post("/login")
            .form([("email", email), ("password", "old-password"), ("remember", "true")])
    };
    let mine = sign_in("a@example.com").await;
    let theirs = sign_in("b@example.com").await;
    app.get("/settings/sessions").with_cookies_from(&mine).await.assert_ok();

    app.command("reset-password --email a@example.com")
        .await
        .assert_successful();

    app.get("/settings/sessions")
        .with_cookies_from(&mine)
        .await
        .assert_redirect_to("/login");
    app.get("/settings/sessions")
        .with_cookies_from(&theirs)
        .await
        .assert_ok();
    let rows = db::table("sessions").filter(col("user_id").eq(user.id)).count().await?;
    assert_eq!(rows, 0);
    assert!(User::find_or_fail(user.id).await?.remember_token.is_none());
    Ok(())
}

#[laravel::test(app = console_app)]
async fn a_reset_is_recorded_in_the_audit_log_without_the_password(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;

    let result = app.command("reset-password").await;
    result.assert_successful();

    let logs = AuditLog::query()
        .filter(AuditLog::action.eq("account.password_reset"))
        .get()
        .await?;
    assert_eq!(logs.len(), 1);
    assert_eq!(logs[0].user_id, Some(user.id));
    assert_eq!(logs[0].category, "access");
    assert_eq!(logs[0].metadata.as_deref(), Some("Reset from the server command line"));
    assert!(!serde_json::to_string(&logs[0])?.contains(result.output().trim()));
    Ok(())
}

#[laravel::test(app = console_app)]
async fn without_an_email_the_first_account_is_reset(app: Application) -> laravel::Result<()> {
    let first = account("first@example.com").await?;
    let second = account("second@example.com").await?;

    app.command("reset-password").await.assert_successful();

    assert!(!password_is(&first, "old-password").await?);
    assert!(password_is(&second, "old-password").await?);
    Ok(())
}

#[laravel::test(app = owner_is_second_app)]
async fn without_an_email_the_configured_owner_is_reset(app: Application) -> laravel::Result<()> {
    let first = account("first@example.com").await?;
    let second = account("second@example.com").await?;

    app.command("reset-password").await.assert_successful();

    assert!(password_is(&first, "old-password").await?);
    assert!(!password_is(&second, "old-password").await?);
    Ok(())
}

#[laravel::test(app = console_app)]
async fn quiet_mode_never_resets_to_a_password_nobody_sees(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;

    app.command("reset-password owner@example.com -q")
        .await
        .assert_failed()
        .assert_error_output_contains("would hide the generated password");

    assert!(password_is(&user, "old-password").await?);
    assert!(AuditLog::query().get().await?.is_empty());
    Ok(())
}

#[laravel::test(app = console_app)]
async fn a_typed_password_is_asked_twice_and_checked(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;
    let too_long = "x".repeat(73);
    for (first, second) in [
        ("first-password", "other-password"),
        ("short", "short"),
        (too_long.as_str(), too_long.as_str()),
    ] {
        app.command("reset-password owner@example.com --prompt")
            .expects_password("New password", first)
            .expects_password("Repeat it", second)
            .await
            .assert_failed();
    }
    assert!(password_is(&user, "old-password").await?);

    let result = app
        .command("reset-password owner@example.com --prompt")
        .expects_password("New password", "typed-password")
        .expects_password("Repeat it", "typed-password")
        .await;
    result
        .assert_successful()
        .assert_output_missing("typed-password")
        .assert_error_output_missing("typed-password");
    assert!(password_is(&user, "typed-password").await?);
    Ok(())
}

#[laravel::test(app = console_app)]
async fn accounts_that_cannot_be_reset_are_refused(app: Application) -> laravel::Result<()> {
    User::reserve_owner().await?;
    let installer = User::query().first().await?.unwrap();

    app.command("reset-password nobody@example.com")
        .await
        .assert_failed()
        .assert_error_output_contains("No such account");
    for command in [
        "reset-password".to_string(),
        format!("reset-password {RESERVED_OWNER_EMAIL}"),
    ] {
        app.command(&command)
            .await
            .assert_failed()
            .assert_error_output_contains("Nobody has registered");
    }
    app.command("reset-password a@example.com --email b@example.com")
        .await
        .assert_failed();

    assert_eq!(
        User::find_or_fail(installer.id).await?.password.as_str(),
        installer.password.as_str()
    );
    Ok(())
}

#[laravel::test(app = console_app)]
async fn an_update_hold_blocks_the_reset(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;
    let store = Store::new(app.config().section::<app::config::update::Update>().dir.clone());
    std::fs::create_dir_all(store.dir())?;
    store.hold("run")?;

    app.command("reset-password")
        .await
        .assert_failed()
        .assert_error_output_contains("update is in progress");

    assert!(password_is(&user, "old-password").await?);
    store.release_hold()?;
    Ok(())
}

#[laravel::test(app = mail_app)]
async fn a_reset_link_emailed_earlier_stops_working(app: Application) -> laravel::Result<()> {
    let mail = mail::fake();
    let user = account("owner@example.com").await?;
    app.post("/forgot-password")
        .form([("email", "owner@example.com")])
        .await
        .assert_redirect();
    let token = mail.queued::<ResetPasswordEmail>()[0].mailable().token.clone();

    app.command("reset-password owner@example.com")
        .await
        .assert_successful();
    app.post("/reset-password")
        .form([
            ("token", token.as_str()),
            ("email", "owner@example.com"),
            ("password", "from-the-old-link"),
            ("password_confirmation", "from-the-old-link"),
        ])
        .await
        .assert_invalid(&["email"]);

    assert!(!password_is(&user, "from-the-old-link").await?);
    Ok(())
}

#[laravel::test(app = console_app)]
async fn api_tokens_survive_unless_revocation_is_asked_for(app: Application) -> laravel::Result<()> {
    let user = account("owner@example.com").await?;
    create!(ApiToken {
        user_id: user.id,
        name: "ci",
        prefix: "oxo_ci",
        token_hash: ApiToken::hash("secret"),
    })
    .await?;

    app.command("reset-password")
        .await
        .assert_successful()
        .assert_error_output_contains("1 API token(s) still work");
    assert_eq!(ApiToken::query().count().await?, 1);

    app.command("reset-password --revoke-tokens")
        .await
        .assert_successful()
        .assert_error_output_missing("still work");
    assert_eq!(ApiToken::query().count().await?, 0);
    Ok(())
}

#[laravel::test(app = console_app)]
async fn the_user_list_hides_the_placeholder_and_hashes(app: Application) -> laravel::Result<()> {
    User::reserve_owner().await?;
    let user = account("person@example.com").await?;

    app.command("user:list")
        .await
        .assert_successful()
        .assert_output_contains("person@example.com")
        .assert_output_missing(RESERVED_OWNER_EMAIL)
        .assert_output_missing(user.password.as_str());
    Ok(())
}

static PIPED_DATABASE: LazyLock<PathBuf> =
    LazyLock::new(|| std::env::temp_dir().join(format!("openoxide-piped-{}.sqlite", std::process::id())));

/// Reads the database the child processes write, so it must not refresh it.
fn piped_app() -> Application {
    let url = format!("sqlite://{}", PIPED_DATABASE.display());
    app::configure()
        .for_testing(env!("CARGO_MANIFEST_DIR"))
        .with_envs([
            ("APP_ENV", "testing"),
            ("BCRYPT_ROUNDS", "4"),
            ("DB_CONNECTION", "sqlite"),
            ("DATABASE_URL", url.as_str()),
            ("SESSION_DRIVER", "database"),
            ("CACHE_STORE", "memory"),
            ("BROADCAST_CONNECTION", "discard"),
            ("OTEL_SDK_DISABLED", "true"),
        ])
        .create()
}

/// The real binary with a real pipe: standard input cannot be driven in-process.
fn run_binary(arguments: &[&str], input: &str) -> Output {
    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_openoxide-laravel"))
        .args(arguments)
        .current_dir(root.path())
        .env_clear()
        .env("APP_ENV", "testing")
        .env("APP_KEY", "base64:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
        .env("BCRYPT_ROUNDS", "4")
        .env("DB_CONNECTION", "sqlite")
        .env("DATABASE_URL", format!("sqlite://{}", PIPED_DATABASE.display()))
        .env("SESSION_DRIVER", "database")
        .env("CACHE_STORE", "database")
        .env("OTEL_SDK_DISABLED", "true")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    output
}

#[laravel::test(app = piped_app)]
async fn a_piped_password_is_read_from_standard_input(app: Application) -> laravel::Result<()> {
    std::fs::File::create(&*PIPED_DATABASE)?;
    run_binary(&["migrate", "--force"], "");
    run_binary(&["db:seed", "--force"], "");

    let reset = run_binary(
        &["reset-password", "test@example.com", "--password-stdin", "-q"],
        "piped-password\n",
    );
    assert!(reset.stdout.is_empty());

    app.post("/login")
        .form([("email", "test@example.com"), ("password", "piped-password")])
        .await
        .assert_redirect_to("/overview");
    std::fs::remove_file(&*PIPED_DATABASE)?;
    Ok(())
}
