use laravel::auth::{Authenticatable, RememberToken, TwoFactorCredentials};
use laravel::crypt::Encrypted;
use laravel::hash::{Password, PasswordHash};
use std::hash::{DefaultHasher, Hasher};

use laravel::model::{Faker, IntoCreate, create, factory, model, update};
use laravel::str;
use laravel::time::Timestamp;

use crate::config::servers::Servers;
use crate::models::Workspace;

#[model]
#[derive(Authenticatable)]
pub struct User {
    pub id: u64,
    pub name: String,
    pub email: String,
    pub avatar: Option<String>,
    pub active_workspace_id: Option<u64>,
    pub email_verified_at: Option<Timestamp>,
    #[serde(skip)]
    pub password: PasswordHash,
    #[serde(skip)]
    pub remember_token: Option<RememberToken>,
    #[serde(skip)]
    pub two_factor: Option<Encrypted<TwoFactorCredentials>>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

/// The installer's stand-in for the owner, so this machine can be set up before anyone signs up.
/// `.invalid` is reserved, so it never belongs to a real person.
pub const RESERVED_OWNER_EMAIL: &str = "installer@openoxide.invalid";

/// Where the signed-in user's uploaded avatar is served.
pub const AVATAR_PATH: &str = "/account/avatar";

const INLINE_AVATAR_BYTES: usize = 2048;

fn is_uploaded_image(avatar: &str) -> bool {
    avatar
        .split_once(',')
        .is_some_and(|(head, _)| head.starts_with("data:image/") && head.ends_with(";base64"))
}

impl User {
    /// What the page shows as the avatar. A large uploaded image is linked rather than inlined, so
    /// it is not sent again with every page. Colours and the small preset images stay as they are.
    pub fn avatar_url(&self) -> Option<String> {
        let avatar = self.avatar.as_deref().filter(|avatar| !avatar.is_empty())?;
        if avatar.len() <= INLINE_AVATAR_BYTES || !is_uploaded_image(avatar) {
            return Some(avatar.to_string());
        }
        Some(format!("{AVATAR_PATH}?v={}", self.avatar_version()))
    }

    /// Changes with the image, so a replaced avatar is never served from a browser's cache.
    pub fn avatar_version(&self) -> String {
        let mut hasher = DefaultHasher::new();
        hasher.write(self.avatar.as_deref().unwrap_or_default().as_bytes());
        format!("{:016x}", hasher.finish())
    }

    pub async fn has_account() -> laravel::Result<bool> {
        User::query()
            .filter(User::email.ne(RESERVED_OWNER_EMAIL))
            .exists()
            .await
    }

    /// Creates the stand-in on a panel without any users. Nobody knows its password.
    pub async fn reserve_owner() -> laravel::Result<()> {
        if User::query().exists().await? {
            return Ok(());
        }
        let user = create!(User {
            name: "Installer",
            email: RESERVED_OWNER_EMAIL,
            password: str::password(40),
        })
        .await?;
        Workspace::open_personal(&user).await?;
        Ok(())
    }

    /// The first account takes over the stand-in, and with it everything the installer set up.
    pub async fn register(name: &str, email: &str, password: &Password) -> laravel::Result<User> {
        let reserved = User::query()
            .filter(User::email.eq(RESERVED_OWNER_EMAIL))
            .first()
            .await?;
        let Some(mut user) = reserved else {
            return Self::open_account(name, email, password).await;
        };
        update!(user {
            name: name,
            email: email,
            password: password,
            created_at: laravel::now(),
        })
        .await?;
        Workspace::take_over_personal(&user).await?;
        Ok(user)
    }

    /// A new account with its personal workspace. It never takes over the installer's stand-in.
    pub async fn open_account(name: &str, email: &str, password: &Password) -> laravel::Result<User> {
        let user = create!(User {
            name: name,
            email: email,
            password: password,
        })
        .await?;
        Workspace::open_personal(&user).await?;
        Ok(user)
    }

    /// Only the instance owner may change the installation: the configured Host owner, else the
    /// first account registered.
    pub async fn is_panel_admin(&self) -> laravel::Result<bool> {
        Ok(Self::panel_admin().await?.is_some_and(|owner| owner.id == self.id))
    }

    pub async fn panel_admin() -> laravel::Result<Option<User>> {
        if let Some(owner) = laravel::config().section::<Servers>().current_host_owner_id {
            return User::find(owner).await;
        }
        User::query().order_by(User::id.asc()).first().await
    }
}

#[factory(User)]
pub struct UserFactory;

impl UserFactory {
    fn definition(fake: &mut Faker) -> impl IntoCreate<User> {
        create!(User {
            name: fake.name(),
            email: fake.unique().email(),
            email_verified_at: laravel::now(),
            password: "password",
        })
    }
}

impl From<&User> for laravel::mail::Address {
    fn from(user: &User) -> Self {
        laravel::mail::Address::new(&user.email).with_name(&user.name)
    }
}
