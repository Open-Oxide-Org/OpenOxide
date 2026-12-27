use laravel::config::Section;

#[derive(Debug, Clone, Section)]
pub struct Sentry {
    #[env("SENTRY_DSN")]
    pub dsn: Option<String>,
}

#[derive(Clone, Section)]
pub struct PushRelay {
    /// Base URL of the push relay; without one no phone is notified.
    #[env("PUSH_RELAY_URL")]
    pub url: Option<String>,

    #[env("PUSH_RELAY_AUTH_TOKEN")]
    pub auth_token: Option<String>,
}
