use os::docker::core::types::registry_prefix;
use secrecy::{ExposeSecret, SecretString};

/// A registry password: redacted in `Debug` and wiped on drop.
#[derive(Debug, Clone)]
pub struct RegistryPassword(SecretString);

impl RegistryPassword {
    pub fn expose(&self) -> &str {
        self.0.expose_secret()
    }
}

/// `docker login` takes the password as an owned string.
impl From<&RegistryPassword> for String {
    fn from(password: &RegistryPassword) -> Self {
        password.expose().to_string()
    }
}

/// What `docker login` needs, taken from a saved registry.
pub struct RegistryLogin {
    pub host: String,
    prefix: String,
    pub username: String,
    pub password: RegistryPassword,
}

impl RegistryLogin {
    pub fn new(registry_url: &str, username: &str, password: &str) -> Self {
        let prefix = registry_prefix(registry_url);
        let host = prefix.split('/').next().unwrap_or(&prefix);

        Self {
            host: host.to_string(),
            prefix,
            username: username.to_string(),
            password: RegistryPassword(SecretString::from(password)),
        }
    }

    /// A bare name such as `app:1` lives under the registry's image prefix; anything with a path
    /// is already a full reference.
    pub fn qualify(&self, image: &str) -> String {
        if image.contains('/') {
            image.to_string()
        } else {
            format!("{}/{image}", self.prefix)
        }
    }
}
