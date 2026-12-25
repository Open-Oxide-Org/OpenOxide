use laravel::console::{Console, command};
use laravel::hash::MAX_PASSWORD_BYTES;
use laravel::str;
use laravel::task;

use crate::actions::password_recovery;
use crate::models::{ApiToken, RESERVED_OWNER_EMAIL, User};
use crate::services::update;

const MIN_PASSWORD_CHARS: usize = 8;

/// Set a new password for an account, for panels that cannot send reset emails.
#[command("user:reset-password", visible_alias = "reset-password")]
pub async fn reset_password(
    /// The account's email address; the panel owner when left out.
    #[arg(value_name = "EMAIL")]
    account: Option<String>,
    /// The same as the positional email.
    #[arg(long, value_name = "EMAIL", conflicts_with = "account")]
    email: Option<String>,
    /// Type the new password twice instead of generating one.
    #[arg(long, conflicts_with = "password_stdin")]
    prompt: bool,
    /// Read the new password from standard input.
    #[arg(long)]
    password_stdin: bool,
    /// Also delete the account's API and MCP tokens.
    #[arg(long)]
    revoke_tokens: bool,
    console: &mut Console,
) -> laravel::Result<u8> {
    let generated = !prompt && !password_stdin;
    if generated && console.is_quiet() {
        console.error("-q would hide the generated password. Drop -q, or use --password-stdin.");
        return Ok(1);
    }

    let user = match account.or(email) {
        Some(email) => {
            User::query()
                .filter(User::email.eq(email.trim().to_lowercase()))
                .first()
                .await?
        }
        None => User::panel_admin().await?,
    };
    let Some(user) = user else {
        console.error("No such account. Run `user:list` to see the accounts.");
        return Ok(1);
    };
    if user.email == RESERVED_OWNER_EMAIL {
        console.error("Nobody has registered on this panel yet. Open it in a browser and register.");
        return Ok(1);
    }
    if update::store().is_held() {
        console.error("A panel update is in progress and could undo this reset. Try again when it has finished.");
        return Ok(1);
    }

    let password = if password_stdin {
        read_stdin_password().await?
    } else if prompt {
        let first = console.password("New password").required(true).await?;
        if console.password("Repeat it").required(true).await? != first {
            console.error("The passwords do not match.");
            return Ok(1);
        }
        first
    } else {
        str::password(20)
    };
    if password.chars().count() < MIN_PASSWORD_CHARS {
        console.error(format!("Use at least {MIN_PASSWORD_CHARS} characters."));
        return Ok(1);
    }
    if password.len() > MAX_PASSWORD_BYTES {
        console.error(format!("Use at most {MAX_PASSWORD_BYTES} bytes."));
        return Ok(1);
    }

    let (user_id, email) = (user.id, user.email.clone());
    password_recovery::reset(user, &password, revoke_tokens).await?;

    console.info(format!("Password reset for {email}. Its sessions were signed out."));
    let tokens = ApiToken::query().filter(ApiToken::user_id.eq(user_id)).count().await?;
    if tokens > 0 {
        console.warn(format!(
            "{tokens} API token(s) still work; run again with --revoke-tokens to delete them."
        ));
    }
    if generated {
        console.line(password);
    }
    Ok(0)
}

async fn read_stdin_password() -> laravel::Result<String> {
    let mut input = task::spawn_blocking(|| std::io::read_to_string(std::io::stdin())).await??;
    if input.ends_with('\n') {
        input.pop();
        if input.ends_with('\r') {
            input.pop();
        }
    }
    Ok(input)
}

/// List the panel's accounts.
#[command("user:list")]
pub async fn list_users(console: &mut Console) -> laravel::Result<()> {
    let owner = User::panel_admin().await?.map(|owner| owner.id);
    let users = User::query()
        .filter(User::email.ne(RESERVED_OWNER_EMAIL))
        .order_by(User::id.asc())
        .get()
        .await?;

    console.table(
        ["ID", "Name", "Email", "Owner", "Created"],
        users.iter().map(|user| {
            [
                user.id.to_string(),
                user.name.clone(),
                user.email.clone(),
                if owner == Some(user.id) { "yes" } else { "" }.to_string(),
                user.created_at.to_string(),
            ]
        }),
    );
    Ok(())
}
